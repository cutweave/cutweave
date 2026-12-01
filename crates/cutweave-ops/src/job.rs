// SPDX-License-Identifier: GPL-3.0-or-later
//! The `job` namespace (WP-1D.07; arch §5.1, §7, §14): `job.status`, `job.list`, `job.wait`,
//! `job.wait_all` and `job.cancel` over the engine's [`JobManager`].
//!
//! Jobs are engine state, not document state, so these are engine commands whose `Context` is
//! the [`JobManager`]. The four readers are read-only engine commands (`readOnlyHint`,
//! idempotent, never journaled), like `edit.history`; `job.status` and `job.wait` are MCP core
//! tools (arch §14, R21) and `job.wait_all` is deliberately not one (ADR-0056). `job.cancel`
//! changes only job state, which is not persisted: it is not undoable and is declared
//! `journaled = false`, so it is never journaled or replayed.
//!
//! `job.wait` and `job.wait_all` block their caller for up to [`MAX_WAIT_MS`]: the engine must
//! dispatch them off async executor threads (or call [`JobManager::wait_async`] directly).

use std::time::{Duration, Instant};

use cutweave_commands::{
    Annotations, CmdError, CommandSpec, Described, EngineCommand, EntryKind, McpExposure,
    Registrable, Registry, RegistryError, ResourceKind, Scope, command, wire,
};
use cutweave_jobs::{JobFilter, JobId, JobInfo, JobKind, JobManager, JobState};
use cutweave_model::MediaId;

use crate::detail::Detail;

/// `job.wait` and `job.wait_all` timeout when none is given.
pub const DEFAULT_WAIT_MS: u32 = 30_000;
/// Longest `job.wait` (and `job.wait_all`) timeout; longer ones are capped to it.
pub const MAX_WAIT_MS: u32 = 60_000;
/// Default page size of `job.list`.
pub const DEFAULT_JOB_LIST_LIMIT: u32 = 50;
/// Largest page size of `job.list`.
pub const MAX_JOB_LIST_LIMIT: u32 = 500;
/// Most jobs one `job.wait_all` may name: what the largest `media.import` (256 paths) can
/// queue with the engine's three analysis stages, and some room above it.
pub const MAX_WAIT_ALL_JOBS: usize = 1024;

/// Registers the `job.*` commands.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<JobStatus>()?
        .register::<JobList>()?
        .register::<JobWait>()?
        .register::<JobWaitAll>()?
        .register::<JobCancel>()?;
    Ok(())
}

/// The spec of a read-only engine command (the `#[command]` macro cannot declare one).
const fn reader(
    name: &'static str,
    summary: &'static str,
    mcp: McpExposure,
    rust_type: &'static str,
) -> CommandSpec {
    CommandSpec {
        name,
        summary,
        kind: EntryKind::Engine,
        undoable: false,
        view: false,
        scope: Scope::Any,
        mcp,
        annotations: Annotations {
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
        },
        secret_fields: &[],
        rust_type,
    }
}

fn unknown(id: JobId) -> CmdError {
    CmdError::not_found(ResourceKind::Job, id)
}

// ----- job.status ----------------------------------------------------------------------------

/// Gets a background job's state (`queued`, `running`, `succeeded`, `failed`, `cancelled`),
/// progress and error. Finished jobs are remembered for a while (the last few hundred), then
/// `NotFound`.
#[wire]
pub struct JobStatus {
    /// The job (from `media.import`'s `job_ids`, `export.start`, …).
    pub id: JobId,
}

impl Described for JobStatus {
    const SPEC: CommandSpec = reader(
        "job.status",
        "Get a background job's state, progress and error (analysis, export)",
        McpExposure::Core,
        "JobStatus",
    );
}

impl Registrable for JobStatus {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<JobStatus>().map(drop)
    }
}

impl EngineCommand for JobStatus {
    type Context = JobManager;
    type Output = JobInfo;

    fn run(&self, jobs: &mut JobManager) -> Result<JobInfo, CmdError> {
        jobs.status(self.id).ok_or_else(|| unknown(self.id))
    }
}

// ----- job.list ------------------------------------------------------------------------------

/// Lists background jobs, newest first: unfinished ones and recently finished ones, optionally
/// only those of one asset, state or kind.
#[wire]
pub struct JobList {
    /// Only jobs working on this media asset.
    #[serde(default)]
    pub media_id: Option<MediaId>,
    /// Only jobs in this state (e.g. `running`).
    #[serde(default)]
    pub state: Option<JobState>,
    /// Only jobs of this kind.
    #[serde(default)]
    pub kind: Option<JobKind>,
    /// Most jobs returned, `1..=500` (default 50).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// Result of `job.list`.
#[wire]
pub struct JobListOutput {
    /// The jobs, newest first.
    pub jobs: Vec<JobInfo>,
    /// How many jobs are unfinished (queued or running) in total, whatever the filter.
    pub active: u32,
}

impl Described for JobList {
    const SPEC: CommandSpec = reader(
        "job.list",
        "List background jobs, newest first (filter by media, state or kind)",
        McpExposure::Catalog,
        "JobList",
    );
}

impl Registrable for JobList {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<JobList>().map(drop)
    }
}

impl EngineCommand for JobList {
    type Context = JobManager;
    type Output = JobListOutput;

    fn run(&self, jobs: &mut JobManager) -> Result<JobListOutput, CmdError> {
        let limit = self.limit.unwrap_or(DEFAULT_JOB_LIST_LIMIT);
        if !(1..=MAX_JOB_LIST_LIMIT).contains(&limit) {
            return Err(CmdError::invalid(
                "/limit",
                format!("the limit must be 1..={MAX_JOB_LIST_LIMIT}"),
            ));
        }
        let filter = JobFilter {
            media_id: self.media_id,
            state: self.state,
            kind: self.kind,
        };
        Ok(JobListOutput {
            jobs: jobs.list(&filter, limit as usize),
            active: u32::try_from(jobs.active()).unwrap_or(u32::MAX),
        })
    }
}

// ----- job.wait ------------------------------------------------------------------------------

/// Waits for a background job to finish, at most `timeout_ms` (default 30 s, capped at 60 s),
/// and returns its state: at once for a finished job, as soon as it finishes, or still
/// `queued`/`running` with its progress when the time is up (call again to keep waiting).
///
/// It waits for one job. For several — `media.import` returns one job per analysis stage of
/// each new file in `job_ids` — `job.wait_all` waits for the whole list in one call, and
/// `job.list` with the asset's `media_id`, or its `active` count, says what is still
/// unfinished without waiting. A job's `label` names what it does (`index`, `thumbnails`,
/// `waveform`), so a caller that only needs frames can wait for the `index` job alone.
#[wire]
pub struct JobWait {
    /// The job.
    pub job_id: JobId,
    /// How long to wait in milliseconds (default 30000; values above 60000 are capped; 0
    /// returns the current state).
    #[serde(default)]
    pub timeout_ms: Option<u32>,
}

impl Described for JobWait {
    const SPEC: CommandSpec = reader(
        "job.wait",
        "Wait up to timeout_ms (max 60 s) for a background job to finish; returns its state",
        McpExposure::Core,
        "JobWait",
    );
}

impl Registrable for JobWait {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<JobWait>().map(drop)
    }
}

impl JobWait {
    /// The time this call waits at most.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        let ms = self.timeout_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS);
        Duration::from_millis(u64::from(ms))
    }
}

impl EngineCommand for JobWait {
    type Context = JobManager;
    type Output = JobInfo;

    fn run(&self, jobs: &mut JobManager) -> Result<JobInfo, CmdError> {
        jobs.wait(self.job_id, self.timeout())
            .ok_or_else(|| unknown(self.job_id))
    }
}

// ----- job.wait_all --------------------------------------------------------------------------

/// Result of `job.wait_all`.
#[wire]
pub struct JobWaitAllOutput {
    /// The jobs that are not `succeeded`, in request order: what is still queued or running
    /// and what failed or was cancelled, with the progress and error of each. With
    /// `detail: "full"` it is every job named in the request instead, in request order.
    pub jobs: Vec<JobInfo>,
    /// How many jobs the request named.
    pub total: u32,
    /// How many of them succeeded.
    pub succeeded: u32,
    /// How many failed (a stage whose required stage failed counts here too).
    pub failed: u32,
    /// How many were cancelled.
    pub cancelled: u32,
    /// How many are still queued or running: 0 when the wait ran out of jobs rather than out
    /// of time.
    pub pending: u32,
    /// Whether every job the request named has finished (`pending == 0`), however it ended.
    pub all_done: bool,
}

/// Waits for the background jobs you name, and only those (ADR-0056): it returns when every
/// one of them is `succeeded`, `failed` or `cancelled`, or when `timeout_ms` passes, whichever
/// comes first. One call waits for everything an import queued — `media.import` returns one
/// job per analysis stage of each new file in `job_ids` — instead of one `job.wait` per id.
///
/// `timeout_ms` is one deadline for the **whole** call (default 30 s, capped at 60 s), not per
/// job; `0` reports the current state of each without waiting. When the deadline passes first,
/// the result still accounts for every job named, with `pending` above 0 and `all_done` false:
/// call again with the ids that are still queued or running. A job that fails does not end the
/// wait — the others are still waited for, and `failed` counts it — and the call cannot hang on
/// a stage whose prerequisite failed, because such a stage is itself marked `failed`.
///
/// There is deliberately no way to wait for "every job": jobs can be queued while this call
/// waits (by the desktop app, another connection, or an import's own proxy build), so "all" is
/// not a set a caller can name. Name the ids you were given.
///
/// An id the job manager does not know — never minted, or a finished job it no longer
/// remembers (it keeps the last few hundred) — fails the call with `NotFound` naming that id,
/// before anything is waited for, so a forgotten job is never mistaken for a pending one.
#[wire]
pub struct JobWaitAll {
    /// The jobs to wait for (1..=1024, no repeats), e.g. all of `media.import`'s `job_ids`.
    pub job_ids: Vec<JobId>,
    /// How long to wait in milliseconds for all of them together (default 30000; values above
    /// 60000 are capped; 0 returns the current states).
    #[serde(default)]
    pub timeout_ms: Option<u32>,
    /// `concise` (default) lists only the jobs that did not succeed, which is nothing at all
    /// when the wait is done; `full` lists every job named.
    #[serde(default)]
    pub detail: Option<Detail>,
}

impl Described for JobWaitAll {
    const SPEC: CommandSpec = reader(
        "job.wait_all",
        "Wait up to timeout_ms (max 60 s) for all the jobs you name; returns what is pending \
         or failed",
        McpExposure::Catalog,
        "JobWaitAll",
    );
}

impl Registrable for JobWaitAll {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<JobWaitAll>().map(drop)
    }
}

impl JobWaitAll {
    /// The time this call waits at most, for all its jobs together.
    #[must_use]
    pub fn timeout(&self) -> Duration {
        let ms = self.timeout_ms.unwrap_or(DEFAULT_WAIT_MS).min(MAX_WAIT_MS);
        Duration::from_millis(u64::from(ms))
    }

    /// How much the result says per job; `concise` unless the call asked for `full`.
    #[must_use]
    pub fn detail(&self) -> Detail {
        self.detail.unwrap_or(Detail::Concise)
    }

    fn check(&self) -> Result<(), CmdError> {
        if self.job_ids.is_empty() || self.job_ids.len() > MAX_WAIT_ALL_JOBS {
            return Err(CmdError::invalid(
                "/job_ids",
                format!("give 1..={MAX_WAIT_ALL_JOBS} job ids"),
            ));
        }
        for (i, id) in self.job_ids.iter().enumerate() {
            if self.job_ids[..i].contains(id) {
                return Err(CmdError::invalid(
                    format!("/job_ids/{i}"),
                    format!("`{id}` is listed twice"),
                ));
            }
        }
        Ok(())
    }
}

impl EngineCommand for JobWaitAll {
    type Context = JobManager;
    type Output = JobWaitAllOutput;

    fn run(&self, jobs: &mut JobManager) -> Result<JobWaitAllOutput, CmdError> {
        self.check()?;
        // Every id must be known before anything is waited for, so that a job the manager has
        // forgotten fails the call instead of looking like one that never finishes.
        for id in &self.job_ids {
            if jobs.status(*id).is_none() {
                return Err(unknown(*id));
            }
        }
        // One deadline for the whole call: each job gets whatever is left of it.
        let deadline = Instant::now() + self.timeout();
        let mut infos = Vec::with_capacity(self.job_ids.len());
        for id in &self.job_ids {
            let left = deadline.saturating_duration_since(Instant::now());
            let info = if left.is_zero() {
                jobs.status(*id)
            } else {
                jobs.wait(*id, left)
            };
            infos.push(info.ok_or_else(|| unknown(*id))?);
        }
        let total = u32::try_from(infos.len()).unwrap_or(u32::MAX);
        let mut succeeded: u32 = 0;
        let mut failed: u32 = 0;
        let mut cancelled: u32 = 0;
        let mut pending: u32 = 0;
        for info in &infos {
            match info.state {
                JobState::Succeeded => succeeded += 1,
                JobState::Failed => failed += 1,
                JobState::Cancelled => cancelled += 1,
                JobState::Queued | JobState::Running => pending += 1,
            }
        }
        // Concise leaves out the jobs that succeeded: when the wait is done and nothing failed
        // the list is empty, which is the whole of a happy result (an MCP reply carries its
        // JSON twice, as text and as `structuredContent`, so every field is paid for twice).
        let reported = match self.detail() {
            Detail::Full => infos,
            Detail::Concise => infos
                .into_iter()
                .filter(|i| i.state != JobState::Succeeded)
                .collect(),
        };
        Ok(JobWaitAllOutput {
            jobs: reported,
            total,
            succeeded,
            failed,
            cancelled,
            pending,
            all_done: pending == 0,
        })
    }
}

// ----- job.cancel ----------------------------------------------------------------------------

/// Cancels a background job. A queued job is cancelled at once; a running one stops within
/// 500 ms (`running` with `cancel_requested` until then; `job.wait` to see it end). Cancelling
/// a finished job changes nothing. Returns the job's state.
#[command(
    name = "job.cancel",
    summary = "Cancel a background job (stops within 500 ms; no effect once it finished)",
    engine,
    undoable = false,
    journaled = false,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct JobCancel {
    /// The job.
    pub id: JobId,
}

impl EngineCommand for JobCancel {
    type Context = JobManager;
    type Output = JobInfo;

    fn run(&self, jobs: &mut JobManager) -> Result<JobInfo, CmdError> {
        jobs.cancel(self.id).ok_or_else(|| unknown(self.id))
    }
}
