//! `devx_cli pipeline`: a whole export as one job for each bundle, so that it can be resumed
//! and does not need more memory than it is given.
//!
//! A job loads one bundle with the bundles it refers to, exports only the assets of that one
//! bundle, and ends. Its result is kept under the hash of everything it was made from: the tool,
//! the options and the contents of the bundles. The publish step then names the files of all
//! jobs as one export would have, writes one manifest and one loss record, and moves what
//! changed into the output directory.

mod job;
mod log;
mod profile;
mod publish;
mod schedule;
#[cfg(test)]
mod tests;
mod units;

pub use profile::{BevyStep, Export, GlbStep, Kind, Profile, Step, UnpackStep};
pub use publish::Synced;
pub use schedule::{Runner, Usage};

use crate::bevy_export::clips::{self, ClipPlan, ClipSurvey, JobClips};
use job::{JobRecord, JobSpec, JobUnit, Role};
use log::{Event, Log, Planned, State};
use sha2::{Digest, Sha256};
use devx_codecs::material_extras::ShaderRules;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{File, TryLockError};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use units::{Input, ScanCache};

/// Everything the pipeline keeps of its own, below the output directory.
const STATE: &str = ".devx-pipeline";

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Export(#[from] crate::ExportError),
    #[error("{0}")]
    Other(String),
}

impl PipelineError {
    fn json(e: serde_json::Error) -> Self {
        Self::Other(format!("JSON: {e}"))
    }
}

impl From<String> for PipelineError {
    fn from(e: String) -> Self {
        Self::Other(e)
    }
}

pub type Result<T> = std::result::Result<T, PipelineError>;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn file_digest(path: &Path) -> std::io::Result<String> {
    crate::index_cache::file_digest(path)
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    /// The profile; a resumed run takes the one of the log without it.
    pub profile: Option<PathBuf>,
    pub out: PathBuf,
    /// Jobs at the same time.
    pub jobs: usize,
    /// What this process and its jobs may hold together.
    pub max_memory_mb: u64,
    /// Goes on with a run that stopped or had failures.
    pub resume: bool,
    /// Lets the files that another profile published here be replaced.
    pub replace_profile: bool,
    pub runner: Runner,
}

#[derive(Debug, Default)]
pub struct Report {
    /// Bundles looked at before the export, for the animation clips.
    pub surveys: usize,
    pub surveys_cached: usize,
    pub planned: usize,
    pub cached: usize,
    pub exported: usize,
    /// What failed, and why.
    pub failed: Vec<(String, String)>,
    /// Nothing was published, because something failed and an earlier publish is there.
    pub held: bool,
    pub warnings: Vec<String>,
    pub synced: Synced,
    pub usage: Usage,
}

/// Held while a run changes the output directory. The lock is the system's, so it ends with the
/// process. The file stays: were it removed, one run could lock the old file and another a new
/// one. It names the process while it is held, and is empty after a run that ended.
struct Lock {
    file: File,
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Still locked here. Two outputs of the same runs are to hold the same bytes.
        let _ = self.file.set_len(0);
    }
}

impl Lock {
    fn path(state: &Path) -> PathBuf {
        state.join("lock")
    }

    /// The process id that the holder wrote, or 0.
    fn written(state: &Path) -> u32 {
        std::fs::read_to_string(Self::path(state))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    /// The process that holds the lock now.
    fn holder(state: &Path) -> Option<u32> {
        let file = File::open(Self::path(state)).ok()?;
        matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
            .then(|| Self::written(state))
    }

    fn take(state: &Path) -> Result<Self> {
        let mut file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(Self::path(state))?;
        // `status` holds the lock for a moment when it looks.
        let mut tries = 20;
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if tries > 0 => {
                    tries -= 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(PipelineError::Other(format!(
                        "process {} is running a pipeline in this directory",
                        Self::written(state)
                    )));
                }
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
        file.set_len(0)?;
        write!(file, "{}", std::process::id())?;
        Ok(Self { file })
    }
}

fn remove_dir(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// One entry of the plan.
struct Job {
    step: usize,
    input: PathBuf,
    /// The index of the primary unit in its input.
    primary: usize,
    spec: JobSpec,
    estimate: u64,
}

impl Job {
    fn unit(&self) -> &str {
        self.spec
            .units
            .iter()
            .find(|u| u.role == Role::Primary)
            .map_or("", |u| u.unit.id.as_str())
    }

    fn planned(&self, profile: &Profile) -> Planned {
        let step = &profile.steps[self.step].name;
        Planned {
            step: if self.spec.survey {
                format!("{step} (clip survey)")
            } else {
                step.clone()
            },
            unit: self.unit().to_owned(),
            key: self.spec.key.clone(),
        }
    }
}

/// Parsing and decoding hold several times the bytes of a bundle.
fn estimate(units: &[JobUnit]) -> u64 {
    let size: u64 = units.iter().map(|u| u.unit.size).sum();
    (96 << 20) + size.saturating_mul(10)
}

/// The scans of earlier runs of the same tool.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Scans {
    tool: String,
    units: ScanCache,
}

type Inputs = BTreeMap<PathBuf, Input>;

/// Lists and scans every input that the profile names.
fn open_inputs(profile: &Profile, state: &Path, tool: &str) -> Result<Inputs> {
    let cache_path = state.join("units.json");
    let known: Scans = std::fs::read(&cache_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(|scans: &Scans| scans.tool == tool)
        .unwrap_or_default();
    let mut found = Scans {
        tool: tool.to_owned(),
        units: ScanCache::new(),
    };
    let mut inputs = Inputs::new();
    for step in &profile.steps {
        if !inputs.contains_key(&step.input) {
            let input = Input::open(&step.input, &known.units, &mut found.units)?;
            inputs.insert(step.input.clone(), input);
        }
    }
    let bytes = serde_json::to_vec(&found).map_err(PipelineError::json)?;
    crate::names::write_atomic(&cache_path, &bytes)?;
    Ok(inputs)
}

/// The units that a step works on.
struct Selection {
    selected: Vec<usize>,
    /// Loaded beside them by a `glb` step, and offered to the showcase lists of a `bevy` one.
    context: BTreeSet<usize>,
    providers: units::Providers,
    /// Whether built-in groups are left out, as in one export over the whole input.
    has_public: bool,
}

fn internal(id: &str) -> bool {
    id.to_ascii_lowercase().contains("bin/data/")
}

fn select(step: &Step, input: &Input) -> Result<Selection> {
    let mut selected = input.matching(&step.bundles);
    if !step.except.is_empty() {
        let except: HashSet<usize> = input.matching(&step.except).into_iter().collect();
        selected.retain(|unit| !except.contains(unit));
    }
    let with = if step.with.is_empty() {
        Vec::new()
    } else {
        input.matching(&step.with)
    };
    if selected.is_empty() || (with.is_empty() && !step.with.is_empty()) {
        return Err(PipelineError::Other(format!(
            "step `{}` matches no bundle of {}",
            step.name,
            input.path.display()
        )));
    }
    if matches!(&step.export, Export::Glb(glb) if glb.file.is_some()) && selected.len() > 1 {
        return Err(PipelineError::Other(format!(
            "step `{}` names one `file`, but selects {} bundles",
            step.name,
            selected.len()
        )));
    }
    let providers = input.providers();
    let mut context: BTreeSet<usize> = with.iter().copied().collect();
    context.extend(input.dependencies(&providers, &with));
    if matches!(step.export, Export::Bevy(_)) {
        context.extend(input.dependencies(&providers, &selected));
        for unit in &selected {
            context.remove(unit);
        }
    }
    let has_public = input.units.iter().any(|u| !u.is_core() && !internal(&u.id));
    Ok(Selection {
        selected,
        context,
        providers,
        has_public,
    })
}

/// The job of one primary unit of a step: what it loads, and its key.
struct Recipe<'a> {
    step: usize,
    export: &'a Export,
    shaders: &'a ShaderRules,
    input: &'a Input,
    selection: &'a Selection,
    primary: usize,
    /// Loaded beside the primary unit and its dependencies.
    context: BTreeSet<usize>,
    survey: bool,
    clips: Option<JobClips>,
}

impl Recipe<'_> {
    fn job(self, state: &Path, tool: &str) -> Result<Job> {
        let primary = self.primary;
        let mut loaded = self
            .input
            .dependencies(&self.selection.providers, &[primary]);
        loaded.insert(primary);
        let units: Vec<JobUnit> = loaded
            .iter()
            .map(|&i| {
                (
                    i,
                    if i == primary {
                        Role::Primary
                    } else {
                        Role::Dependency
                    },
                )
            })
            .chain(
                self.context
                    .difference(&loaded)
                    .map(|&i| (i, Role::Context)),
            )
            .map(|(i, role)| JobUnit {
                unit: self.input.units[i].clone(),
                role,
            })
            .collect();
        let unit = &self.input.units[primary];
        let estimate = estimate(&units);
        let mut spec = JobSpec {
            key: String::new(),
            input: self.input.path.clone(),
            kind: self.input.kind,
            units,
            export: self.export.clone(),
            shaders: self.shaders.clone(),
            skip_internal: self.selection.has_public && (unit.is_core() || internal(&unit.id)),
            survey: self.survey,
            clips: self.clips,
            out: PathBuf::new(),
        };
        spec.key = job::key_of(tool, &spec)?;
        spec.out = state.join("tmp").join(&spec.key);
        Ok(Job {
            step: self.step,
            input: self.input.path.clone(),
            primary,
            spec,
            estimate,
        })
    }
}

/// The surveys that the animation clips of the `bevy` steps need: none for a step that has no
/// clip.
fn survey_jobs(
    profile: &Profile,
    inputs: &Inputs,
    selections: &[Selection],
    state: &Path,
    tool: &str,
) -> Result<Vec<Job>> {
    let mut jobs = Vec::new();
    for (number, (step, selection)) in profile.steps.iter().zip(selections).enumerate() {
        let input = &inputs[&step.input];
        let all = || selection.selected.iter().chain(&selection.context);
        if !matches!(step.export, Export::Bevy(_)) || !all().any(|&u| input.has_clips(u)) {
            continue;
        }
        let own = selection
            .selected
            .iter()
            .filter(|&&u| input.has_clips(u) || input.has_models(u));
        let offered = selection.context.iter().filter(|&&u| input.has_clips(u));
        for &primary in own.chain(offered) {
            let recipe = Recipe {
                step: number,
                export: &step.export,
                shaders: &profile.shaders,
                input,
                selection,
                primary,
                context: BTreeSet::new(),
                survey: true,
                clips: None,
            };
            jobs.push(recipe.job(state, tool)?);
        }
    }
    Ok(jobs)
}

/// The export jobs, in the order of the steps and then of the bundles.
fn export_jobs(
    profile: &Profile,
    inputs: &Inputs,
    selections: &[Selection],
    surveys: &[(Job, JobRecord)],
    state: &Path,
    tool: &str,
) -> Result<(Vec<Job>, BTreeMap<usize, ClipPlan>)> {
    let mut jobs = Vec::new();
    let mut plans = BTreeMap::new();
    for (number, (step, selection)) in profile.steps.iter().zip(selections).enumerate() {
        let input = &inputs[&step.input];
        // By unit, which is the order of the files.
        let seen: BTreeMap<usize, &ClipSurvey> = surveys
            .iter()
            .filter(|(job, _)| job.step == number)
            .filter_map(|(job, record)| Some((job.primary, record.survey.as_ref()?)))
            .collect();
        let selected: HashSet<usize> = selection.selected.iter().copied().collect();
        let plan = (!seen.is_empty()).then(|| {
            let surveys: Vec<(&ClipSurvey, bool)> = seen
                .iter()
                .map(|(unit, survey)| (*survey, selected.contains(unit)))
                .collect();
            clips::plan(&surveys)
        });
        let holders: HashMap<&str, usize> = seen
            .iter()
            .flat_map(|(unit, survey)| survey.files().map(|file| (file, *unit)))
            .collect();
        for &primary in &selection.selected {
            let mut context = BTreeSet::new();
            let mut taken = None;
            match &step.export {
                Export::Bevy(_) => {
                    if let Some(plan) = &plan {
                        let clips = seen
                            .get(&primary)
                            .map_or_else(JobClips::default, |survey| plan.for_job(survey));
                        context.extend(clips.files().filter_map(|f| holders.get(f).copied()));
                        taken = Some(clips);
                    }
                }
                _ => context.clone_from(&selection.context),
            }
            let recipe = Recipe {
                step: number,
                export: &step.export,
                shaders: &profile.shaders,
                input,
                selection,
                primary,
                context,
                survey: false,
                clips: taken,
            };
            jobs.push(recipe.job(state, tool)?);
        }
        if let Some(plan) = plan {
            plans.insert(number, plan);
        }
    }
    Ok((jobs, plans))
}

/// How the jobs of one phase went.
#[derive(Default)]
struct Phase {
    cached: usize,
    /// Why, by key.
    failures: BTreeMap<String, String>,
    usage: Usage,
}

/// Runs the jobs that are not cached, and logs each as it ends.
fn run_jobs(
    options: &RunOptions,
    state: &Path,
    jobs: &[Job],
    planned: &[Planned],
    log: &mut Log,
    progress: &mut dyn FnMut(&str),
) -> Result<Phase> {
    log.append(&Event::Plan {
        jobs: planned.to_vec(),
    })?;
    let kept = |key: &str| state.join("jobs").join(key);
    let mut phase = Phase::default();
    let mut pending = Vec::new();
    let mut queued = HashSet::new();
    for (index, job) in jobs.iter().enumerate() {
        if JobRecord::cached(&kept(&job.spec.key), &job.spec.key).is_some() {
            phase.cached += 1;
            log.append(&ended(&planned[index], None))?;
        } else if queued.insert(job.spec.key.clone()) {
            pending.push(schedule::Pending {
                index,
                spec: job.spec.clone(),
                estimate: job.estimate,
            });
        }
    }
    let to_run = pending.len();
    let mut finished = 0;
    let failures = &mut phase.failures;
    phase.usage = schedule::run(
        pending,
        &options.runner,
        options.jobs,
        options.max_memory_mb.saturating_mul(1 << 20),
        &mut |index, spec, failed| {
            finished += 1;
            let what = &planned[index];
            let failed = failed.or_else(|| {
                // What names the directory must not be part of what is kept in it.
                let _ = std::fs::remove_file(spec.out.join("spec.json"));
                let _ = std::fs::remove_file(spec.out.join("stderr.txt"));
                let to = kept(&spec.key);
                remove_dir(&to)
                    .and_then(|()| std::fs::rename(&spec.out, &to))
                    .err()
                    .map(|e| format!("the result cannot be kept: {e}"))
            });
            match &failed {
                None => progress(&format!(
                    "[{finished}/{to_run}] {} {}",
                    what.step, what.unit
                )),
                Some(reason) => {
                    progress(&format!(
                        "[{finished}/{to_run}] {} {} FAILED: {reason}",
                        what.step, what.unit
                    ));
                    failures.insert(spec.key.clone(), reason.clone());
                }
            }
            log.append(&ended(what, failed))
        },
    )?;
    Ok(phase)
}

fn ended(job: &Planned, error: Option<String>) -> Event {
    Event::Job {
        key: job.key.clone(),
        step: job.step.clone(),
        unit: job.unit.clone(),
        error,
    }
}

/// The names that `pick` asks for and that no job of its step made.
fn missing_picks(profile: &Profile, records: &[(usize, JobRecord)]) -> Vec<(String, String)> {
    let mut missing = Vec::new();
    for (number, step) in profile.steps.iter().enumerate() {
        let Export::Unpack(unpack) = &step.export else {
            continue;
        };
        let made: HashSet<String> = records
            .iter()
            .filter(|r| r.0 == number)
            .flat_map(|r| &r.1.staged)
            .map(|item| item.wanted_path())
            .collect();
        for (name, target) in &unpack.pick {
            if !made.contains(target) {
                let reason = "no selected bundle has a file of that name".to_owned();
                missing.push((format!("{}: pick `{name}`", step.name), reason));
            }
        }
    }
    missing
}

/// Runs a profile into `options.out`. `progress` gets a line for each job that ends.
pub fn run(options: &RunOptions, progress: &mut dyn FnMut(&str)) -> Result<Report> {
    std::fs::create_dir_all(&options.out)?;
    let out = options.out.canonicalize()?;
    let state = out.join(STATE);
    std::fs::create_dir_all(state.join("jobs"))?;
    let _lock = Lock::take(&state)?;
    let log_path = state.join("log.jsonl");
    let earlier = State::read(&log_path)?;
    let unfinished = earlier.profile.is_some() && !earlier.complete;
    if unfinished && !options.resume {
        return Err(PipelineError::Other(
            "the last run here did not finish: pass --resume to go on with it".to_owned(),
        ));
    }
    if options.resume && earlier.profile.is_none() {
        return Err(PipelineError::Other(
            "there is no run to resume here".to_owned(),
        ));
    }
    let profile_path = match &options.profile {
        Some(path) => path
            .canonicalize()
            .map_err(|e| PipelineError::Other(format!("{}: {e}", path.display())))?,
        None if options.resume => earlier.profile.clone().unwrap_or_default(),
        None => return Err(PipelineError::Other("a run needs a profile".to_owned())),
    };
    let owned = earlier.owned();
    // A log of an earlier form does not say who published, only which profile ran last.
    let publisher = earlier.publisher.as_ref().or(earlier.profile.as_ref());
    if !options.replace_profile
        && !owned.is_empty()
        && let Some(publisher) = publisher
        && *publisher != profile_path
    {
        return Err(PipelineError::Other(format!(
            "{} holds the files of the profile {}, which a run of {} would replace or remove: \
             pass --replace-profile to do that",
            out.display(),
            publisher.display(),
            profile_path.display()
        )));
    }
    let profile = Profile::read(&profile_path)?;
    // What a stopped run was in the middle of.
    remove_dir(&state.join("tmp"))?;
    remove_dir(&state.join("merge"))?;

    // Any rebuild may read or write differently, so the executable stands for the version.
    let tool = file_digest(&std::env::current_exe()?)?;
    let inputs = open_inputs(&profile, &state, &tool)?;
    let selections: Vec<Selection> = profile
        .steps
        .iter()
        .map(|step| select(step, &inputs[&step.input]))
        .collect::<Result<_>>()?;
    let mut log = Log::rewrite(
        &log_path,
        &[
            Event::Run {
                profile: profile_path.clone(),
            },
            Event::Published {
                profile: publisher.cloned(),
                files: earlier.published.clone(),
            },
            Event::Publishing {
                profile: publisher.cloned(),
                files: earlier.publishing.clone(),
            },
        ],
    )?;
    let kept = |key: &str| state.join("jobs").join(key);
    let record_of = |job: &Job, planned: &Planned| {
        JobRecord::cached(&kept(&job.spec.key), &job.spec.key)
            .ok_or_else(|| PipelineError::Other(format!("the result of {} is gone", planned.unit)))
    };
    let mut report = Report::default();

    // The bundles whose models and clips have to be looked at before anything is exported.
    let jobs = survey_jobs(&profile, &inputs, &selections, &state, &tool)?;
    let mut planned: Vec<Planned> = jobs.iter().map(|j| j.planned(&profile)).collect();
    report.surveys = jobs.len();
    let mut surveys = Vec::new();
    if !jobs.is_empty() {
        let phase = run_jobs(options, &state, &jobs, &planned, &mut log, progress)?;
        report.surveys_cached = phase.cached;
        report.usage = phase.usage;
        for (job, what) in jobs.into_iter().zip(&planned) {
            if let Some(reason) = phase.failures.get(&job.spec.key) {
                let name = format!("{}: {}", what.step, what.unit);
                report.failed.push((name, reason.clone()));
                continue;
            }
            let record = record_of(&job, what)?;
            report.warnings.extend(record.warnings.iter().cloned());
            surveys.push((job, record));
        }
    }
    let failed_surveys = report.failed.len();

    let (jobs, plans) = export_jobs(&profile, &inputs, &selections, &surveys, &state, &tool)?;
    drop(surveys);
    let exports: Vec<Planned> = jobs.iter().map(|j| j.planned(&profile)).collect();
    report.planned = jobs.len();
    let phase = run_jobs(options, &state, &jobs, &exports, &mut log, progress)?;
    report.cached = phase.cached;
    report.usage.peak_total = report.usage.peak_total.max(phase.usage.peak_total);
    report.usage.peak_job = report.usage.peak_job.max(phase.usage.peak_job);

    let mut records = Vec::new();
    let mut done = Vec::new();
    for (index, job) in jobs.iter().enumerate() {
        let what = &exports[index];
        if let Some(reason) = phase.failures.get(&job.spec.key) {
            report
                .failed
                .push((format!("{}: {}", what.step, what.unit), reason.clone()));
            continue;
        }
        let record = record_of(job, what)?;
        report.warnings.extend(record.warnings.iter().cloned());
        records.push((job.step, record));
        done.push(index);
    }
    planned.extend(exports);
    report.exported = report.planned - report.cached - (report.failed.len() - failed_surveys);
    report.failed.extend(missing_picks(&profile, &records));

    let finished: Vec<publish::Finished<'_>> = records
        .into_iter()
        .zip(&done)
        .map(|((step, record), &index)| publish::Finished {
            number: step,
            step: &profile.steps[step],
            input: &jobs[index].input,
            record,
            dir: kept(&jobs[index].spec.key),
        })
        .collect();
    let complete = report.failed.is_empty();
    // Without what failed, the manifest and the names would be those of less than was published.
    report.held = !complete && !owned.is_empty();
    if !report.held {
        let merge = state.join("merge");
        publish::assemble(&merge, &out, &finished, &plans)?;
        report.synced = publish::sync(&merge, &out, &owned, &profile_path, &mut log)?;
        remove_dir(&merge)?;
    }
    remove_dir(&state.join("tmp"))?;

    if complete {
        let wanted: HashSet<&str> = planned.iter().map(|p| p.key.as_str()).collect();
        for entry in std::fs::read_dir(state.join("jobs"))? {
            let entry = entry?;
            if !wanted.contains(entry.file_name().to_string_lossy().as_ref()) {
                remove_dir(&entry.path())?;
            }
        }
        // The log of a finished run does not say how it got there.
        let published = State::read(&log_path)?.published;
        let mut events = vec![
            Event::Run {
                profile: profile_path.clone(),
            },
            Event::Plan {
                jobs: planned.clone(),
            },
        ];
        events.extend(planned.iter().map(|job| ended(job, None)));
        events.push(Event::Published {
            profile: Some(profile_path),
            files: published,
        });
        events.push(Event::End);
        Log::rewrite(&log_path, &events)?;
    }
    report.usage.peak_self = schedule::own_peak();
    Ok(report)
}

/// Runs the one job of a spec file, for [`Runner::Process`].
pub fn run_job(spec: &Path) -> Result<()> {
    let spec: JobSpec =
        serde_json::from_slice(&std::fs::read(spec)?).map_err(PipelineError::json)?;
    job::execute(&spec)
}

#[derive(Debug, Default)]
pub struct StepStatus {
    pub planned: usize,
    pub done: usize,
    pub failed: usize,
}

#[derive(Debug, Default)]
pub struct Status {
    pub profile: PathBuf,
    /// The process that is running here now.
    pub running: Option<u32>,
    pub complete: bool,
    pub steps: BTreeMap<String, StepStatus>,
    /// Step and bundle, and why.
    pub failed: Vec<(String, String)>,
    pub published: usize,
    /// Published files that are gone or have changed.
    pub changed: Vec<String>,
}

/// What the log of `out` says, and whether the published files are still as written.
pub fn status(out: &Path) -> Result<Status> {
    let state = out.join(STATE);
    let log = State::read(&state.join("log.jsonl"))?;
    let Some(profile) = log.profile.clone() else {
        return Err(PipelineError::Other(format!(
            "no pipeline has run in {}",
            out.display()
        )));
    };
    let mut status = Status {
        profile,
        running: Lock::holder(&state),
        complete: log.complete,
        published: log.published.len(),
        ..Status::default()
    };
    for job in &log.planned {
        let step = status.steps.entry(job.step.clone()).or_default();
        step.planned += 1;
        match log.ended.get(&job.key) {
            Some(None) => step.done += 1,
            Some(Some(reason)) => {
                step.failed += 1;
                let what = format!("{}: {}", job.step, job.unit);
                status.failed.push((what, reason.clone()));
            }
            None => {}
        }
    }
    for (path, sha) in &log.published {
        let file = out.join(path);
        let regular = file.symlink_metadata().is_ok_and(|m| m.is_file());
        if !(regular && file_digest(&file).is_ok_and(|found| found == *sha)) {
            status.changed.push(path.clone());
        }
    }
    Ok(status)
}
