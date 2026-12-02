// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline media and exports (WP-2F.03c): an export whose clips play media that is not on this
//! computer is **refused** before anything is queued, unless the caller passes
//! `allow_offline: true`; such clips then render as the "media offline" slate
//! (`cutweave_render::slate`) with silent audio.
//!
//! **What counts.** The enabled clips of the exported sequence that overlap the exported range
//! (any of a marker set's regions), on a video track that is not hidden or an audio track that
//! is not muted, whose asset has a file that [`ExportStarter::media_offline`] says is gone. Media
//! in the bin that the range does not play never refuses an export. An image sequence counts
//! when its first picture is gone (`media.find_missing`'s `missing`); an `incomplete` one does
//! not.
//!
//! **The refusal** is `Invalid` at `/media/<id>` (the first offline asset in id order; the id is
//! the asset's key in the project's `media` map, not a param) with a message that says how many
//! files are missing, names them and names both ways out.

use std::collections::BTreeMap;

use cutweave_commands::{CmdError, QuotedText};
use cutweave_model::{MediaAsset, MediaId, MediaKind, Project, Sequence, Time, TrackKind};

use super::{ExportStarter, Region};
use crate::media::asset_name;

/// Most names the refusal lists; the rest are counted.
pub const MAX_LISTED_NAMES: usize = 8;

/// An asset an export would play that is not on this computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfflineMedia {
    /// The asset.
    pub id: MediaId,
    /// The name the bin shows.
    pub name: String,
}

/// The offline assets the export of `[start, end)` ranges of `seq` would play (see the module
/// docs), by id. `offline` answers for one asset (asked once per asset).
#[must_use]
pub fn offline_media(
    doc: &Project,
    seq: &Sequence,
    ranges: &[(Time, Time)],
    offline: &dyn Fn(&MediaAsset) -> bool,
) -> Vec<OfflineMedia> {
    let mut seen: BTreeMap<MediaId, Option<String>> = BTreeMap::new();
    for track in seq.tracks.values() {
        let plays = match track.kind {
            TrackKind::Video => !track.hidden,
            TrackKind::Audio => !track.muted,
            _ => true,
        };
        if !plays {
            continue;
        }
        for &(start, end) in ranges {
            for item in track.items.overlapping(start, end) {
                let Some(clip) = item.as_clip().filter(|c| c.enabled) else {
                    continue;
                };
                if seen.contains_key(&clip.media) {
                    continue;
                }
                let gone = doc
                    .media
                    .get(&clip.media)
                    .filter(|a| a.kind != MediaKind::SequenceRef && a.path_abs.is_some())
                    .filter(|a| offline(a))
                    .map(|a| asset_name(a).into_owned());
                seen.insert(clip.media, gone);
            }
        }
    }
    seen.into_iter()
        .filter_map(|(id, name)| Some(OfflineMedia { id, name: name? }))
        .collect()
}

/// The human sentence about `missing` (not empty): how many files. Their names are text from
/// outside the engine, so they are not in the sentence: [`refusal`] carries them as `quoted`
/// text, which MCP labels `untrusted` (#347).
#[must_use]
pub fn describe(missing: &[OfflineMedia]) -> String {
    match missing.len() {
        1 => "1 media file is missing".to_owned(),
        n => format!("{n} media files are missing"),
    }
}

/// The refusal of an export that would play `missing` (not empty): see the module docs.
#[must_use]
pub fn refusal(missing: &[OfflineMedia]) -> CmdError {
    let pointer = missing
        .first()
        .map_or_else(|| "/media".to_owned(), |m| format!("/media/{}", m.id));
    let mut error = CmdError::invalid(
        pointer,
        format!(
            "{}; relink them (media.relink_folder, media.relink) or pass `allow_offline: true` \
             to export a \"media offline\" slate in their place",
            describe(missing)
        ),
    );
    for media in missing.iter().take(MAX_LISTED_NAMES) {
        error = error.quoting(QuotedText::name(&media.name));
    }
    error
}

/// `Err` with the [`refusal`] when the export of `regions` of `seq` would play offline media, as
/// `starter` sees the disk, unless the request allows it (`allow_offline`). The planner calls it
/// after the params were checked: a missing file is the project's state, not a typo.
pub fn check(
    doc: &Project,
    seq: &Sequence,
    regions: &[Region],
    allow_offline: bool,
    starter: &dyn ExportStarter,
) -> Result<(), CmdError> {
    if allow_offline {
        return Ok(());
    }
    let ranges: Vec<(Time, Time)> = regions.iter().map(|r| (r.start, r.end)).collect();
    let missing = offline_media(doc, seq, &ranges, &|asset| starter.media_offline(asset));
    if missing.is_empty() {
        Ok(())
    } else {
        Err(refusal(&missing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn media(n: u128, name: &str) -> OfflineMedia {
        OfflineMedia {
            id: MediaId::from_u128(n),
            name: name.to_owned(),
        }
    }

    /// #347: the names are `quoted` text, never in the message, which counts the files.
    #[test]
    fn the_refusal_points_at_the_first_asset_and_quotes_their_names() {
        let one = refusal(&[media(7, "a.mp4")]);
        let CmdError::Invalid {
            path, msg, quoted, ..
        } = &one
        else {
            panic!("{one:?}")
        };
        assert_eq!(path, &format!("/media/{}", MediaId::from_u128(7)));
        assert!(msg.starts_with("1 media file is missing; "), "{msg}");
        assert!(msg.contains("allow_offline: true"), "{msg}");
        assert!(!msg.contains("a.mp4"), "{msg}");
        assert_eq!(quoted, &[QuotedText::name("a.mp4")]);

        let two = refusal(&[media(7, "a.mp4"), media(9, "b.wav")]);
        let CmdError::Invalid {
            path, msg, quoted, ..
        } = &two
        else {
            panic!("{two:?}")
        };
        assert_eq!(path, &format!("/media/{}", MediaId::from_u128(7)));
        assert!(msg.starts_with("2 media files are missing; "), "{msg}");
        assert_eq!(
            quoted,
            &[QuotedText::name("a.mp4"), QuotedText::name("b.wav")]
        );
    }

    #[test]
    fn long_lists_are_counted_and_at_most_eight_names_are_quoted() {
        let many: Vec<OfflineMedia> = (0..11).map(|n| media(n, &format!("{n}.mp4"))).collect();
        assert_eq!(describe(&many), "11 media files are missing");
        let CmdError::Invalid { quoted, .. } = refusal(&many) else {
            panic!("invalid")
        };
        assert_eq!(quoted.len(), MAX_LISTED_NAMES);
        assert_eq!(quoted[0], QuotedText::name("0.mp4"));
    }
}
