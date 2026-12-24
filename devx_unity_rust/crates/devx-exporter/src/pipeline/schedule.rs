//! Runs jobs in processes of their own, no more at once than asked for and than fit in the
//! memory limit. The limit is held by sampling the resident size of the processes: it is not a
//! hard cap of the kernel's.

use super::job::{self, JobSpec};
use super::{PipelineError, Result};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const SAMPLE: Duration = Duration::from_millis(20);
const MB: u64 = 1 << 20;

/// How a job is run.
#[derive(Debug, Clone)]
pub enum Runner {
    /// In this process, one at a time and without a memory limit.
    Inline,
    /// A program and its arguments; the path of the job's spec file is added. It has to call
    /// [`super::run_job`], and should end when its standard input does.
    Process(Vec<OsString>),
}

pub(super) struct Pending {
    /// The place of the job in the plan.
    pub index: usize,
    pub spec: JobSpec,
    /// A guess of the memory it takes, in bytes.
    pub estimate: u64,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Usage {
    /// The largest sum of the resident sizes of this process and its jobs that was sampled.
    pub peak_total: u64,
    /// The largest resident size of one job that was sampled.
    pub peak_job: u64,
    /// The largest resident size of this process, over planning, jobs and publishing.
    pub peak_self: u64,
}

struct Running {
    job: Pending,
    child: Child,
    resident: u64,
    /// Started with no other job beside it, and none may join it.
    alone: bool,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Only still alive if the run is failing.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The largest resident size that this process has had, in bytes.
pub(super) fn own_peak() -> u64 {
    status_field("self", "VmHWM").unwrap_or(0)
}

/// A field of `/proc/<process>/status`, in bytes.
fn status_field(process: &str, field: &str) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{process}/status")).ok()?;
    let line = text.lines().find_map(|l| l.strip_prefix(field))?;
    let kilobytes: u64 = line
        .trim_start_matches(':')
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some(kilobytes * 1024)
}

fn spec_path(spec: &JobSpec) -> PathBuf {
    spec.out.join("spec.json")
}

fn start(command: &[OsString], job: Pending) -> Result<Running> {
    let path = spec_path(&job.spec);
    std::fs::create_dir_all(&job.spec.out)?;
    std::fs::write(
        &path,
        serde_json::to_vec(&job.spec).map_err(PipelineError::json)?,
    )?;
    let errors = std::fs::File::create(job.spec.out.join("stderr.txt"))?;
    let (program, arguments) = command
        .split_first()
        .ok_or_else(|| PipelineError::Other("no job command".to_owned()))?;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let child = Command::new(program)
        .args(arguments)
        .arg(&path)
        // Every thread that decodes holds memory of its own.
        .env("RAYON_NUM_THREADS", cores.min(4).to_string())
        .env("MALLOC_ARENA_MAX", "2")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(errors)
        .spawn()?;
    Ok(Running {
        job,
        child,
        resident: 0,
        alone: false,
    })
}

fn last_line(job: &Pending) -> String {
    std::fs::read_to_string(job.spec.out.join("stderr.txt"))
        .ok()
        .and_then(|text| {
            text.lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// Told of a job that ended: its place in the plan, its spec and why it failed, if it did.
pub(super) type Ended<'a> = dyn FnMut(usize, &JobSpec, Option<String>) -> Result<()> + 'a;

/// Runs every job. `done` is told about each as it ends, with why it failed if it did.
pub(super) fn run(
    pending: Vec<Pending>,
    runner: &Runner,
    jobs: usize,
    limit: u64,
    done: &mut Ended<'_>,
) -> Result<Usage> {
    let mut usage = Usage::default();
    let command = match runner {
        Runner::Inline => {
            for job in pending {
                std::fs::create_dir_all(&job.spec.out)?;
                let failed = job::execute(&job.spec).err().map(|e| e.to_string());
                done(job.index, &job.spec, failed)?;
            }
            return Ok(usage);
        }
        Runner::Process(command) => command,
    };
    // Each job that waits, and whether it has to run alone.
    let mut waiting: VecDeque<_> = pending.into_iter().map(|j| (j, false)).collect();
    let mut running: Vec<Running> = Vec::new();
    while !waiting.is_empty() || !running.is_empty() {
        let own = status_field("self", "VmRSS").unwrap_or(0);
        // Start what fits. A job that has to be alone waits for the others to end.
        while running.len() < jobs.max(1) && !running.iter().any(|r| r.alone) {
            let claimed: u64 = running.iter().map(|r| r.job.estimate.max(r.resident)).sum();
            let room = limit.saturating_sub(own + claimed);
            let next = waiting
                .iter()
                .position(|(job, alone)| running.is_empty() || !alone && job.estimate <= room);
            let Some((job, alone)) = next.and_then(|at| waiting.remove(at)) else {
                break;
            };
            let mut started = start(command, job)?;
            started.alone = alone;
            running.push(started);
        }

        std::thread::sleep(SAMPLE);
        let mut at = 0;
        while at < running.len() {
            let job = &mut running[at];
            let process = job.child.id().to_string();
            if let Some(resident) = status_field(&process, "VmRSS") {
                job.resident = resident;
            }
            // The high-water mark catches what happened between two samples.
            let peak = status_field(&process, "VmHWM")
                .unwrap_or(0)
                .max(job.resident);
            usage.peak_job = usage.peak_job.max(peak);
            let Some(status) = job.child.try_wait()? else {
                at += 1;
                continue;
            };
            let job = running.remove(at);
            let failed = (!status.success()).then(|| {
                let said = last_line(&job.job);
                if said.is_empty() {
                    format!("the job process ended with {status}")
                } else {
                    said
                }
            });
            done(job.job.index, &job.job.spec, failed)?;
        }

        let total = own + running.iter().map(|r| r.resident).sum::<u64>();
        usage.peak_total = usage.peak_total.max(total);
        if total > limit && !running.is_empty() {
            // The youngest job goes, to be run again on its own. A job that is on its own
            // already does not fit at all.
            let Some(mut job) = running.pop() else {
                continue;
            };
            let _ = job.child.kill();
            let _ = job.child.wait();
            let resident = job.resident;
            let pending = Pending {
                index: job.job.index,
                spec: job.job.spec.clone(),
                estimate: job.job.estimate.max(resident),
            };
            if running.is_empty() {
                let reason = format!(
                    "needs more memory than --max-memory-mb {} allows: {} MB when it was stopped",
                    limit / MB,
                    total / MB
                );
                done(pending.index, &pending.spec, Some(reason))?;
            } else {
                if pending.spec.out.is_dir() {
                    std::fs::remove_dir_all(&pending.spec.out)?;
                }
                waiting.push_front((pending, true));
            }
        }
    }
    Ok(usage)
}
