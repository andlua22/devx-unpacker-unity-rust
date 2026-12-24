//! The changes of one run, made as a whole.
//!
//! Everything a run makes is first written below its own staging directory. A journal of the
//! files to delete and to move into place is written next, and only then is anything in the
//! output changed. A run that stops before the journal has changed nothing. One that stops
//! after it is finished by the next run, see [`recover`].

use super::{file_digest, write_atomic};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(super) const JOURNAL: &str = ".devx-journal.json";
const STAGING: &str = ".devx-staging-";

/// The staging directory of one run, removed with it unless a journal refers to it.
pub(super) struct Staging {
    pub dir: PathBuf,
    /// What makes the name of the directory its own.
    pub unique: String,
    keep: bool,
}

impl Staging {
    pub(super) fn create(root: &Path) -> io::Result<Self> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seed = format!(
            "{} {time} {}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        );
        let unique = super::hex(&Sha256::digest(seed.as_bytes())[..12]);
        let dir = root.join(format!("{STAGING}{unique}"));
        // Fails rather than takes over a directory that is already there.
        std::fs::create_dir(&dir)?;
        Ok(Self {
            dir,
            unique,
            keep: false,
        })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Journal {
    /// The name of the staging directory.
    staging: String,
    /// Files to delete, each with the SHA-256 it must still have.
    removes: BTreeMap<String, String>,
    /// Files to move into place, by their path in the output.
    moves: BTreeMap<String, Move>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Move {
    /// The name in the staging directory.
    staged: String,
    /// SHA-256 of the file that was at the path when the run planned this.
    before: Option<String>,
}

/// What a run is about to change below `root`.
pub(crate) struct Commit {
    root: PathBuf,
    staging: Staging,
    journal: Journal,
    count: usize,
}

impl Commit {
    pub(super) fn new(root: PathBuf, staging: Staging) -> Self {
        let journal = Journal {
            staging: format!("{STAGING}{}", staging.unique),
            ..Journal::default()
        };
        Self {
            root,
            staging,
            journal,
            count: 0,
        }
    }

    /// Where to put a file of the staging directory.
    pub(super) fn staging_path(&self, name: &str) -> PathBuf {
        self.staging.dir.join(name)
    }

    /// Moves `staged`, a file of the staging directory, to `target`.
    pub(super) fn move_in(&mut self, staged: &Path, target: String) {
        let name = staged.file_name().unwrap_or_default();
        let planned = Move {
            staged: name.to_string_lossy().into_owned(),
            before: None,
        };
        self.journal.moves.insert(target, planned);
    }

    /// Deletes `path` if it still has the SHA-256 `digest`.
    pub(super) fn remove(&mut self, path: String, digest: String) {
        self.journal.removes.insert(path, digest);
    }

    /// Makes `bytes` the content of `target`.
    pub(crate) fn put(&mut self, target: &str, bytes: &[u8]) -> io::Result<()> {
        self.count += 1;
        let staged = self.staging_path(&format!("put-{}", self.count));
        std::fs::write(&staged, bytes)?;
        self.move_in(&staged, target.to_owned());
        Ok(())
    }

    /// Where the content that `path` will have is now. `None` if there will be no such file.
    fn source(&self, path: &str) -> Option<PathBuf> {
        if let Some(planned) = self.journal.moves.get(path) {
            return Some(self.staging_path(&planned.staged));
        }
        let file = self.root.join(path);
        (!self.journal.removes.contains_key(path) && file.is_file()).then_some(file)
    }

    pub(crate) fn exists(&self, path: &str) -> bool {
        self.source(path).is_some()
    }

    pub(crate) fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let source = self
            .source(path)
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        std::fs::read(source)
    }

    /// The files that the directory `dir` will hold.
    pub(crate) fn files(&self, dir: &str) -> io::Result<BTreeSet<String>> {
        let mut found = BTreeSet::new();
        match std::fs::read_dir(self.root.join(dir)) {
            Ok(entries) => {
                for entry in entries {
                    if let Some(name) = entry?.file_name().to_str() {
                        found.insert(format!("{dir}/{name}"));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let inside = |path: &&String| path.rsplit_once('/').is_some_and(|(at, _)| at == dir);
        found.extend(self.journal.moves.keys().filter(inside).cloned());
        found.retain(|path| self.exists(path));
        Ok(found)
    }

    /// Makes the changes.
    pub(crate) fn commit(mut self) -> io::Result<()> {
        // What can be seen to fail is looked at before the first change.
        for (target, planned) in &mut self.journal.moves {
            let file = self.root.join(target);
            if file.is_file() {
                planned.before = Some(file_digest(&file)?);
            }
            if file.is_dir() {
                return Err(io::Error::other(format!(
                    "{} is a directory, where a file has to go",
                    file.display()
                )));
            }
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent)?;
            }
        }
        step()?;
        write_journal(&self.root, &self.journal)?;
        self.staging.keep = true;
        apply(&self.root, &mut self.journal, false)
    }
}

fn write_journal(root: &Path, journal: &Journal) -> io::Result<()> {
    let bytes = serde_json::to_vec(journal).map_err(io::Error::other)?;
    write_atomic(&root.join(JOURNAL), &bytes)
}

/// Every step may have been made before, by the run that wrote the journal. `later` says that
/// this is another run, so that the files it is to replace may have changed since.
fn apply(root: &Path, journal: &mut Journal, later: bool) -> io::Result<()> {
    let staging = root.join(&journal.staging);
    // Without the staging directory nothing can be finished, and nothing may be deleted.
    if staging.is_dir() {
        if !journal.removes.is_empty() {
            for (path, digest) in &journal.removes {
                step()?;
                let file = root.join(path);
                if file.is_file() && file_digest(&file)? == *digest {
                    std::fs::remove_file(file)?;
                }
            }
            // Never again: on a disk that ignores case a new file can answer to an old path.
            journal.removes.clear();
            step()?;
            write_journal(root, journal)?;
        }
        for (target, planned) in &journal.moves {
            step()?;
            let from = staging.join(&planned.staged);
            if from.is_file() {
                let to = root.join(target);
                if later && to.is_file() {
                    let found = file_digest(&to)?;
                    if planned.before.as_ref() != Some(&found) && found != file_digest(&from)? {
                        return Err(io::Error::other(format!(
                            "{} has changed since then; move it away to go on",
                            to.display()
                        )));
                    }
                }
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(from, to)?;
            }
        }
    }
    step()?;
    std::fs::remove_file(root.join(JOURNAL))?;
    if staging.is_dir() {
        std::fs::remove_dir_all(staging)?;
    }
    Ok(())
}

/// Finishes the run that stopped half way below `root`, if there is one. To be called before
/// anything below `root` is read.
pub(crate) fn recover(root: &Path) -> io::Result<()> {
    let path = root.join(JOURNAL);
    if !path.is_file() {
        return Ok(());
    }
    let failed = |e: &dyn std::fmt::Display| {
        io::Error::other(format!(
            "cannot finish the export that stopped half way, listed in {}: {e}",
            path.display()
        ))
    };
    let mut journal: Journal =
        serde_json::from_slice(&std::fs::read(&path)?).map_err(|e| failed(&e))?;
    // It lies in the output directory, so it may name nothing outside of it.
    let inside = |path: &String| {
        Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    };
    let single = |name: &String| inside(name) && !name.is_empty() && !name.contains('/');
    let safe = single(&journal.staging)
        && journal.staging.starts_with(STAGING)
        && journal.removes.keys().all(inside)
        && journal.moves.keys().all(inside)
        && journal
            .moves
            .values()
            .all(|planned| single(&planned.staged));
    if !safe {
        return Err(failed(&"it names a path outside of the output"));
    }
    apply(root, &mut journal, true).map_err(|e| failed(&e))
}

#[cfg(not(test))]
#[allow(clippy::unnecessary_wraps)]
fn step() -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
use fault::step;

/// Stops a commit at a chosen step, as a killed process or a full disk would.
#[cfg(test)]
pub(crate) mod fault {
    use std::cell::Cell;
    use std::io;

    thread_local! {
        static LEFT: Cell<usize> = const { Cell::new(usize::MAX) };
    }

    /// Lets `steps` more steps pass on this thread, and fails all after them.
    pub(crate) fn after(steps: usize) {
        LEFT.set(steps);
    }

    pub(crate) fn never() {
        LEFT.set(usize::MAX);
    }

    pub(super) fn step() -> io::Result<()> {
        let left = LEFT.get();
        if left == 0 {
            return Err(io::Error::other("injected failure"));
        }
        LEFT.set(left - 1);
        Ok(())
    }
}
