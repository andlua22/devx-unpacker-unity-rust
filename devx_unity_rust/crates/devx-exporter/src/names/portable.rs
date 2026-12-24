//! Staged files that leave one run and join another: a pipeline job writes its files under
//! tokens, and the publish step names the files of all jobs as one run would have.

use super::{
    Names, Owner, Staged, Token, file_digest, hex, is_json, join, replace_tokens, retoken_file,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PortableOwner {
    source_file: String,
    path_id: i64,
    label: String,
    variant: u8,
}

/// One claimed file of a run that was not finished.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Portable {
    pub dir: String,
    stem: String,
    pub ext: String,
    /// The name that documents and the manifest use for it until it gets its own.
    pub token_stem: String,
    /// The file name in the directory the files were put into.
    file: String,
    /// Extension and file name.
    companions: Vec<(String, String)>,
    shared: bool,
    owners: Vec<PortableOwner>,
}

impl Portable {
    pub(crate) fn token_path(&self) -> String {
        join(&self.dir, &self.token_stem, &self.ext)
    }

    /// The path it asked for, before any suffix.
    pub(crate) fn wanted_path(&self) -> String {
        join(&self.dir, &self.stem, &self.ext)
    }

    /// Whether a panel draws it, as its own image.
    pub(crate) fn of_a_panel(&self) -> bool {
        self.owners.iter().any(|o| o.variant != 0)
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// Links `from` to `to`, or copies it. A document is always copied, because it is rewritten
/// where it lies.
fn link_or_copy(from: &Path, to: &Path) -> io::Result<()> {
    if !is_json(to) && std::fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ())
}

impl Names {
    /// As [`Names::new`], with tokens that follow from `seed`, so that running a job again
    /// writes the same bytes.
    pub(crate) fn seeded(root: &Path, input: &Path, seed: &str) -> io::Result<Self> {
        let mut names = Self::new(root, input)?;
        names.token_run = Some(hex(&Sha256::digest(seed.as_bytes())[..12]));
        Ok(names)
    }

    /// The input that the source files of the following [`Names::owner`] calls are part of.
    pub(crate) fn set_input(&mut self, input: &Path) {
        if self.input != input {
            self.input = input.to_path_buf();
            self.origins.clear();
        }
    }

    /// Records where owners are relative to `base`, where the files will end up, rather than
    /// to the directory that they are named in.
    pub(crate) fn set_base(&mut self, base: &Path) {
        self.base = base.to_path_buf();
        self.origins.clear();
    }

    /// Ends this run without naming anything: moves the claimed files into `dir` and returns
    /// what is needed to [`Names::adopt`] them.
    pub(crate) fn detach(self, dir: &Path) -> io::Result<Vec<Portable>> {
        std::fs::create_dir_all(dir)?;
        let mut out = Vec::with_capacity(self.staged.len());
        for staged in &self.staged {
            let take = |from: &Path| -> io::Result<String> {
                let name = file_name(from);
                // An object that was claimed twice has been moved already.
                if from.is_file() {
                    std::fs::rename(from, dir.join(&name))?;
                }
                Ok(name)
            };
            let companions = staged
                .companions
                .iter()
                .map(|(ext, file)| Ok((ext.clone(), take(file)?)))
                .collect::<io::Result<_>>()?;
            out.push(Portable {
                dir: staged.dir.clone(),
                stem: staged.stem.clone(),
                ext: staged.ext.clone(),
                token_stem: staged.token_stem.clone(),
                file: take(&staged.file)?,
                companions,
                shared: staged.shared,
                owners: staged
                    .owners
                    .iter()
                    .map(|o| PortableOwner {
                        source_file: o.source_file.clone(),
                        path_id: o.path_id,
                        label: o.label.clone(),
                        variant: o.variant,
                    })
                    .collect(),
            });
        }
        Ok(out)
    }

    fn portable_owner(&mut self, owner: &PortableOwner) -> Owner {
        Owner {
            variant: owner.variant,
            ..self.owner(&owner.source_file, owner.path_id, &owner.label)
        }
    }

    /// Takes a detached file into this run. Returns the token that stands for it here, and
    /// the index of the staged file if it did not join an identical image.
    pub(crate) fn adopt(
        &mut self,
        item: &Portable,
        files: &Path,
    ) -> io::Result<(String, Option<usize>)> {
        let owners: Vec<Owner> = item.owners.iter().map(|o| self.portable_owner(o)).collect();
        let source = files.join(&item.file);
        let key = if item.shared {
            let digest = file_digest(&source)?;
            let key = (item.dir.clone(), item.stem.clone(), digest);
            if let Some(&index) = self.shared.get(&key) {
                let staged = &mut self.staged[index];
                staged.owners.extend(owners);
                return Ok((staged.token_stem.clone(), None));
            }
            Some(key)
        } else {
            None
        };
        let Token {
            stem, file, index, ..
        } = self.stage(&item.dir, &item.ext);
        link_or_copy(&source, &file)?;
        let mut companions = Vec::with_capacity(item.companions.len());
        for (ext, name) in &item.companions {
            let to = self.staging.dir.join(format!("{index}.{ext}"));
            link_or_copy(&files.join(name), &to)?;
            companions.push((ext.clone(), to));
        }
        self.staged.push(Staged {
            dir: item.dir.clone(),
            stem: item.stem.clone(),
            ext: item.ext.clone(),
            token_stem: stem.clone(),
            file,
            companions,
            shared: item.shared,
            owners,
        });
        let at = self.staged.len() - 1;
        if let Some(key) = key {
            self.shared.insert(key, at);
        }
        Ok((stem, Some(at)))
    }

    /// Puts the tokens of this run into the documents of an adopted file.
    pub(crate) fn retoken(&self, index: usize, tokens: &HashMap<String, String>) -> io::Result<()> {
        let staged = &self.staged[index];
        let companions = staged.companions.iter().map(|c| &c.1);
        for file in std::iter::once(&staged.file).chain(companions) {
            if is_json(file) {
                retoken_file(file, tokens)?;
            }
        }
        Ok(())
    }
}

/// [`replace_tokens`] for the texts that are not in a staged file: the manifest, warnings.
pub(crate) fn retoken_text(text: &str, tokens: &HashMap<String, String>) -> String {
    replace_tokens(text, tokens)
}
