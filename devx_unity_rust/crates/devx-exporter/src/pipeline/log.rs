//! The job log: one JSON event per line, appended as the run goes. What the run owns in the
//! output directory is what this log says it published.

use super::{PipelineError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

/// SHA-256 by the path below the output directory.
pub type Files = BTreeMap<String, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Planned {
    pub step: String,
    pub unit: String,
    pub key: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub(super) enum Event {
    Run {
        profile: PathBuf,
    },
    Plan {
        jobs: Vec<Planned>,
    },
    Job {
        key: String,
        step: String,
        unit: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Written before the output changes, so that a run stopped in the middle still owns
    /// what it had moved there.
    Publishing {
        /// The profile whose files these are.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<PathBuf>,
        files: Files,
    },
    Published {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<PathBuf>,
        files: Files,
    },
    End,
}

#[derive(Debug, Default)]
pub(super) struct State {
    pub profile: Option<PathBuf>,
    pub planned: Vec<Planned>,
    /// The error of each job that has ended, by key.
    pub ended: BTreeMap<String, Option<String>>,
    pub published: Files,
    pub publishing: Files,
    /// The profile that made what was published last.
    pub publisher: Option<PathBuf>,
    pub complete: bool,
}

impl State {
    pub(super) fn read(path: &Path) -> Result<Self> {
        let mut state = Self::default();
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(state),
            Err(e) => return Err(e.into()),
        };
        let mut lines = text.split_inclusive('\n').peekable();
        while let Some(line) = lines.next() {
            let event = match serde_json::from_str::<Event>(line) {
                Ok(event) => event,
                // The last line of a run that was killed while writing it.
                Err(_) if lines.peek().is_none() && !line.ends_with('\n') => break,
                Err(e) => {
                    return Err(PipelineError::Other(format!(
                        "{} is damaged: {e}",
                        path.display()
                    )));
                }
            };
            match event {
                Event::Run { profile } => state.profile = Some(profile),
                // The surveys are planned first, then the exports.
                Event::Plan { jobs } => state.planned.extend(jobs),
                Event::Job { key, error, .. } => {
                    state.ended.insert(key, error);
                }
                Event::Publishing { profile, files } => {
                    inside(&files, path)?;
                    if !files.is_empty() {
                        state.publisher = profile.or(state.publisher);
                    }
                    state.publishing = files;
                }
                Event::Published { profile, files } => {
                    inside(&files, path)?;
                    if !files.is_empty() {
                        state.publisher = profile.or(state.publisher);
                    }
                    state.published = files;
                    state.publishing.clear();
                }
                Event::End => state.complete = true,
            }
        }
        Ok(state)
    }

    /// Every content that a path of the output may have and still be this pipeline's.
    pub(super) fn owned(&self) -> BTreeMap<String, BTreeSet<String>> {
        let mut owned: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for (path, sha) in self.published.iter().chain(&self.publishing) {
            owned.entry(path.clone()).or_default().insert(sha.clone());
        }
        owned
    }
}

/// The log lies in the output directory, so what it names may not lead outside of it.
fn inside(files: &Files, log: &Path) -> Result<()> {
    let outside = files.keys().find(|file| {
        file.is_empty()
            || Path::new(file)
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
    });
    match outside {
        None => Ok(()),
        Some(file) => Err(PipelineError::Other(format!(
            "{} is damaged: it names `{file}`, which is not a path below the output",
            log.display()
        ))),
    }
}

fn line(event: &Event) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(event).map_err(PipelineError::json)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(super) struct Log {
    file: std::fs::File,
}

impl Log {
    /// Replaces the log with `events` in one step, then appends to it.
    pub(super) fn rewrite(path: &Path, events: &[Event]) -> Result<Self> {
        let mut bytes = Vec::new();
        for event in events {
            bytes.extend(line(event)?);
        }
        crate::names::write_atomic(path, &bytes)?;
        let file = std::fs::OpenOptions::new().append(true).open(path)?;
        Ok(Self { file })
    }

    pub(super) fn append(&mut self, event: &Event) -> Result<()> {
        self.file.write_all(&line(event)?)?;
        self.file.sync_data()?;
        Ok(())
    }
}
