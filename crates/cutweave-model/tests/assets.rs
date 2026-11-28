// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-3A.02 (R37): project font assets, `assets.fonts`.
//!
//! The object is optional and left out of the file while empty, so a v3 document written before
//! it reads and saves the same (no schema bump, no fixture changes); a document with fonts
//! round-trips; every rule is an invariant of `Project::validate`.

#![allow(clippy::unwrap_used)]

use cutweave_model::{
    CURRENT_SCHEMA_VERSION, FontAsset, FontEmbedding, FontStyleKind, Invariant, MAX_FONT_ASSETS,
    OpenOutcome, Project, open_str, to_document_string,
};
use serde_json::Value;

type Edit = Box<dyn Fn(&mut FontAsset)>;

fn hash(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

fn font(n: u8) -> FontAsset {
    FontAsset {
        hash: hash(n),
        family: "Bebas Neue".into(),
        style: FontStyleKind::Normal,
        weight: 400,
        weight_min: 400,
        weight_max: 400,
        variable: false,
        file_name: "BebasNeue-Regular.ttf".into(),
        size: 61_400,
        path_abs: Some("/p/fonts/x.ttf".into()),
        path_rel: Some("fonts/x.ttf".into()),
        license: Some("OFL-1.1".into()),
        embedding: FontEmbedding::Installable,
    }
}

fn with_fonts(fonts: &[FontAsset]) -> Project {
    let mut doc = Project::new("fonts");
    for f in fonts {
        doc.assets.fonts.insert(f.hash.clone(), f.clone());
    }
    doc
}

#[test]
fn a_project_without_fonts_has_no_assets_key_and_stays_at_the_current_version() {
    let doc = Project::new("plain");
    let json: Value = serde_json::from_str(&to_document_string(&doc).unwrap()).unwrap();
    assert!(json.get("assets").is_none(), "{json}");
    assert_eq!(doc.meta.schema_version, CURRENT_SCHEMA_VERSION);
    assert!(doc.validate().is_ok());
}

#[test]
fn fonts_round_trip_through_the_document() {
    let doc = with_fonts(&[font(0xab), font(0x01)]);
    let text = to_document_string(&doc).unwrap();
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["assets"]["fonts"].as_object().unwrap().len(), 2);
    let OpenOutcome::Editable { project, report } = open_str(&text).unwrap() else {
        panic!("expected an editable document");
    };
    assert_eq!(report.steps.len(), 0);
    assert_eq!(project, doc);
    assert_eq!(to_document_string(&project).unwrap(), text, "byte-stable");
    assert!(project.validate().is_ok());
}

#[test]
fn the_font_rules_are_invariants() {
    let mut keyed = font(1);
    keyed.hash = hash(2);
    let mut doc = with_fonts(&[font(1)]);
    doc.assets.fonts.insert(hash(1), keyed);
    assert!(
        matches!(doc.validate(), Err(Invariant::KeyMismatch { path, .. }) if path == "/assets/fonts")
    );

    let bad: Vec<(&str, Edit)> = vec![
        ("hash", Box::new(|f| f.hash = "XYZ".into())),
        ("family", Box::new(|f| f.family = "  ".into())),
        ("family", Box::new(|f| f.family = "a\nb".into())),
        ("weights", Box::new(|f| f.weight = 0)),
        ("weights", Box::new(|f| f.weight_max = 300)),
        ("weights", Box::new(|f| f.weight_max = 1001)),
        ("size", Box::new(|f| f.size = 0)),
        ("file_name", Box::new(|f| f.file_name.clear())),
        ("path", Box::new(|f| f.path_rel = Some(String::new()))),
    ];
    for (what, edit) in bad {
        let mut f = font(3);
        edit(&mut f);
        let mut doc = Project::new("bad");
        doc.assets.fonts.insert(f.hash.clone(), f);
        let violations = doc.violations();
        assert!(
            violations.iter().any(|v| matches!(
                v,
                Invariant::InvalidValue { .. } | Invariant::KeyMismatch { .. }
            )),
            "{what}: {violations:?}"
        );
    }

    let mut many = Project::new("many");
    for n in 0..=MAX_FONT_ASSETS {
        let mut f = font(0);
        f.hash = format!("{n:064x}");
        many.assets.fonts.insert(f.hash.clone(), f);
    }
    assert!(
        many.violations()
            .iter()
            .any(|v| matches!(v, Invariant::InvalidValue { path, .. } if path == "/assets/fonts"))
    );
}
