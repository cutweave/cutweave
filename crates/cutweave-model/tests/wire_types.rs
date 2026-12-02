// SPDX-License-Identifier: GPL-3.0-or-later
//! Wire-contract checks for the model types: the TypeScript export (specta, arch §5.3) maps
//! flicks to `number` (never `bigint`), and the JSON Schemas match what serde accepts.

use cutweave_model::{
    Duration, EntityKind, FrameRate, GroupId, Invariant, ItemId, MediaId, Project, Rounding,
    SampleRate, SequenceId, Time, TimeInput, TrackId,
};
use specta::{Type, Types};
use specta_typescript::Typescript;

/// Every model type that crosses the wire, exported the way `cargo xtask gen` (WP-1N) will.
fn typescript() -> String {
    let mut types = Types::default();
    Time::definition(&mut types);
    Duration::definition(&mut types);
    TimeInput::definition(&mut types);
    FrameRate::definition(&mut types);
    SampleRate::definition(&mut types);
    Rounding::definition(&mut types);
    EntityKind::definition(&mut types);
    MediaId::definition(&mut types);
    SequenceId::definition(&mut types);
    TrackId::definition(&mut types);
    ItemId::definition(&mut types);
    GroupId::definition(&mut types);
    Project::definition(&mut types);
    Invariant::definition(&mut types);
    Typescript::default()
        .export(&types, specta_serde::Format)
        .unwrap_or_else(|e| panic!("model types must export to TypeScript: {e}"))
}

#[test]
fn flicks_export_as_number_never_bigint() {
    let ts = typescript();
    assert!(ts.contains("export type Time = number"), "{ts}");
    assert!(ts.contains("export type Duration = number"), "{ts}");
    assert!(
        ts.contains("export type TimeInput = number | string"),
        "{ts}"
    );
    assert!(!ts.contains("bigint"), "{ts}");
}

#[test]
fn ids_export_as_string() {
    let ts = typescript();
    for name in ["MediaId", "SequenceId", "TrackId", "ItemId", "GroupId"] {
        assert!(
            ts.contains(&format!("export type {name} = string")),
            "{name}: {ts}"
        );
    }
}

#[test]
fn rates_export_as_numbers() {
    let ts = typescript();
    assert!(ts.contains("export type SampleRate = number"), "{ts}");
    assert!(ts.contains("export type FrameRate = {"), "{ts}");
    assert!(
        !ts.contains("TimeInputWire"),
        "helper types stay internal: {ts}"
    );
    let rounding = ts
        .split("export type Rounding =")
        .nth(1)
        .unwrap_or_default();
    let rounding = rounding.split("\n\n").next().unwrap_or_default();
    assert!(
        rounding.contains("\"floor\"") && rounding.contains("\"nearest\""),
        "{ts}"
    );
}

/// The TypeScript the UI will see (WP-1N generates the real file); a change here is a wire
/// change and needs review.
#[test]
fn typescript_snapshot() {
    insta::assert_snapshot!("model_types_ts", typescript());
}

/// The JSON Schema of the project document (deserialize contract: inputs). Snapshotted in
/// canonical form: object key order would otherwise depend on whether a workspace build
/// enables `serde_json/preserve_order`.
#[test]
fn project_json_schema_snapshot() {
    let schema = serde_json::to_value(schemars::schema_for!(Project)).unwrap();
    insta::assert_snapshot!(
        "project_schema",
        cutweave_model::canonical_json_pretty(&schema)
    );
}

#[test]
fn doc_comments_carry_no_rust_doctest_lines() {
    let ts = typescript();
    assert!(!ts.contains("# Ok::<"), "{ts}");
    assert!(!ts.contains("```"), "{ts}");
}

/// A read-only project lists the invariants its document breaks in its status (ADR-0058, #391),
/// so every kind of field reads back as it was sent: ids, kinds, times, cycles and the text
/// fields that carry the document's own words.
#[test]
fn invariants_round_trip_through_their_wire_form() {
    use cutweave_model::{FolderId, MediaKind, TrackKind};
    let (s1, s2) = (SequenceId::from_u128(1), SequenceId::from_u128(2));
    let (folder, other) = (FolderId::from_u128(3), FolderId::from_u128(4));
    let samples = [
        Invariant::DuplicateFolderName {
            parent: None,
            first: folder,
            second: other,
            name: "Private Footage".into(),
        },
        Invariant::CustomNamespace {
            path: "/custom".into(),
            key: "not a namespace".into(),
        },
        Invariant::DanglingReference {
            path: "/folders/fld_x/parent".into(),
            kind: EntityKind::Folder,
            id: other.to_string(),
        },
        Invariant::IncompatibleMedia {
            item: ItemId::from_u128(5),
            track: TrackId::from_u128(6),
            track_kind: TrackKind::Audio,
            media: MediaId::from_u128(7),
            media_kind: MediaKind::Image,
        },
        Invariant::SourceOutOfBounds {
            item: ItemId::from_u128(5),
            media: MediaId::from_u128(7),
            source_end: Time::from_flicks(2 * 705_600_000).unwrap(),
            media_duration: Duration::from_flicks(705_600_000).unwrap(),
        },
        Invariant::CompoundCycle {
            cycle: vec![s1, s2, s1],
        },
        Invariant::LinkedGroupTooSmall {
            group: GroupId::from_u128(8),
            members: 1,
        },
    ];
    for invariant in samples {
        let wire = serde_json::to_value(&invariant).unwrap();
        assert!(wire["invariant"].is_string(), "{wire}");
        let back: Invariant = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(back, invariant, "{wire}");
    }
}
