// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading a project's journal back: find the segment chain that continues the saved document,
//! summarize it ([`RecoveryAvailable`]) and replay it through the model ([`replay`]).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use cutweave_commands::{
    CheckpointLedger, DedupRecord, JournaledCommit, Patch, PatchOp, Rev, TxId, WallTime,
};
use cutweave_model::{MediaId, Project};
use serde_json::Value;

use super::{
    format::{Decoded, Entry, SegmentHeader, StopReason, decode_segment},
    ids::IdState,
};

/// One segment file, decoded.
#[derive(Debug)]
pub(crate) struct SegmentScan {
    pub path: PathBuf,
    pub file_len: u64,
    pub header: Option<SegmentHeader>,
    pub entries: Vec<Decoded>,
    /// Where and why decoding stopped before the end of the file.
    pub stop: Option<(u64, StopReason)>,
    /// When the file was last written, as the file system says (`None` where it cannot): the
    /// only time there is for records that cannot be read (#398).
    pub modified: Option<WallTime>,
}

impl SegmentScan {
    fn read(path: &Path) -> io::Result<SegmentScan> {
        let bytes = fs::read(path)?;
        let modified = fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
            .map(|since| {
                WallTime::from_millis(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
            });
        let (entries, mut stop) = decode_segment(&bytes);
        let header = if let Some(Entry::Header(h)) = entries.first().map(|d| &d.entry) {
            Some(h.clone())
        } else {
            if stop.is_none() {
                stop = Some(if entries.is_empty() {
                    // The file ends right after the magic: the write of the header, which goes
                    // out with the magic, was cut short. Torn, like a file that ends inside the
                    // magic or the header, so it holds nothing that was ever acknowledged.
                    (bytes.len() as u64, StopReason::Truncated)
                } else {
                    (0, StopReason::MissingHeader)
                });
            }
            None
        };
        Ok(SegmentScan {
            path: path.to_path_buf(),
            file_len: bytes.len() as u64,
            header,
            entries,
            stop,
            modified,
        })
    }
}

/// Whether stopping at a record for `reason` loses records, in the segment that ends the journal
/// (`at_end`) or in one that a later segment follows. A torn record (`Truncated`) at the end is
/// the write a crash cut short, never acknowledged, so nothing is lost with it. Anywhere else it
/// is not: the engine went on to write after it, so it was acknowledged, and so is whatever the
/// later segments hold. Every other reason stops at a record that may have been acknowledged.
fn stop_loses_records(reason: &StopReason, at_end: bool) -> bool {
    *reason != StopReason::Truncated || !at_end
}

/// The revision a journal file's name says its segment builds on: the writer names a segment
/// `<base-rev>.jnl`, or `<base-rev>-<k>.jnl` when that name is taken. `None` for any other name.
///
/// For a file whose header cannot be read, this is the only thing left that places it (#412):
/// a save starts its segment at the revision it saves, so a name past the saved document's
/// revision means a save after the one on disk started it, and a document write that never
/// landed left the work in it newer than the document.
fn named_base_rev(path: &Path) -> Option<Rev> {
    let stem = path.file_stem()?.to_str()?;
    let (rev, k) = stem
        .split_once('-')
        .map_or((stem, None), |(r, k)| (r, Some(k)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(rev) || !k.is_none_or(digits) {
        return None;
    }
    rev.parse().ok().map(Rev)
}

/// Every segment of a journal directory, and which of them continue the saved document.
#[derive(Debug, Default)]
pub(crate) struct DirScan {
    /// Segments with a header, oldest generation first.
    pub segments: Vec<SegmentScan>,
    /// Files that are not readable segments (no header).
    pub unreadable: Vec<SegmentScan>,
    /// Index of the newest segment whose header names the saved document; the chain is it and
    /// every later segment.
    pub chain_start: Option<usize>,
}

impl DirScan {
    /// Scans `dir` (missing: empty) for the document whose bytes hash to `doc_sha256`.
    pub(crate) fn read(dir: &Path, doc_sha256: &str) -> io::Result<DirScan> {
        let mut scan = DirScan::default();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(scan),
            Err(e) => return Err(e),
        };
        for entry in entries {
            let path = entry?.path();
            let is_segment = path.is_file()
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("jnl"));
            if !is_segment {
                continue;
            }
            let segment = SegmentScan::read(&path)?;
            if segment.header.is_some() {
                scan.segments.push(segment);
            } else {
                tracing::warn!(path = %path.display(), "journal file without a readable header; ignored");
                scan.unreadable.push(segment);
            }
        }
        scan.segments.sort_by_key(|s| {
            s.header
                .as_ref()
                .map_or((0, Rev::ZERO), |h| (h.generation, h.base_rev))
        });
        scan.chain_start = scan.segments.iter().rposition(|s| {
            s.header
                .as_ref()
                .is_some_and(|h| h.doc_sha256 == doc_sha256)
        });
        Ok(scan)
    }

    /// The highest generation seen (0 when none).
    pub(crate) fn max_generation(&self) -> u64 {
        self.segments
            .iter()
            .filter_map(|s| s.header.as_ref().map(|h| h.generation))
            .max()
            .unwrap_or(0)
    }

    /// The chain's segments.
    pub(crate) fn chain(&self) -> &[SegmentScan] {
        self.chain_start
            .map_or(&[][..], |start| &self.segments[start..])
    }

    /// The chain as read, without applying anything: `None` when it holds no transaction newer
    /// than the saved document and lost none either. Its count is only an upper bound on what a
    /// restore brings back, because a record can be read whole and still not apply (#396); what
    /// is offered is [`available`](Self::available).
    ///
    /// Unsaved work whose first record cannot be read is still unsaved work (#398): a chain that
    /// stops, before any transaction, at a record that may have been acknowledged (see
    /// [`stop_loses_records`]), and, when no segment continues the saved document, a journal
    /// file whose header cannot be read past a torn end ([`unreadable_loss`](Self::unreadable_loss)).
    /// Either is unsaved work with no transaction to count, so the person is told rather than
    /// the project opening as saved while the journal goes to the backups folder unannounced.
    /// Beside a chain that reads, a later save's segment whose header cannot be read
    /// ([`newer_unreadable`](Self::newer_unreadable), #412) is records lost the same way.
    fn read_unsaved(&self) -> Option<Unsaved> {
        let chain = self.chain();
        let Some(first) = chain.first() else {
            // Nothing says which document an unreadable file continues, and the saved document's
            // own segment is not among the readable ones, so it may be this one. With no
            // segment, the session starts the saved document at revision 0.
            let stop = self.unreadable_loss()?;
            let written = self
                .unreadable
                .iter()
                .find(|s| s.path == stop.segment)
                .and_then(|s| s.modified);
            return Some(Unsaved {
                records: 0,
                base_rev: Rev::ZERO,
                last_ts: written.unwrap_or(WallTime::UNIX_EPOCH),
                chain_incomplete: true,
            });
        };
        let base = first.header.as_ref()?;
        let mut rev = base.base_rev;
        let mut records = 0;
        let mut last_ts = None;
        let mut chain_incomplete = false;
        let mut lost = false;
        'segments: for (index, segment) in chain.iter().enumerate() {
            for decoded in &segment.entries {
                let Entry::Commit(c) = &decoded.entry else {
                    continue;
                };
                let c = &c.commit;
                if c.rev <= rev {
                    continue;
                }
                if c.prev_committed_rev != rev {
                    chain_incomplete = true;
                    lost = true;
                    break 'segments;
                }
                rev = c.rev;
                records += 1;
                last_ts = Some(c.at);
            }
            if let Some((_, reason)) = &segment.stop {
                chain_incomplete = true;
                lost = stop_loses_records(reason, index + 1 == chain.len());
                break;
            }
        }
        // A later save's segment that cannot be read holds work newer than the chain (#412).
        if self.newer_unreadable().is_some() {
            chain_incomplete = true;
            lost = true;
        }
        if records == 0 && !lost {
            return None;
        }
        // With no transaction read, when the journal was last written is the nearest there is
        // to when the lost ones were made.
        let last_ts = last_ts.unwrap_or_else(|| {
            chain
                .iter()
                .filter_map(|s| s.modified)
                .max()
                .unwrap_or(base.created_at)
        });
        Some(Unsaved {
            records,
            base_rev: base.base_rev,
            last_ts,
            chain_incomplete,
        })
    }

    /// Whether the journal holds unsaved work that needs a decision before the journal starts or
    /// the document is saved over it: a transaction newer than the saved document, or records
    /// lost where one may have been (#398).
    pub(crate) fn has_unsaved(&self) -> bool {
        self.read_unsaved().is_some()
    }

    /// Where reading stopped in a journal file whose header cannot be read, past a torn end, when
    /// no segment continues the saved document (#398): `None` when one does (that chain decides
    /// what is unsaved), or when every such file is only torn (an empty file, or one cut short
    /// in its magic or its header, holds nothing that was acknowledged). Of several, the one
    /// written last.
    ///
    /// A file beside a chain that reads is left to [`newer_unreadable`](Self::newer_unreadable),
    /// which tells a later save's segment from an older one by its name.
    fn unreadable_loss(&self) -> Option<ReplayStop> {
        if self.chain_start.is_some() {
            return None;
        }
        self.unreadable
            .iter()
            .filter_map(|s| {
                let (offset, reason) = s.stop.as_ref()?;
                // Its place in the journal is unknown; only a reason that loses records at the
                // journal's end counts, so a torn file never does.
                stop_loses_records(reason, true).then_some((s.modified, s, *offset, reason))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)))
            .map(|(_, s, offset, reason)| ReplayStop {
                segment: s.path.clone(),
                offset,
                reason: reason.clone(),
                at_end: true,
            })
    }

    /// Where reading stopped in a journal file whose header cannot be read, past a torn end, that
    /// a save after the saved document started (#412): beside a chain that reads, a file whose
    /// name says it builds on a later revision than the chain's first segment, which names the
    /// document on disk ([`named_base_rev`]). Every segment builds on a revision at least that of
    /// the one before it, so such a file is newer than the document: a save rotated the journal
    /// to it, the document write did not land, and the edits after it went there. `None` when no
    /// segment continues the saved document ([`unreadable_loss`](Self::unreadable_loss) speaks
    /// then), or when no such file is there. Of several, the one written last.
    ///
    /// An older segment is never reported, so a clean save stays silent: the previous journal it
    /// keeps builds on an earlier revision, or on the same one when the same revision was saved
    /// twice. That last case is also the one this cannot see: a save of the revision already on
    /// disk whose document write failed names its segment like the previous journal of a clean
    /// save, so an unreadable one is not reported (ADR-0057's #412 addendum). **Since filed
    /// (#412).**
    fn newer_unreadable(&self) -> Option<ReplayStop> {
        let base = self.chain().first()?.header.as_ref()?.base_rev;
        self.unreadable
            .iter()
            .filter(|s| named_base_rev(&s.path).is_some_and(|rev| rev > base))
            .filter_map(|s| {
                let (offset, reason) = s.stop.as_ref()?;
                // A torn file never counts: it was cut short before anything was acknowledged.
                stop_loses_records(reason, true).then_some((s.modified, s, *offset, reason))
            })
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)))
            .map(|(_, s, offset, reason)| ReplayStop {
                segment: s.path.clone(),
                offset,
                reason: reason.clone(),
                at_end: true,
            })
    }

    /// What a restore reports when no segment continues the saved document, so nothing is
    /// replayed: a stop at an unreadable journal file that may have continued it
    /// ([`unreadable_loss`](Self::unreadable_loss)), if any. The offer and the restore both use
    /// it, so they agree that records were lost.
    pub(crate) fn unreplayed_report(&self) -> ReplayReport {
        ReplayReport {
            stopped: self.unreadable_loss(),
            ..ReplayReport::default()
        }
    }

    /// What a restore of the chain onto `base` (the saved document, as the restore will see it)
    /// brings back: `None` when the journal holds no unsaved work (see
    /// [`read_unsaved`](Self::read_unsaved)).
    ///
    /// The scan alone cannot say: a record whose checksum and revision are good can still carry a
    /// patch whose preimages differ from the document, and replay stops there and restores
    /// neither it nor anything after it. Offering what the scan read promised work a restore
    /// then did not deliver, and warned of nothing (#396). So this is a dry run of the restore
    /// itself: the same replay, onto the same document, kept only for its count. It skips the
    /// invariant checks, which never stop a replay (ADR-0057), so a record that breaks one
    /// counts as restored, because it will be.
    ///
    /// When the first unsaved record cannot be read, nothing comes back and the offer says that
    /// records will be lost (#398): `records` 0, `last_rev` equal to `base_rev`, and `last_ts`
    /// when the journal was last written.
    pub(crate) fn available(&self, base: &Project) -> Option<RecoveryAvailable> {
        let unsaved = self.read_unsaved()?;
        let Some(dry) = replay_inner(self, base, true, false) else {
            // No segment continues the saved document; an unreadable file may have.
            return Some(RecoveryAvailable {
                records: 0,
                base_rev: unsaved.base_rev,
                last_rev: unsaved.base_rev,
                last_ts: unsaved.last_ts,
                chain_incomplete: unsaved.chain_incomplete,
                records_lost: self.unreplayed_report().records_lost(),
            });
        };
        debug_assert!(
            dry.report.applied <= unsaved.records,
            "replay restored more than the scan read"
        );
        Some(RecoveryAvailable {
            records: dry.report.applied,
            base_rev: unsaved.base_rev,
            last_rev: dry.rev,
            last_ts: dry.commits.last().map_or(unsaved.last_ts, |c| c.at),
            chain_incomplete: unsaved.chain_incomplete,
            records_lost: dry.report.records_lost(),
        })
    }
}

/// The journal's unsaved work as the scan reads it, before anything is applied.
struct Unsaved {
    /// Transactions newer than the saved document, up to the first record that cannot be read
    /// or does not continue the revision before it.
    records: usize,
    /// The committed revision of the saved document (0 when no segment continues it).
    base_rev: Rev,
    /// When the last of them was committed; with none read, when the journal was last written.
    last_ts: WallTime,
    /// See [`RecoveryAvailable::chain_incomplete`].
    chain_incomplete: bool,
}

/// Unsaved work found in the journal when a project is opened (arch §17): the recovery UI
/// offers to restore or discard it (`project.recover` / `project.discard_recovery`). Everything
/// in it is what a restore will do, found by replaying the journal before the offer is made
/// (#396), so the offer never promises more than the restore delivers. Unsaved work whose first
/// record cannot be read is offered too, with nothing to restore and `records_lost` set (#398),
/// so a journal the engine cannot read is never set aside in silence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryAvailable {
    /// Transactions committed after the last save that a restore will bring back.
    pub records: usize,
    /// The committed revision of the saved document (0, the revision the session starts it at,
    /// when no journal segment that can be read continues it).
    pub base_rev: Rev,
    /// The committed revision after the last of them (`base_rev` when none will come back).
    pub last_rev: Rev,
    /// When the last of them was committed; when none will come back, when the newest
    /// transaction the journal holds was; when no transaction can be read, when the journal was
    /// last written, as the file system says (#398).
    pub last_ts: WallTime,
    /// The chain of records does not run unbroken to the journal's end: it finishes in a torn
    /// or corrupt record, or a revision gap, so replay will stop before the end. **An ordinary
    /// crash sets this**, because the journal ends mid-write; that record was never
    /// acknowledged, so this says where reading stops, not that anything acknowledged is at
    /// risk: [`records_lost`](Self::records_lost) says that.
    pub chain_incomplete: bool,
    /// A restore will lose records: it will stop at a record it cannot read or apply, so that
    /// record and every record after it will not come back. The segment holding them is kept in
    /// the project's backups folder. This is
    /// [`ProjectRecoverOutput::records_lost`](crate::session::ProjectRecoverOutput) known before
    /// the restore instead of after it, by the same rule ([`ReplayReport::records_lost`]) from
    /// the same replay. A torn tail (at the journal's end) does not set it, and neither does a
    /// record that breaks a model invariant: that one is restored (ADR-0057).
    pub records_lost: bool,
}

/// Where replay stopped early, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayStop {
    /// The segment.
    pub segment: PathBuf,
    /// The offset of the record that was not replayed.
    pub offset: u64,
    /// Why.
    pub reason: StopReason,
    /// The segment ends the journal: no later segment was written after it. Only there is a
    /// torn record the write a crash cut short (see [`ReplayReport::records_lost`]). Also set
    /// for a journal file whose header cannot be read, whose place is unknown.
    pub at_end: bool,
}

impl ReplayStop {
    /// Whether stopping here loses records: anything but a torn record at the journal's end.
    #[must_use]
    pub fn loses_records(&self) -> bool {
        stop_loses_records(&self.reason, self.at_end)
    }
}

/// A record that was replayed although it left the document violating a model invariant the
/// document before it kept: the engine committed a transaction it should not have (#337), so
/// the journal is sound and nothing is lost -- the document was already in this state when the
/// session died, and refusing to reproduce it would throw away the work after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayInvariant {
    /// The segment.
    pub segment: PathBuf,
    /// The offset of the record.
    pub offset: u64,
    /// The first violation it introduced, as [`Invariant`](cutweave_model::Invariant) displays
    /// it.
    pub violation: String,
}

/// What a replay did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReplayReport {
    /// Transactions replayed.
    pub applied: usize,
    /// Copies of transactions already replayed (carried over by a rotation) that were skipped.
    pub duplicates: usize,
    /// The first record not replayed: a torn tail after a crash (expected; never an
    /// acknowledged transaction), or corruption. Everything after it is ignored. When nothing
    /// was replayed because no segment continues the saved document, a journal file whose
    /// header cannot be read, which may have (#398).
    pub stopped: Option<ReplayStop>,
    /// Transactions that were replayed although they broke a model invariant, in commit order
    /// (empty for every sound chain). Unlike [`stopped`](Self::stopped) this costs nothing:
    /// the chain before and after them is replayed in full.
    pub invalid: Vec<ReplayInvariant>,
}

impl ReplayReport {
    /// Whether records were lost: replay stopped at a record it could not read or apply, so
    /// that record and every record after it were not restored. A torn tail is not a loss
    /// (that record was never acknowledged), and neither is a record that broke a model
    /// invariant, which was restored ([`invalid`](Self::invalid), ADR-0057). A torn record that
    /// a later segment follows is not a tail: the engine wrote on after it, so it was
    /// acknowledged, and the later segments are not replayed either ([`ReplayStop::at_end`],
    /// #398). The recovery offer ([`RecoveryAvailable::records_lost`]) uses this rule, and so
    /// does the restore when it decides to keep the segment; `project.recover`'s `records_lost`
    /// is this, and `tests/engine.rs` pins that the offer and that result agree.
    #[must_use]
    pub fn records_lost(&self) -> bool {
        self.stopped.as_ref().is_some_and(ReplayStop::loses_records)
    }
}

/// Where appending continues after a replay.
#[derive(Debug)]
pub(crate) struct ResumePoint {
    /// Index into [`DirScan::segments`].
    pub segment: usize,
    /// Offset just past the last valid entry.
    pub offset: u64,
    /// Each transaction kept in that segment: committed revision and frame offset.
    pub revs: Vec<(Rev, u64)>,
}

/// The result of replaying a chain.
#[derive(Debug)]
pub(crate) struct Replayed {
    pub project: Project,
    pub rev: Rev,
    pub commits: Vec<JournaledCommit>,
    /// The checkpoints (WP-2I.03): carried over the save, then made and removed since.
    pub checkpoints: CheckpointLedger,
    pub requests: Vec<DedupRecord>,
    pub ids: Option<IdState>,
    pub seed: Option<u64>,
    pub max_tx: u64,
    pub report: ReplayReport,
    pub resume: ResumePoint,
}

/// `doc` with the `path_rel`s the session that wrote `patch` had; `None`: they are the same.
///
/// A save writes every asset's `path_rel` (its path relative to the project folder) into the
/// file ([`ProjectStore::persisted_form`](crate::project_io::ProjectStore::persisted_form)),
/// but the open document keeps its own: nothing, for a file imported in that session. A
/// transaction after the save that carries an asset (removing it, undoing its import) or its
/// `path_rel` as an old value was therefore made on a document that differs from the one on
/// disk in that field, and replay would stop at it and drop every transaction after it
/// (issue #236). `path_rel` is derived (the next save computes it again), so before such a
/// patch is applied the asset is given the value the session had: the one in the patch's
/// first old value for it. Any other difference still stops the replay.
fn with_session_path_rel(doc: &Project, patch: &Patch) -> Option<Project> {
    let mut out: Option<Project> = None;
    let mut seen: Vec<MediaId> = Vec::new();
    for op in &patch.0 {
        let (PatchOp::Remove { path, old } | PatchOp::Replace { path, old, .. }) = op else {
            continue;
        };
        let mut segments = path.segments();
        if segments.next().as_deref() != Some("media") {
            continue;
        }
        let Some(id) = segments.next().and_then(|s| s.parse::<MediaId>().ok()) else {
            continue;
        };
        let was = match (segments.next().as_deref(), segments.next()) {
            (None, _) => old.get("path_rel"),
            (Some("path_rel"), None) => Some(old),
            _ => None,
        };
        let was = match was {
            Some(Value::Null) => None,
            Some(Value::String(rel)) => Some(rel.clone()),
            _ => continue,
        };
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        let now = out.as_ref().unwrap_or(doc).media.get(&id);
        if now.is_some_and(|asset| asset.path_rel != was) {
            let doc = out.get_or_insert_with(|| doc.clone());
            if let Some(asset) = doc.media.get_mut(&id) {
                asset.path_rel = was;
            }
        }
    }
    out
}

/// Replays the chain of `scan` onto `base` (the saved document): every transaction in commit
/// order, validated (checksum and decoding happened in the scan; here: revision continuity and
/// the patch's preimages against the document), stopping at the first record that fails.
/// Without `apply`, stops before the first transaction (discarding the unsaved work). `None`
/// when no segment continues `base`.
pub(crate) fn replay(scan: &DirScan, base: &Project, apply: bool) -> Option<Replayed> {
    let replayed = replay_inner(scan, base, apply, false)?;
    if replayed.report.applied == 0 {
        return Some(replayed);
    }
    // Patches with matching preimages reproduce the committed documents exactly, so one check
    // of the end state almost always answers for the whole chain; only when something is off
    // is a second pass needed, to attribute each violation to the record that introduced it.
    //
    // Replay tolerates exactly what the commit path tolerated (#337). The commit path checks
    // a transaction's view only when it was rebased onto later commits, and an undo or a redo
    // before applying it, so a transaction that breaks an invariant on its own is committed
    // live without complaint. Replay then cannot refuse it: the document reached that state
    // before the session died, and stopping here would drop it *and every later commit* --
    // turning an engine bug into lost work. So the record is applied, reported in
    // `ReplayReport::invalid` and logged, the chain continues, and `stopped` keeps its own
    // meaning: a journal that could not be read. `journal.rs` pins both halves.
    let before = base.violations();
    if replayed
        .project
        .violations()
        .iter()
        .all(|v| before.contains(v))
    {
        Some(replayed)
    } else {
        replay_inner(scan, base, apply, true)
    }
}

// One pass over the chain with its validation steps inline; splitting it would scatter the
// resume-point bookkeeping.
#[allow(clippy::too_many_lines)]
fn replay_inner(scan: &DirScan, base: &Project, apply: bool, check_each: bool) -> Option<Replayed> {
    let start = scan.chain_start?;
    let header = scan.segments[start].header.as_ref()?;
    // The violations the document carries going into the next record, so each one is reported
    // against the record that introduced it and only once (a document already invalid when it
    // was saved stays its own business, and a later record may fix one).
    let mut seen = if check_each {
        base.violations()
    } else {
        Vec::new()
    };
    let mut out = Replayed {
        project: base.clone(),
        rev: header.base_rev,
        commits: Vec::new(),
        checkpoints: CheckpointLedger::new(),
        requests: Vec::new(),
        ids: header.ids,
        seed: header.seed,
        max_tx: 0,
        report: ReplayReport::default(),
        resume: ResumePoint {
            segment: start,
            offset: 0,
            revs: Vec::new(),
        },
    };
    'segments: for (index, segment) in scan.segments.iter().enumerate().skip(start) {
        if index != start {
            out.resume = ResumePoint {
                segment: index,
                offset: 0,
                revs: Vec::new(),
            };
        }
        let at_end = index + 1 == scan.segments.len();
        for decoded in &segment.entries {
            let stop = |reason| ReplayStop {
                segment: segment.path.clone(),
                offset: decoded.start,
                reason,
                at_end,
            };
            match &decoded.entry {
                Entry::Header(h) => {
                    // Positions at the segment's start (rotation time) cover every
                    // transaction before it, including carried ones.
                    if h.ids.is_some() {
                        out.ids = h.ids;
                    }
                }
                Entry::Carry(carry) => {
                    for r in &carry.requests {
                        out.max_tx = out.max_tx.max(r.applied.tx_id.map_or(0, TxId::get));
                    }
                    out.requests.extend(carry.requests.iter().cloned());
                    out.max_tx = out.max_tx.max(carry.tx_issued);
                    out.checkpoints.issue(carry.checkpoints_issued);
                    // The chain's first segment carries the checkpoints made before its save, as
                    // patches from the saved document; a later segment's carry repeats what
                    // replay already knows.
                    if index == start {
                        for carried in &carry.checkpoints {
                            match carried.patch.apply(base) {
                                Ok(doc) => out.checkpoints.carry(carried.info.clone(), doc),
                                Err(e) => tracing::warn!(
                                    checkpoint = %carried.info.checkpoint,
                                    error = %e,
                                    "a checkpoint carried over the save does not apply to the saved document; it is dropped"
                                ),
                            }
                        }
                    }
                }
                Entry::Checkpoint(entry) => {
                    let c = &entry.checkpoint;
                    // Its document is the replayed one at its revision (a copy of a marker
                    // replayed before changes nothing).
                    let doc = (c.rev == out.rev).then_some(&out.project);
                    if out.checkpoints.replay(c, doc) {
                        out.requests
                            .extend(c.steps.iter().map(|s| s.record.clone()));
                    }
                    // Its request id may have come from the deterministic stream. A copy (a
                    // later segment repeating it) is older than what replay has: positions
                    // only move forward.
                    if let Some(ids) = entry.ids {
                        out.ids = Some(out.ids.map_or(ids, |cur| IdState {
                            entity: cur.entity.max(ids.entity),
                            request: cur.request.max(ids.request),
                        }));
                    }
                }
                Entry::Tx(entry) => {
                    // No revision and no change: only what it remembers. A copy (a later
                    // segment repeating it) remembers the same again.
                    out.max_tx = out.max_tx.max(entry.tx.issued);
                    out.requests
                        .extend(entry.tx.steps.iter().map(|s| s.record.clone()));
                    if let Some(ids) = entry.ids {
                        out.ids = Some(out.ids.map_or(ids, |cur| IdState {
                            entity: cur.entity.max(ids.entity),
                            request: cur.request.max(ids.request),
                        }));
                    }
                }
                Entry::Unknown => {}
                Entry::Commit(entry) => {
                    let c = &entry.commit;
                    if c.rev <= out.rev {
                        out.report.duplicates += 1;
                        out.resume.revs.push((c.rev, decoded.start));
                        out.resume.offset = decoded.end;
                        continue;
                    }
                    if !apply {
                        break 'segments;
                    }
                    if c.prev_committed_rev != out.rev {
                        out.report.stopped = Some(stop(StopReason::Gap {
                            expected: out.rev,
                            found: c.prev_committed_rev,
                        }));
                        break 'segments;
                    }
                    let session = with_session_path_rel(&out.project, &c.patch);
                    let next = match c.patch.apply(session.as_ref().unwrap_or(&out.project)) {
                        Ok(doc) => doc,
                        Err(e) => {
                            out.report.stopped =
                                Some(stop(StopReason::PatchMismatch(e.to_string())));
                            break 'segments;
                        }
                    };
                    if check_each {
                        let found = next.violations();
                        if let Some(v) = found.iter().find(|v| !seen.contains(v)) {
                            tracing::warn!(
                                segment = %segment.path.display(),
                                offset = decoded.start,
                                tx = %c.tx_id,
                                violation = %v,
                                "a recovered transaction breaks a model invariant: the engine \
                                 committed it, so it is restored as it was and the rest of the \
                                 journal with it; the document needs repair, not the journal"
                            );
                            out.report.invalid.push(ReplayInvariant {
                                segment: segment.path.clone(),
                                offset: decoded.start,
                                violation: v.to_string(),
                            });
                        }
                        seen = found;
                    }
                    out.project = next;
                    out.rev = c.rev;
                    out.max_tx = out.max_tx.max(c.tx_id.get());
                    out.requests
                        .extend(c.steps.iter().map(|s| s.record.clone()));
                    if entry.ids.is_some() {
                        out.ids = entry.ids;
                    }
                    out.commits.push(c.clone());
                    out.report.applied += 1;
                    out.resume.revs.push((c.rev, decoded.start));
                }
            }
            out.resume.offset = decoded.end;
        }
        if let Some((offset, reason)) = &segment.stop {
            out.report.stopped = Some(ReplayStop {
                segment: segment.path.clone(),
                offset: *offset,
                reason: reason.clone(),
                at_end,
            });
            break;
        }
    }
    // A later save's segment whose header cannot be read follows the chain (#412): the work in
    // it is lost, unless reading already stopped at a loss of its own, which comes first.
    if !out.report.records_lost()
        && let Some(stop) = scan.newer_unreadable()
    {
        out.report.stopped = Some(stop);
    }
    // Ids are never reused, whatever was replayed: also past the transactions a discard or a
    // stop left out.
    out.max_tx = out.max_tx.max(highest_tx(scan.chain()));
    Some(out)
}

/// The highest transaction id the readable entries of `chain` name: a committed
/// transaction's, or one a marker (or a carry) said may have been handed out.
fn highest_tx(chain: &[SegmentScan]) -> u64 {
    chain
        .iter()
        .flat_map(|segment| &segment.entries)
        .map(|decoded| match &decoded.entry {
            Entry::Commit(entry) => entry.commit.tx_id.get(),
            Entry::Tx(entry) => entry.tx.issued,
            Entry::Carry(carry) => carry.tx_issued,
            Entry::Header(_) | Entry::Checkpoint(_) | Entry::Unknown => 0,
        })
        .max()
        .unwrap_or(0)
}
