// SPDX-License-Identifier: GPL-3.0-or-later
//! Voiceover takes a crash left behind (issue #380, ADR-0060).
//!
//! A take is written to `<project>/generated/recordings/<media id>.wav` while it records, and
//! only `audio.record_stop` registers it ([`crate::record`], WP-2E.04). An engine killed in
//! between leaves the file and no asset: a WAV whose header is as fresh as its last 5 s
//! checkpoint, which the project never mentions. So opening a project looks for such takes, and
//! the project status lists them (`ProjectStatus::orphaned_takes`) for the editor's notice and
//! for agents, who take one in with `media.import` and its `path`.
//!
//! ```text
//!  open, editable ──▶ scan: each <media id>.wav ──▶ an asset refers to it? ── yes ──▶ left alone
//!  (lock held)                                              │ no
//!                                                           ▼
//!                                  wav::repair ──▶ found (with how long it is), or found as it
//!                                                  was when it cannot be read
//!  status() ──▶ the found takes the live document still does not refer to (OrphanedTake)
//! ```
//!
//! - **A take** is a regular file directly in the folder named `<media id>.wav`, the way the
//!   recorder names them. Anything else there is not offered, and its name never reaches the
//!   wire. A link is not followed.
//! - **Orphaned** means no media asset of the document refers to it: none has its id, and none
//!   names a file of its name (by `path_abs` or `path_rel`). The name is an id nothing else
//!   has, so a match by name is the same take wherever the project or an import put it since.
//! - **Repair:** [`wav::repair`] makes the header describe the audio that is there, from the
//!   file's own length. A file it cannot read is left exactly as it was and still offered,
//!   without a duration. Nothing here deletes, renames or moves a take, and a take an asset
//!   refers to is never opened for writing.
//! - **Not offered:** a take with no audio in it (its header alone, or less): there is nothing
//!   to lose.
//! - **When:** at open, only for a project this engine holds the lock of and may write: at once
//!   when no unsaved work awaits a decision, else after `project.recover` or
//!   `project.discard_recovery`, because the journal may hold the take's registration. Never
//!   for a read-only project, and never on the audio thread. What was found stays with the
//!   session; the status filters it against the live document each time it is asked, so an
//!   import, or its undo, shows at once.
//! - **Bounded:** one open offers at most [`MAX_TAKES`] takes, in file-name order; the others
//!   are left for a later open.

use std::path::{Path, PathBuf};

use cutweave_audio::input::wav;
use cutweave_commands::wire;
use cutweave_model::{Duration, MediaId, Project};

use crate::record::{RECORDINGS_DIR, duration_of_frames};

/// The most takes one open offers.
pub const MAX_TAKES: usize = 100;

/// A voiceover take a crash left in the project's `generated/recordings/` folder, which no media
/// asset refers to (ADR-0060). `media.import` with its `path` puts it in the project, like any
/// import; until then it is offered every time the project opens.
#[wire]
pub struct OrphanedTake {
    /// Absolute path of the file: what `media.import` takes.
    pub path: String,
    /// The same file relative to the project folder, with `/` between the parts.
    pub path_rel: String,
    /// How long the take is. Absent when the file cannot be read as a recording; it is then
    /// left as it was, and an import may refuse it.
    pub duration: Option<Duration>,
    /// The size of the file in bytes.
    #[specta(type = specta_typescript::Number)]
    pub size: u64,
}

/// A take an open found. It is kept by file name, not by path, so it stays right when
/// `project.save_as` moves the project and its `generated/` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoundTake {
    /// The id its file is named after.
    id: MediaId,
    /// Its file name, `<media id>.wav`.
    file: String,
    /// How long it is; `None` when it could not be read.
    duration: Option<Duration>,
    /// The file's size in bytes, after the repair.
    size: u64,
}

/// The recordings folder of the project in `root`.
fn folder(root: &Path) -> PathBuf {
    RECORDINGS_DIR
        .iter()
        .fold(root.to_path_buf(), |dir, part| dir.join(part))
}

/// The media id a take's file name carries: `<media id>.wav` exactly, nothing else.
fn take_id(name: &str) -> Option<MediaId> {
    name.strip_suffix(".wav")?.parse().ok()
}

/// The last part of a path as a document stores it, whichever separator it was written with.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// Whether an asset of `doc` refers to take `id`, whose file is named `file`.
fn referenced(doc: &Project, id: MediaId, file: &str) -> bool {
    doc.media.contains_key(&id)
        || doc.media.values().any(|asset| {
            [asset.path_abs.as_deref(), asset.path_rel.as_deref()]
                .into_iter()
                .flatten()
                .any(|path| file_name(path).eq_ignore_ascii_case(file))
        })
}

/// Looks for the takes of the project in `root` that `doc` does not refer to, and repairs their
/// headers (see the module docs). Only for a project whose lock this engine holds and which it
/// may write: nothing else may be recording into the folder then.
pub(crate) fn scan(root: &Path, doc: &Project) -> Vec<FoundTake> {
    let dir = folder(root);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            tracing::warn!(
                error = %e,
                "cannot read the recordings folder of the project: takes a crash left there are \
                 not offered"
            );
            return Vec::new();
        }
    };
    let mut candidates: Vec<(String, MediaId)> = entries
        .filter_map(Result::ok)
        // `file_type` does not follow a link: a link is not a take, and nothing is written
        // through one.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = take_id(&name)?;
            Some((name, id))
        })
        .filter(|(name, id)| !referenced(doc, *id, name))
        .collect();
    candidates.sort();
    let mut found = Vec::new();
    for (file, id) in candidates {
        if found.len() == MAX_TAKES {
            tracing::warn!(
                offered = MAX_TAKES,
                "more takes a crash left behind than one open offers; the others wait for a \
                 later open"
            );
            break;
        }
        if let Some(take) = examine(&dir.join(&file), id, file) {
            found.push(take);
        }
    }
    if !found.is_empty() {
        tracing::info!(
            takes = found.len(),
            "found voiceover takes a crash left behind; they are offered for import"
        );
    }
    found
}

/// What take `file` (at `path`) holds, after repairing its header; `None` when it holds no
/// audio.
fn examine(path: &Path, id: MediaId, file: String) -> Option<FoundTake> {
    let size = std::fs::symlink_metadata(path).ok()?.len();
    if size <= wav::HEADER_BYTES {
        // The header alone, or less: there is no audio to lose.
        return None;
    }
    match wav::repair(path) {
        Ok(read) if read.frames == 0 => None,
        Ok(read) => {
            if read.repaired {
                tracing::info!(
                    take = %file,
                    frames = read.frames,
                    "repaired the header of a take a crash left behind"
                );
            }
            Some(FoundTake {
                id,
                duration: Some(duration_of_frames(read.frames, read.rate)),
                // A repair cuts a partial frame off the end.
                size: std::fs::metadata(path).map_or(size, |m| m.len()),
                file,
            })
        }
        Err(e) => {
            tracing::warn!(
                take = %file,
                error = %e,
                "a take a crash left behind cannot be read as a recording; it is offered as it is"
            );
            Some(FoundTake {
                id,
                file,
                duration: None,
                size,
            })
        }
    }
}

/// The takes of `found` that `doc` still does not refer to, as the project status lists them,
/// with `root` the project folder now.
pub(crate) fn offered(found: &[FoundTake], root: &Path, doc: &Project) -> Vec<OrphanedTake> {
    if found.is_empty() {
        return Vec::new();
    }
    let dir = folder(root);
    found
        .iter()
        .filter(|take| !referenced(doc, take.id, &take.file))
        .map(|take| OrphanedTake {
            path: dir.join(&take.file).to_string_lossy().into_owned(),
            path_rel: format!("{}/{}", RECORDINGS_DIR.join("/"), take.file),
            duration: take.duration,
            size: take.size,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use cutweave_audio::input::wav::{HEADER_BYTES, WavWriter};
    use cutweave_model::{FLICKS_PER_SECOND, MediaAsset, MediaKind, ProbeInfo};

    use super::*;

    /// A folder of this test's own, removed at the end.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!(
                "cutweave-engine-takes-{}-{name}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(folder(&dir)).unwrap();
            Temp(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn id(n: u128) -> MediaId {
        MediaId::from_u128(n)
    }

    /// Take `n` of the project in `root`, finished with `frames` mono frames at 48 kHz.
    fn take(root: &Path, n: u128, frames: usize) -> PathBuf {
        let path = folder(root).join(format!("{}.wav", id(n)));
        let mut wav = WavWriter::create(&path, 48_000, 1).unwrap();
        wav.write(&vec![0.5; frames]).unwrap();
        wav.finish().unwrap();
        path
    }

    fn asset(n: u128, path_abs: &str, path_rel: Option<&str>) -> MediaAsset {
        let mut asset = MediaAsset::file(id(n), MediaKind::Audio, path_abs, ProbeInfo::default());
        asset.path_rel = path_rel.map(str::to_owned);
        asset
    }

    fn doc_with(assets: Vec<MediaAsset>) -> Project {
        let mut doc = Project::new("Takes");
        for asset in assets {
            doc.media.insert(asset.id, asset);
        }
        doc
    }

    #[test]
    fn only_the_recorders_own_names_are_takes() {
        let n = id(0x380);
        assert_eq!(take_id(&format!("{n}.wav")), Some(n));
        for name in [
            "take.wav".to_owned(),
            format!("{n}.WAV"),
            format!("{n}.wav.part"),
            format!("{n}"),
            format!("x{n}.wav"),
        ] {
            assert_eq!(take_id(&name), None, "{name}");
        }
    }

    #[test]
    fn an_asset_refers_to_a_take_by_its_id_or_its_file_name() {
        let file = format!("{}.wav", id(0x380));
        let none = doc_with(vec![asset(1, "/media/other.wav", Some("media/other.wav"))]);
        assert!(!referenced(&none, id(0x380), &file));
        // Registered by `audio.record_stop`: the take's id, wherever its path points now.
        let registered = doc_with(vec![asset(0x380, "/old/place/x.wav", None)]);
        assert!(referenced(&registered, id(0x380), &file));
        // Imported under another id: its absolute path, in either separator and any case.
        let imported = doc_with(vec![asset(
            2,
            &format!("C:\\Proj\\generated\\recordings\\{}", file.to_uppercase()),
            None,
        )]);
        assert!(referenced(&imported, id(0x380), &file));
        // A moved project whose absolute path is stale: its relative path still names it.
        let moved = doc_with(vec![asset(
            3,
            "/gone/away.wav",
            Some(&format!("generated/recordings/{file}")),
        )]);
        assert!(referenced(&moved, id(0x380), &file));
        // Copied into `media/` on import: still the same take.
        let copied = doc_with(vec![asset(4, &format!("/p/media/recordings/{file}"), None)]);
        assert!(referenced(&copied, id(0x380), &file));
        assert_eq!(file_name("a/b\\c.wav"), "c.wav");
        assert_eq!(file_name("c.wav"), "c.wav");
    }

    #[test]
    fn the_status_follows_the_live_document_and_the_project_folder() {
        let dir = Temp::new("offered");
        let path = take(&dir.0, 0x380, 4_800);
        let found = scan(&dir.0, &Project::new("Takes"));
        assert_eq!(found.len(), 1);
        let listed = offered(&found, &dir.0, &Project::new("Takes"));
        assert_eq!(
            listed,
            vec![OrphanedTake {
                path: path.to_string_lossy().into_owned(),
                path_rel: format!("generated/recordings/{}.wav", id(0x380)),
                duration: Some(Duration::from_flicks(FLICKS_PER_SECOND / 10).unwrap()),
                size: HEADER_BYTES + 4_800 * 4,
            }]
        );
        // Imported since: no longer offered. Saved elsewhere: the path follows the folder.
        let imported = doc_with(vec![asset(9, &path.to_string_lossy(), None)]);
        assert!(
            offered(&found, &dir.0, &imported).is_empty(),
            "an imported take is not offered"
        );
        let moved = offered(&found, Path::new("/elsewhere"), &Project::new("Takes"));
        assert_eq!(
            PathBuf::from(&moved[0].path),
            Path::new("/elsewhere")
                .join("generated")
                .join("recordings")
                .join(format!("{}.wav", id(0x380)))
        );
        assert!(
            offered(&[], &dir.0, &Project::new("Takes")).is_empty(),
            "nothing found, nothing offered"
        );
    }

    #[test]
    fn a_take_that_is_in_use_is_not_opened() {
        let dir = Temp::new("in-use");
        let path = take(&dir.0, 0x380, 4_800);
        // Made unreadable as a recording: a repair would refuse it, and so prove it ran.
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[12..16].copy_from_slice(b"junk");
        std::fs::write(&path, &bytes).unwrap();
        let used = doc_with(vec![asset(0x380, &path.to_string_lossy(), None)]);
        assert!(
            scan(&dir.0, &used).is_empty(),
            "a take in use is not offered"
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // Not in use: offered as it is, without a duration.
        let found = scan(&dir.0, &Project::new("Takes"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].duration, None);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn a_stale_take_is_repaired_to_whole_frames_and_an_empty_one_is_not_offered() {
        let dir = Temp::new("partial");
        // Stereo: 50 frames up to the last checkpoint, then one more and half of the next before
        // the engine died. The header knows the 50 only.
        let path = folder(&dir.0).join(format!("{}.wav", id(0x380)));
        let mut wav = WavWriter::create(&path, 48_000, 2).unwrap();
        wav.write(&[0.5; 100]).unwrap();
        wav.checkpoint().unwrap();
        wav.write(&[0.5; 3]).unwrap();
        drop(wav);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), HEADER_BYTES + 412);
        // Three bytes past the header: not one whole frame, so no audio.
        let short = folder(&dir.0).join(format!("{}.wav", id(0x381)));
        drop(WavWriter::create(&short, 48_000, 1).unwrap());
        let mut short_bytes = std::fs::read(&short).unwrap();
        short_bytes.extend_from_slice(&[1, 2, 3]);
        std::fs::write(&short, &short_bytes).unwrap();

        let found = scan(&dir.0, &Project::new("Takes"));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].file, format!("{}.wav", id(0x380)));
        // 51 whole frames: the half frame is cut off, every whole one kept.
        assert_eq!(found[0].size, HEADER_BYTES + 408);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), HEADER_BYTES + 408);
        assert_eq!(found[0].duration, Some(duration_of_frames(51, 48_000)));
        let read = wav::repair(&path).unwrap();
        assert_eq!((read.frames, read.repaired), (51, false));
    }

    #[test]
    fn one_open_offers_at_most_max_takes_in_name_order() {
        let dir = Temp::new("many");
        for n in 0..=u128::try_from(MAX_TAKES).unwrap() {
            take(&dir.0, 0x1000 + n, 1);
        }
        let found = scan(&dir.0, &Project::new("Takes"));
        assert_eq!(found.len(), MAX_TAKES);
        assert_eq!(found[0].file, format!("{}.wav", id(0x1000)));
        let last = 0x1000 + u128::try_from(MAX_TAKES).unwrap() - 1;
        assert_eq!(found[MAX_TAKES - 1].file, format!("{}.wav", id(last)));
    }

    #[test]
    fn a_project_without_recordings_has_no_takes() {
        let dir = Temp::new("none");
        std::fs::remove_dir_all(folder(&dir.0)).unwrap();
        assert!(
            scan(&dir.0, &Project::new("Takes")).is_empty(),
            "no folder, no takes"
        );
    }
}
