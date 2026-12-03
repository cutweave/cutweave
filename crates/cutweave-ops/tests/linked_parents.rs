// SPDX-License-Identifier: GPL-3.0-or-later
//! #374: linked partners share a parent (INV-9, `Project::validate`) at every place that gives
//! items a linked group of their own, for an attached linked pair: `timeline.paste` (the copies'
//! group), a split or a range cut (the right parts' group) and `item.unlink` (a group left with
//! one member dissolves). `H::run` validates the document after every command; each test also
//! checks the rule by name. `audio.extract` (it attaches the sound itself) and `item.link` (it
//! refuses) have their own tests in `audio_extract.rs` and `link.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeMap;

use common::{H, P, assert_invalid, clip_of, id, item_id, secs, track_of};
use cutweave_model::{GroupId, ItemId, MediaId, TrackId};
use serde_json::{Value, json};

fn add_track(h: &mut H, p: P, kind: &str) -> TrackId {
    id(&h.ok("track.add", json!({"sequence": p.sequence, "kind": kind}))["track"])
}

/// A `len` s clip of `media` without its sound at `at` s on `track`.
fn picture_at(h: &mut H, p: P, media: MediaId, track: TrackId, at: i64, len: i64) -> ItemId {
    item_id(
        &h.ok(
            "timeline.insert",
            json!({"sequence": p.sequence, "track": track, "media": media,
                   "at": format!("{at}s"), "duration": format!("{len}s"), "link": false}),
        )["clips"][0],
    )
}

/// A 10 s parent from 0 s on a second video track, and a 4 s linked picture (V1) and sound (A1)
/// at 2 s attached to it: `(h, p, media, parent, picture, sound)`.
fn attached_pair() -> (H, P, MediaId, ItemId, ItemId, ItemId) {
    let (mut h, p) = H::project();
    let media = h.add_video("/m/v.mp4", 60, true);
    let v2 = add_track(&mut h, p, "video");
    let parent = picture_at(&mut h, p, media, v2, 0, 10);
    let out = h.ok(
        "timeline.insert",
        json!({"sequence": p.sequence, "track": p.video, "media": media, "at": "2s",
               "duration": "4s"}),
    );
    let (picture, sound) = (item_id(&out["clips"][0]), item_id(&out["clips"][1]));
    // Attaching one attaches its partners (INV-271).
    h.ok("item.attach", json!({"items": [picture], "parent": parent}));
    assert_eq!(clip_of(&h, sound).attached_to, Some(parent));
    (h, p, media, parent, picture, sound)
}

/// INV-9 by name: every linked group's members are attached to one parent (or none), and no
/// member is attached to an item of its own group. Returns the groups.
fn assert_partners_share_a_parent(h: &H) -> BTreeMap<GroupId, Vec<ItemId>> {
    let doc = h.doc();
    let mut groups: BTreeMap<GroupId, Vec<(ItemId, Option<ItemId>)>> = BTreeMap::new();
    for seq in doc.sequences.values() {
        for track in seq.tracks.values() {
            for item in track.items.iter() {
                if let Some(g) = item.linked_group() {
                    groups
                        .entry(g)
                        .or_default()
                        .push((item.id(), item.attached_to()));
                }
            }
        }
    }
    for (g, members) in &groups {
        let parent = members[0].1;
        assert!(
            members.iter().all(|(_, p)| *p == parent),
            "group {g}: partners attached to different parents: {members:?}"
        );
        assert!(
            parent.is_none_or(|p| members.iter().all(|(m, _)| *m != p)),
            "group {g}: a member is its partners' parent: {members:?}"
        );
    }
    doc.validate().expect("a valid document");
    groups
        .into_iter()
        .map(|(g, m)| (g, m.into_iter().map(|(i, _)| i).collect()))
        .collect()
}

fn copies(out: &Value) -> Vec<ItemId> {
    out["copies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| item_id(&c["copy"]))
        .collect()
}

/// `timeline.paste` (`clipboard.rs`, the copies' new group). The copies of an attached linked
/// pair share one parent wherever they land: the original parent inside its range, none
/// outside it, the copy of the parent when it came along.
#[test]
fn pasted_partners_share_a_parent() {
    let (mut h, _, _, parent, picture, sound) = attached_pair();
    let pair = h
        .query("timeline.copy", json!({"items": [picture]}))
        .unwrap()["clipboard"]
        .clone();
    for (at, expected) in [("6s", Some(parent)), ("40s", None)] {
        let made = copies(&h.ok("timeline.paste", json!({"payload": pair, "at": at})));
        let (a, b) = (clip_of(&h, made[0]), clip_of(&h, made[1]));
        assert!(a.linked_group.is_some(), "{at}");
        assert_eq!(a.linked_group, b.linked_group, "{at}");
        assert_eq!(a.attached_to, expected, "{at}");
        assert_eq!(b.attached_to, expected, "{at}");
        assert_partners_share_a_parent(&h);
    }
    let all = h
        .query("timeline.copy", json!({"items": [parent, picture]}))
        .unwrap()["clipboard"]
        .clone();
    let out = h.ok("timeline.paste", json!({"payload": all, "at": "60s"}));
    let map: BTreeMap<ItemId, ItemId> = out["copies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (item_id(&c["source"]), item_id(&c["copy"])))
        .collect();
    for child in [picture, sound] {
        assert_eq!(clip_of(&h, map[&child]).attached_to, Some(map[&parent]));
    }
    assert_partners_share_a_parent(&h);
}

/// The paste site with a payload written by hand: its linked items name different parents, or
/// one names a member of its own group. Pasting it as it is would leave a group whose partners
/// do not share a parent, and paste cannot choose one for them (as `item.link` cannot), so it
/// is refused and nothing changes.
#[test]
fn a_pasted_group_naming_different_parents_is_refused() {
    let (mut h, p, media, parent, picture, sound) = attached_pair();
    let v3 = add_track(&mut h, p, "video");
    let other = picture_at(&mut h, p, media, v3, 0, 30);
    let pair = h
        .query("timeline.copy", json!({"items": [picture]}))
        .unwrap()["clipboard"]
        .clone();
    let with = |of: ItemId, parent: Value| {
        let mut forged = pair.clone();
        for c in forged["items"].as_array_mut().unwrap() {
            if item_id(&c["item"]["id"]) == of {
                c["item"]["attached_to"] = parent.clone();
            }
        }
        forged
    };
    let before = h.doc();
    for forged in [
        with(sound, json!(other)),
        with(sound, Value::Null),
        with(sound, json!(picture)),
    ] {
        assert_invalid(
            h.run("timeline.paste", json!({"payload": forged, "at": "6s"})),
            "/payload/items",
        );
    }
    assert_eq!(h.doc(), before);
    // The payload as copied pastes.
    h.ok("timeline.paste", json!({"payload": pair, "at": "6s"}));
    assert_eq!(clip_of(&h, sound).attached_to, Some(parent));
    assert_partners_share_a_parent(&h);
}

/// A split (`placement.rs`, `carve`: the right parts' new group). The right parts of an attached
/// linked pair share the left parts' parent; splitting the parent before the pair moves both
/// partners to its right part.
#[test]
fn split_partners_share_a_parent() {
    let (mut h, _, _, parent, picture, sound) = attached_pair();
    let out = h.ok("clip.split", json!({"item": picture, "at": "4s"}));
    let right = item_id(&out["right"]);
    let right_sound = item_id(&out["linked"][0]["right"]);
    assert_eq!(item_id(&out["linked"][0]["left"]), sound);
    for part in [right, right_sound] {
        assert_eq!(clip_of(&h, part).attached_to, Some(parent));
    }
    assert_eq!(
        clip_of(&h, right).linked_group,
        clip_of(&h, right_sound).linked_group
    );
    assert_partners_share_a_parent(&h);

    let out = h.ok("clip.split", json!({"item": parent, "at": "1s"}));
    let parent_right = item_id(&out["right"]);
    for child in [picture, sound, right, right_sound] {
        assert_eq!(clip_of(&h, child).attached_to, Some(parent_right));
    }
    assert_partners_share_a_parent(&h);
}

/// A range cut across every track (`placement.rs`, `carve` again, one track at a time): the
/// parent and the pair are each cut around the range. Whichever track is cut first, the right
/// parts of the pair end up with one parent.
#[test]
fn a_range_cut_through_parent_and_partners_leaves_them_one_parent() {
    let (mut h, p, _, _, picture, sound) = attached_pair();
    h.ok(
        "timeline.lift",
        json!({"sequence": p.sequence, "ranges": [{"start": "3s", "end": "4s"}]}),
    );
    let groups = assert_partners_share_a_parent(&h);
    let right_parts: Vec<&Vec<ItemId>> = groups
        .values()
        .filter(|m| !m.contains(&picture) && !m.contains(&sound))
        .collect();
    assert_eq!(right_parts.len(), 1, "{groups:?}");
    let parents: Vec<Option<ItemId>> = right_parts[0]
        .iter()
        .map(|m| clip_of(&h, *m).attached_to)
        .collect();
    assert_eq!(parents[0], parents[1]);
}

/// `item.move` of the parent onto one partner's track (`placement.rs`, `follow` and
/// `settle_children`). That partner is detached and stays (INV-38); its group gets the same edit
/// (INV-35), so the other partner is detached and stays too, and the pair stays aligned.
#[test]
fn a_parent_moved_onto_a_partners_track_leaves_both_partners_where_they_are() {
    let (mut h, p, _, parent, picture, sound) = attached_pair();
    let group = clip_of(&h, picture).linked_group;
    let out = h.ok(
        "item.move",
        json!({"item": parent, "to_track": p.video, "start": "20s"}),
    );
    for partner in [picture, sound] {
        let clip = clip_of(&h, partner);
        assert_eq!(clip.attached_to, None);
        assert_eq!(clip.start, secs(2));
        assert_eq!(clip.linked_group, group);
    }
    assert_eq!(clip_of(&h, parent).start, secs(20));
    let relinked: Vec<ItemId> = out["report"]["relinked"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| item_id(&r["item"]))
        .collect();
    assert!(
        relinked.contains(&picture) && relinked.contains(&sound),
        "{out}"
    );
    assert_partners_share_a_parent(&h);
}

/// The other ways a parent reaches a partner's track, or a partner the parent's: each placement
/// mode at several times, with another item along, a duplicate of the parent or of the pair, and
/// a paste of the pair with its rows starting on the parent's track. Whatever each does (or
/// refuses), the document stays valid and partners share a parent.
#[test]
fn no_way_onto_a_partners_track_splits_partners() {
    let modes = [None, Some("insert"), Some("overwrite"), Some("new_track")];
    let mut applied = 0;
    for mode in modes {
        for start in ["0s", "1s", "2s", "3s", "5s", "6s", "8s", "20s"] {
            // The parent alone, onto the picture's track.
            let (mut h, p, _, parent, picture, _) = attached_pair();
            let mut params = json!({"item": parent, "to_track": p.video, "start": start});
            if let Some(m) = mode {
                params["mode"] = json!(m);
            }
            eprintln!("case: parent moved, mode {mode:?}, start {start}");
            applied += u32::from(h.run("item.move", params).is_ok());
            assert_partners_share_a_parent(&h);

            // The parent with another item of its track.
            let (mut h2, p2, media2, parent2, _, _) = attached_pair();
            let v2 = track_of(&h2, parent2);
            let other = picture_at(&mut h2, p2, media2, v2, 30, 2);
            let mut params =
                json!({"items": [parent2, other], "to_track": p2.video, "start": start});
            if let Some(m) = mode {
                params["mode"] = json!(m);
            }
            eprintln!("case: two items moved, mode {mode:?}, start {start}");
            applied += u32::from(h2.run("item.move", params).is_ok());
            assert_partners_share_a_parent(&h2);

            // A copy of the pair pasted with its rows starting on the parent's track.
            let (mut h3, _, _, parent3, picture3, _) = attached_pair();
            let v2 = track_of(&h3, parent3);
            let pair = h3
                .query("timeline.copy", json!({"items": [picture3]}))
                .unwrap()["clipboard"]
                .clone();
            let mut params = json!({"payload": pair, "at": start, "track": v2});
            if let Some(m) = mode {
                params["mode"] = json!(m);
            }
            applied += u32::from(h3.run("timeline.paste", params).is_ok());
            assert_partners_share_a_parent(&h3);

            // Duplicates of the parent and of the pair.
            for item in [parent, picture] {
                let mut params = json!({"items": [item], "offset": start});
                if let Some(m) = mode {
                    params["mode"] = json!(m);
                }
                let (mut d, ..) = attached_pair();
                applied += u32::from(d.run("item.duplicate", params).is_ok());
                assert_partners_share_a_parent(&d);
            }
        }
    }
    assert!(
        applied > 60,
        "only {applied} edits ran: the table proves little"
    );
}

/// `item.unlink` (`placement.rs`, `dissolve_orphans`: a group left with one member dissolves).
/// The member left alone loses its group and keeps its parent, and so does the one unlinked.
#[test]
fn unlinking_one_partner_leaves_both_with_their_parent() {
    let (mut h, _, _, parent, picture, sound) = attached_pair();
    h.ok("item.unlink", json!({"items": [picture]}));
    for item in [picture, sound] {
        let clip = clip_of(&h, item);
        assert_eq!(clip.linked_group, None);
        assert_eq!(clip.attached_to, Some(parent));
    }
    assert!(assert_partners_share_a_parent(&h).is_empty());
}
