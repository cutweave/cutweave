// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-3A.02: the `font.*` commands. The harness checks undo/redo identity and document validity
//! after every successful command; here the behaviour: `font.import` shows the licence and
//! embedding flags and adds one asset per file content, bad files are `Invalid{/path}`,
//! `font.list` is a stable listing (snapshot) over a synthetic font set, a project font that is
//! missing or changed gets a warning and its text a fallback, and collecting copies fonts into
//! the copy's `fonts/` folder. No network; the only font file is the OFL test font of
//! `cutweave-text`, renamed in memory where more families are needed.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use common::{H, assert_invalid};
use cutweave_model::{FontAsset, FontEmbedding, FontStyleKind, Project};
use cutweave_ops::font::{
    FontGet, FontList, FontSourceKind, ListFilter, list_fonts, project_fonts, run_get, run_list,
    text_font_warnings,
};
use cutweave_ops::project::collect::{CollectOptions, plan_collect};
use cutweave_text::fonts::{FontDb, FontSource, content_hash};
use serde_json::{Value, json};

const BEBAS: &[u8] = include_bytes!("../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");

fn test_font_path() -> String {
    format!(
        "{}/../cutweave-text/tests/fonts/BebasNeue-Regular.ttf",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn table(data: &[u8], tag: [u8; 4]) -> (usize, usize) {
    let n = usize::from(u16::from_be_bytes([data[4], data[5]]));
    (0..n)
        .find_map(|i| {
            let rec = 12 + 16 * i;
            (data[rec..rec + 4] == tag[..]).then(|| {
                let be = |o: usize| {
                    u32::from_be_bytes([
                        data[rec + o],
                        data[rec + o + 1],
                        data[rec + o + 2],
                        data[rec + o + 3],
                    ]) as usize
                };
                (be(8), be(12))
            })
        })
        .expect("table")
}

fn replace_all(hay: &mut [u8], from: &[u8], to: &[u8]) {
    let mut i = 0;
    while i + from.len() <= hay.len() {
        if hay[i..i + from.len()] == *from {
            hay[i..i + from.len()].copy_from_slice(to);
            i += from.len();
        } else {
            i += 1;
        }
    }
}

/// The test font renamed to `family` (at most 10 characters) with a weight class and slant.
fn variant(family: &str, weight: u16, italic: bool) -> Vec<u8> {
    let padded = format!("{family:<10}");
    let mut data = BEBAS.to_vec();
    let (name, len) = table(&data, *b"name");
    let utf16 = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<u8>>()
    };
    replace_all(
        &mut data[name..name + len],
        &utf16("Bebas Neue"),
        &utf16(&padded),
    );
    replace_all(
        &mut data[name..name + len],
        b"Bebas Neue",
        padded.as_bytes(),
    );
    let (os2, _) = table(&data, *b"OS/2");
    data[os2 + 4..os2 + 6].copy_from_slice(&weight.to_be_bytes());
    let sel = u16::from_be_bytes([data[os2 + 62], data[os2 + 63]]);
    let sel = if italic { (sel | 1) & !0x40 } else { sel };
    data[os2 + 62..os2 + 64].copy_from_slice(&sel.to_be_bytes());
    data
}

/// A fixed set standing in for the bundled and system fonts.
fn synthetic_db() -> FontDb {
    let mut db = FontDb::new();
    for (family, weight, italic, source) in [
        ("Inter", 400, false, FontSource::Bundled),
        ("Inter", 700, false, FontSource::Bundled),
        ("Inter", 400, true, FontSource::Bundled),
        ("Noto Sans", 400, false, FontSource::Bundled),
        ("Lora", 400, false, FontSource::Bundled),
        ("Bangers", 400, false, FontSource::Bundled),
        ("Caveat", 400, false, FontSource::Bundled),
        ("Arial", 400, false, FontSource::System),
        ("Arial", 700, false, FontSource::System),
    ] {
        db.add_data(variant(family, weight, italic), source)
            .unwrap();
    }
    db
}

struct TempDir(PathBuf);

static NEXT: AtomicU32 = AtomicU32::new(0);

impl TempDir {
    fn new() -> TempDir {
        let dir = std::env::temp_dir().join(format!(
            "cutweave-ops-font-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn asset_for(bytes: &[u8], family: &str, path: &Path) -> FontAsset {
    FontAsset {
        hash: content_hash(bytes),
        family: family.to_owned(),
        style: FontStyleKind::Normal,
        weight: 400,
        weight_min: 400,
        weight_max: 400,
        variable: false,
        file_name: path.file_name().unwrap().to_string_lossy().into_owned(),
        size: u32::try_from(bytes.len()).unwrap(),
        path_abs: Some(path.to_string_lossy().into_owned()),
        path_rel: None,
        license: Some("OFL-1.1".into()),
        embedding: FontEmbedding::Installable,
    }
}

// ----- font.import --------------------------------------------------------------------------------

#[test]
fn import_adds_one_asset_and_shows_the_licence_and_embedding_flags() {
    let (mut h, _) = H::project();
    let out = h.ok("font.import", json!({"path": test_font_path()}));
    assert_eq!(out["added"], true);
    let hash = out["asset"].as_str().unwrap().to_owned();
    assert_eq!(
        hash,
        content_hash(BEBAS),
        "keyed by the BLAKE3 content hash"
    );
    let font = &out["font"];
    assert_eq!(font["family"], "Bebas Neue");
    assert_eq!(font["license"], "OFL-1.1");
    assert_eq!(font["source"], "project");
    assert_eq!(font["variable"], false);
    assert!(font["embedding"].is_string() && font["subsetting_allowed"].is_boolean());
    assert!(
        font["copyright"]
            .as_str()
            .unwrap()
            .contains("Bebas Neue Project")
    );
    assert_eq!(font["notes"], json!([]), "an OFL-1.1 font needs no note");

    let doc = h.doc();
    let asset = &doc.assets.fonts[&hash];
    assert_eq!((asset.family.as_str(), asset.weight), ("Bebas Neue", 400));
    assert_eq!(asset.license.as_deref(), Some("OFL-1.1"));
    assert_eq!(asset.path_abs.as_deref(), Some(test_font_path().as_str()));

    // The same file again is the same asset: nothing changes.
    let commits = h.commits();
    let again = h.ok("font.import", json!({"path": test_font_path()}));
    assert_eq!(
        (again["added"].clone(), again["asset"].clone()),
        (json!(false), json!(hash))
    );
    assert_eq!(h.doc(), doc);
    let _ = commits;
}

#[test]
fn import_rejects_what_is_not_a_font_file() {
    let (mut h, _) = H::project();
    let dir = TempDir::new();
    let fake = dir.0.join("fake.ttf");
    std::fs::write(&fake, b"this is not a font").unwrap();
    let empty = dir.0.join("empty.ttf");
    std::fs::write(&empty, b"").unwrap();
    let text = dir.0.join("notes.txt");
    std::fs::write(&text, BEBAS).unwrap();
    for bad in [
        String::new(),
        "relative/font.ttf".to_owned(),
        "/no/such/dir/font.ttf".to_owned(),
        fake.to_string_lossy().into_owned(),
        empty.to_string_lossy().into_owned(),
        text.to_string_lossy().into_owned(),
        dir.0.to_string_lossy().into_owned(),
    ] {
        assert_invalid(h.run("font.import", json!({"path": bad})), "/path");
    }
    assert!(h.doc().assets.is_empty(), "nothing was added");
    assert!(
        h.run("font.import", json!({"path": test_font_path(), "extra": 1}))
            .is_err(),
        "unknown fields are refused"
    );
}

// ----- font.list ----------------------------------------------------------------------------------

fn project_with_font() -> (Project, PathBuf) {
    let mut doc = Project::new("fonts");
    let path = PathBuf::from("/fonts/BebasNeue-Regular.ttf");
    let asset = asset_for(BEBAS, "Bebas Neue", &path);
    doc.assets.fonts.insert(asset.hash.clone(), asset);
    (doc, path)
}

#[test]
fn font_list_is_a_stable_listing() {
    let db = synthetic_db();
    let (doc, _) = project_with_font();
    let ask =
        |query: Option<&str>, category: Option<&str>, source: Option<&str>, limit: Option<u32>| {
            let params: FontList = serde_json::from_value(
                json!({"query": query, "category": category, "source": source, "limit": limit}),
            )
            .unwrap();
            // The project's font file is not on disk here: its warning is part of the listing.
            serde_json::to_value(run_list(&params, &doc, &db, false).unwrap()).unwrap()
        };
    insta::assert_json_snapshot!("font_list_everything", ask(None, None, None, None));
    insta::assert_json_snapshot!("font_list_serif", ask(None, Some("serif"), None, None));
    insta::assert_json_snapshot!("font_list_system", ask(None, None, Some("system"), None));
    insta::assert_json_snapshot!("font_list_query", ask(Some("  NOTO  "), None, None, None));
    let limited = ask(None, None, None, Some(2));
    assert_eq!(limited["fonts"].as_array().unwrap().len(), 2);
    assert_eq!(
        limited["total"], 7,
        "total counts the matches before the limit"
    );
}

#[test]
fn font_list_rejects_a_bad_limit_and_the_registered_query_works() {
    let db = synthetic_db();
    let doc = Project::new("p");
    for limit in [0, 501] {
        let params: FontList = serde_json::from_value(json!({"limit": limit})).unwrap();
        assert!(run_list(&params, &doc, &db, false).is_err());
    }
    let (h, _) = H::project();
    // The process's catalog: whatever fonts this machine has, the answer is well formed.
    let out = h.query("font.list", json!({"limit": 5})).unwrap();
    assert!(out["fonts"].is_array() && out["scanning"].is_boolean() && out["total"].is_u64());
    assert!(h.query("font.list", json!({"limit": 0})).is_err());
    match h.query("font.get", json!({"family": "sans-serif"})) {
        Ok(got) => assert!(got["font"]["family"].is_string() || got["font"].is_object()),
        // A checkout without the fetched bundled fonts, whose system scan has not finished yet,
        // has nothing to resolve to: that is an invalid request, not a failure.
        Err(e) => assert!(
            format!("{e:?}").contains("no fonts are available yet"),
            "font.get failed for another reason: {e:?}"
        ),
    }
}

#[test]
fn list_fonts_orders_project_fonts_first_then_by_source_and_name() {
    let db = synthetic_db();
    let (doc, _) = project_with_font();
    let rows = list_fonts(&doc, &db, &ListFilter::default());
    let order: Vec<(FontSourceKind, &str)> =
        rows.iter().map(|r| (r.source, r.family.as_str())).collect();
    assert_eq!(
        order,
        [
            (FontSourceKind::Project, "Bebas Neue"),
            (FontSourceKind::Bundled, "Bangers"),
            (FontSourceKind::Bundled, "Caveat"),
            (FontSourceKind::Bundled, "Inter"),
            (FontSourceKind::Bundled, "Lora"),
            (FontSourceKind::Bundled, "Noto Sans"),
            (FontSourceKind::System, "Arial"),
        ]
    );
    let inter = rows.iter().find(|r| r.family == "Inter").unwrap();
    assert_eq!(
        (inter.weights.clone(), inter.italic, inter.faces),
        (vec![400, 700], true, 3)
    );
}

// ----- font.get and the fallback ----------------------------------------------------------------------

#[test]
fn font_get_resolves_like_the_renderer_and_says_when_it_fell_back() {
    let db = synthetic_db();
    let doc = Project::new("p");
    let get = |family: &str, weight: Option<u16>, italic: Option<bool>| {
        let p: FontGet =
            serde_json::from_value(json!({"family": family, "weight": weight, "italic": italic}))
                .unwrap();
        run_get(&p, &doc, &db).unwrap()
    };
    let inter = get("inter", Some(700), None);
    assert!(!inter.fallback);
    assert_eq!(
        (inter.font.family.as_str(), inter.font.weight),
        ("Inter", 700)
    );
    assert_eq!(inter.font.source, FontSourceKind::Bundled);
    let generic = get("serif", None, None);
    assert_eq!(generic.font.family, "Lora");
    // Nobody has it: Inter answers, at the weight asked for.
    let unknown = get("Comic Papyrus", Some(700), None);
    assert!(unknown.fallback);
    assert_eq!(
        (unknown.font.family.as_str(), unknown.font.weight),
        ("Inter", 700)
    );
    assert_eq!(unknown.requested, "Comic Papyrus");
    for bad in [
        json!({"family": ""}),
        json!({"family": "Inter", "weight": 0}),
        json!({"family": "Inter", "weight": 1001}),
    ] {
        let p: FontGet = serde_json::from_value(bad).unwrap();
        assert!(run_get(&p, &doc, &db).is_err());
    }
    let p: FontGet = serde_json::from_value(json!({"family": "Inter"})).unwrap();
    assert!(
        run_get(&p, &doc, &FontDb::new()).is_err(),
        "no fonts known at all"
    );
}

#[test]
fn a_missing_or_changed_project_font_warns_and_its_text_falls_back() {
    let dir = TempDir::new();
    let path = dir.0.join("Bebas.ttf");
    std::fs::write(&path, BEBAS).unwrap();
    let base = synthetic_db();
    let mut doc = Project::new("p");
    let asset = asset_for(BEBAS, "Bebas Neue", &path);
    let hash = asset.hash.clone();
    doc.assets.fonts.insert(hash.clone(), asset);

    // Present: the project's font is used, from the project source.
    let ok = project_fonts(&doc, &base, None);
    assert_eq!(ok.warnings.len(), 0);
    let id = ok.db.resolve("Bebas Neue", 400, false).unwrap();
    assert_eq!(ok.db.face(id).unwrap().source, FontSource::Project);

    // Changed since the import.
    std::fs::write(&path, variant("Other", 400, false)).unwrap();
    let changed = project_fonts(&doc, &base, None);
    assert_eq!(changed.warnings.len(), 1);
    assert_eq!(changed.warnings[0].code, "font_changed");
    assert_eq!(changed.warnings[0].asset.as_deref(), Some(hash.as_str()));
    assert!(
        changed
            .db
            .resolve_detailed("Bebas Neue", 400, false)
            .unwrap()
            .fallback
    );

    // Gone.
    std::fs::remove_file(&path).unwrap();
    let missing = project_fonts(&doc, &base, None);
    assert_eq!(missing.warnings[0].code, "font_missing");
    assert!(missing.warnings[0].message.contains("falls back"));

    // Found again through the path relative to the project folder.
    let rel = doc.assets.fonts.get_mut(&hash).unwrap();
    rel.path_abs = Some("/gone/Bebas.ttf".into());
    rel.path_rel = Some("Bebas.ttf".into());
    std::fs::write(&path, BEBAS).unwrap();
    assert_eq!(project_fonts(&doc, &base, Some(&dir.0)).warnings.len(), 0);
}

#[test]
fn text_naming_an_unavailable_family_is_reported_per_item() {
    let (mut h, _) = H::project();
    let a = h.ok(
        "text.add",
        json!({"text": "Hello", "style": {"font": {"family": "Zapfino Extreme"}}}),
    );
    h.ok(
        "text.add",
        json!({"text": "Fine", "style": {"font": {"family": "Inter"}}}),
    );
    let doc = h.doc();
    let db = synthetic_db();
    let warnings = text_font_warnings(&doc, &db);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert_eq!(warnings[0].code, "font_fallback");
    assert_eq!(warnings[0].family, "Zapfino Extreme");
    assert_eq!(serde_json::to_value(warnings[0].item).unwrap(), a["item"]);
    assert!(warnings[0].message.contains("Inter"));
    // With no fonts at all there is nothing to fall back to, and nothing to say.
    assert_eq!(text_font_warnings(&doc, &FontDb::new()).len(), 0);
}

// ----- collect ------------------------------------------------------------------------------------------

#[test]
fn collecting_copies_project_fonts_into_a_fonts_folder() {
    let dir = TempDir::new();
    let font = dir.0.join("Bebas.ttf");
    std::fs::write(&font, BEBAS).unwrap();
    let mut doc = Project::new("p");
    let asset = asset_for(BEBAS, "Bebas Neue", &font);
    let hash = asset.hash.clone();
    doc.assets.fonts.insert(hash.clone(), asset);
    // A font whose file is gone is not planned.
    let ghost = asset_for(b"ghost", "Ghost", &dir.0.join("ghost.ttf"));
    doc.assets.fonts.insert(ghost.hash.clone(), ghost);

    let dest = dir.0.join("collected");
    let options = CollectOptions {
        dest: dest.to_string_lossy().into_owned(),
        mode: None,
        trim_unused: None,
        include_generated: None,
    };
    let plan = plan_collect(&doc, None, &options);
    assert_eq!(plan.files.len(), 1);
    let file = &plan.files[0];
    assert_eq!(file.from, font);
    assert_eq!(file.to, dest.join("fonts").join(format!("{hash}.ttf")));
    assert!(file.media.is_empty(), "a font is not media");
    let copy = &plan.doc.assets.fonts[&hash];
    assert_eq!(
        copy.path_rel.as_deref(),
        Some(format!("fonts/{hash}.ttf").as_str())
    );
    assert_eq!(
        copy.path_abs.as_deref(),
        Some(file.to.to_string_lossy().as_ref())
    );
    assert!(
        plan.doc.assets.fonts.values().any(|f| f.family == "Ghost"),
        "the ghost stays, unchanged"
    );
    let _: Value = json!(null);
}
