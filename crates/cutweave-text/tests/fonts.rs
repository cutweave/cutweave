// SPDX-License-Identifier: GPL-3.0-or-later
//! `FontDb` (WP-3A.02): resolution, fallback, the cached scan index and its timings. No network
//! and no dependence on the installed fonts: the tests use `tests/fonts/BebasNeue-Regular.ttf`
//! (OFL-1.1, 61 KB, committed as a plain file: `.gitattributes` puts only golden frames and UI
//! baselines in Git LFS) and rewrite its names and weight in memory to make more families.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use cutweave_text::fonts::scan::{FontCatalog, IndexStore, MemoryStore, ScanReport, system_dirs};
use cutweave_text::fonts::{
    BUNDLED_FAMILIES, Category, Embedding, FALLBACK_FAMILIES, FontDb, FontId, FontSource,
    FontStyle, SYSTEM_SANS, Script, generic_family, parse_meta,
};

const BEBAS: &[u8] = include_bytes!("fonts/BebasNeue-Regular.ttf");
const BEBAS_FAMILY: &str = "Bebas Neue";

fn table(data: &[u8], tag: [u8; 4]) -> Option<(usize, usize)> {
    let n = usize::from(u16::from_be_bytes([data[4], data[5]]));
    (0..n).find_map(|i| {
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
}

fn replace_all(hay: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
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

/// The test font renamed to `family` (at most 10 characters), with a weight class and slant.
fn variant(family: &str, weight: u16, italic: bool) -> Vec<u8> {
    assert!(family.len() <= BEBAS_FAMILY.len(), "{family}");
    let padded = format!("{family:<10}");
    let mut data = BEBAS.to_vec();
    let (name, len) = table(&data, *b"name").expect("name table");
    let utf16 = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<u8>>()
    };
    replace_all(
        &mut data[name..name + len],
        &utf16(BEBAS_FAMILY),
        &utf16(&padded),
    );
    replace_all(
        &mut data[name..name + len],
        BEBAS_FAMILY.as_bytes(),
        padded.as_bytes(),
    );
    let (os2, _) = table(&data, *b"OS/2").expect("OS/2 table");
    data[os2 + 4..os2 + 6].copy_from_slice(&weight.to_be_bytes());
    let sel = u16::from_be_bytes([data[os2 + 62], data[os2 + 63]]);
    let sel = if italic { (sel | 1) & !0x40 } else { sel };
    data[os2 + 62..os2 + 64].copy_from_slice(&sel.to_be_bytes());
    data
}

fn db_with(fonts: &[(&str, u16, bool, FontSource)]) -> FontDb {
    let mut db = FontDb::new();
    for (family, weight, italic, source) in fonts {
        db.add_data(variant(family, *weight, *italic), *source)
            .expect("a font");
    }
    db
}

fn family_of(db: &FontDb, id: FontId) -> String {
    db.face(id).expect("face").record.family
}

fn weight_of(db: &FontDb, id: FontId) -> u16 {
    db.face(id).expect("face").record.weight
}

// ----- the test font itself --------------------------------------------------------------------

#[test]
fn the_test_font_reports_its_names_licence_and_flags() {
    let meta = parse_meta(BEBAS).expect("parses");
    assert_eq!(meta.face.family, BEBAS_FAMILY);
    assert_eq!(meta.face.style, FontStyle::Normal);
    assert_eq!(meta.spdx.as_deref(), Some("OFL-1.1"));
    assert!(
        meta.copyright
            .as_deref()
            .is_some_and(|c| c.contains("Bebas Neue Project"))
    );
    assert!(meta.axes.is_empty() && !meta.face.variable);
    assert_ne!(meta.embedding, Embedding::Restricted);
    assert!(meta.embedding.allows_export());
    assert_eq!(meta.faces_in_file, 1);
    assert!(parse_meta(b"not a font").is_err());
}

// ----- identity ------------------------------------------------------------------------------

/// The module asserts that a `FontId` is a position and that a `FaceKey` is not. Both halves,
/// because a cache that is remapped across a font-set change (#323) rests on them.
#[test]
fn a_face_key_names_a_face_that_a_font_id_only_locates() {
    let mut db = db_with(&[
        ("Inter", 400, false, FontSource::Bundled),
        ("Lora", 700, true, FontSource::Bundled),
        ("Zzz", 400, false, FontSource::System),
    ]);
    // Every face answers to its own key.
    let before: Vec<(FontId, _)> = db
        .faces()
        .map(|f| (f.id, db.face_key(f.id).expect("a key")))
        .collect();
    assert_eq!(before.len(), 3);
    for (id, key) in &before {
        assert_eq!(db.id_of_key(key), Some(*id));
    }
    // A key of a face this database does not hold answers nothing, and so does an id past the end.
    let other = db_with(&[("Bangers", 400, false, FontSource::Bundled)]);
    assert_eq!(
        db.id_of_key(&other.face_key(FontId(0)).expect("a key")),
        None
    );
    assert_eq!(db.face_key(FontId(99)), None);

    // A project font sorts before every other source, so it moves every id; no key moves.
    db.add_data(variant("Aaa", 400, false), FontSource::Project)
        .expect("a font");
    for (old, key) in &before {
        let now = db.id_of_key(key).expect("the same face, one place later");
        assert_eq!(
            now,
            FontId(old.0 + 1),
            "the id of {key:?} should have moved"
        );
        assert_eq!(db.face_key(now).as_ref(), Some(key));
    }
}

/// The case the issue names: the background system scan finishing appends, because `System` is
/// the last source in the total order, so it moves no id at all.
#[test]
fn a_finished_system_scan_moves_no_project_bundled_or_pack_id() {
    let mut db = db_with(&[
        ("Inter", 400, false, FontSource::Project),
        ("Lora", 400, false, FontSource::Bundled),
        ("Zzz", 400, false, FontSource::Pack),
    ]);
    let before: Vec<(FontId, String, FontSource)> = db
        .faces()
        .map(|f| (f.id, f.record.family.clone(), f.source))
        .collect();
    assert_eq!(
        before.iter().map(|f| f.2).collect::<Vec<_>>(),
        [FontSource::Project, FontSource::Bundled, FontSource::Pack],
        "the total order starts with the source"
    );
    // What the scan does: a batch of system faces, under families that sort first and last.
    for family in ["Aaa", "Mmm", "Zzz"] {
        db.add_data(variant(family, 400, false), FontSource::System)
            .expect("a font");
    }
    assert_eq!(db.len(), 6);
    for (id, family, source) in before {
        let face = db.face(id).expect("the same id");
        assert_eq!(
            (face.record.family.as_str(), face.source),
            (family.as_str(), source),
            "{id} moved when the system scan finished"
        );
    }
}

// ----- resolution ----------------------------------------------------------------------------

#[test]
fn a_family_resolves_ignoring_case_and_spacing() {
    let db = db_with(&[("Lora", 400, false, FontSource::Bundled)]);
    for name in ["Lora", "lora", "  LORA ", "lOrA"] {
        let r = db.resolve_detailed(name, 400, false).expect("resolves");
        assert!(!r.fallback, "{name}");
        assert_eq!(family_of(&db, r.id), "Lora");
    }
    let spaced = db_with(&[("Noto Sans", 400, false, FontSource::Bundled)]);
    assert!(
        !spaced
            .resolve_detailed("noto   sans", 400, false)
            .expect("r")
            .fallback
    );
}

#[test]
fn the_weight_and_slant_closest_to_the_request_win() {
    let db = db_with(&[
        ("Lora", 400, false, FontSource::Bundled),
        ("Lora", 700, false, FontSource::Bundled),
        ("Lora", 400, true, FontSource::Bundled),
    ]);
    let pick = |w, i| {
        let id = db.resolve("Lora", w, i).expect("resolves");
        (
            weight_of(&db, id),
            db.face(id).expect("f").record.style.is_italic(),
        )
    };
    assert_eq!(pick(400, false), (400, false));
    assert_eq!(pick(700, false), (700, false));
    assert_eq!(pick(600, false), (700, false), "100 away beats 200");
    assert_eq!(pick(500, false), (400, false));
    assert_eq!(
        pick(550, false),
        (400, false),
        "a tie goes to the lighter face"
    );
    assert_eq!(pick(900, false), (700, false));
    assert_eq!(pick(400, true), (400, true));
    assert_eq!(
        pick(700, true),
        (400, true),
        "the slant matters before the weight"
    );
}

#[test]
fn a_project_font_beats_a_bundled_one_of_the_same_match_and_a_closer_weight_beats_the_source() {
    let db = db_with(&[
        ("Lora", 400, false, FontSource::System),
        ("Lora", 400, false, FontSource::Bundled),
        ("Lora", 400, false, FontSource::Project),
        ("Lora", 700, false, FontSource::System),
    ]);
    let id = db.resolve("Lora", 400, false).expect("r");
    assert_eq!(db.face(id).expect("f").source, FontSource::Project);
    let bold = db.resolve("Lora", 700, false).expect("r");
    assert_eq!(db.face(bold).expect("f").source, FontSource::System);
    assert_eq!(weight_of(&db, bold), 700);
}

#[test]
fn an_unknown_family_resolves_to_the_documented_fallback() {
    // The first existing family of FALLBACK_FAMILIES, at the requested weight: the bundled
    // families, then the systems' own sans-serif faces (#405).
    assert_eq!(FALLBACK_FAMILIES[..2], ["Inter", "Noto Sans"]);
    assert_eq!(FALLBACK_FAMILIES[2..], *SYSTEM_SANS);
    let db = db_with(&[
        ("Noto Sans", 400, false, FontSource::Bundled),
        ("Inter", 400, false, FontSource::Bundled),
        ("Inter", 700, false, FontSource::Bundled),
        ("Lora", 400, false, FontSource::Bundled),
    ]);
    let r = db
        .resolve_detailed("No Such Family", 700, false)
        .expect("r");
    assert!(r.fallback);
    assert_eq!(
        (family_of(&db, r.id), weight_of(&db, r.id)),
        ("Inter".to_owned(), 700)
    );
    // Deterministic: asking again, or asking for another unknown name, gives the same face.
    assert_eq!(db.resolve("Another One", 700, false), Some(r.id));
    assert_eq!(db.resolve("No Such Family", 700, false), Some(r.id));

    // Without Inter the next family answers; without any, the first face of the database.
    let noto = db_with(&[
        ("Noto Sans", 400, false, FontSource::Bundled),
        ("Lora", 400, false, FontSource::Bundled),
    ]);
    assert_eq!(
        family_of(&noto, noto.resolve("Zzz", 400, false).expect("r")),
        "Noto Sans"
    );
    let other = db_with(&[
        ("Roboto", 400, false, FontSource::Bundled),
        ("Lora", 400, false, FontSource::Bundled),
    ]);
    let first = other.resolve("Zzz", 400, false).expect("r");
    assert_eq!(first, FontId(0));
    assert_eq!(
        family_of(&other, first),
        "Lora",
        "the first face in the total order (family, case-folded)"
    );
    assert!(FontDb::new().resolve("Anything", 400, false).is_none());
}

/// #405: a machine without the bundled set used to draw every built-in style (Inter) in the
/// installed family that sorts first by name, Aharoni Bold on Windows, whose digits stand at
/// x-height. A system sans-serif answers instead, in the documented order, and the first face
/// only when none of them is installed.
#[test]
fn without_the_bundled_set_a_missing_family_falls_back_to_a_system_sans() {
    let system = |names: &[&str]| {
        let fonts: Vec<(&str, u16, bool, FontSource)> = names
            .iter()
            .map(|n| (*n, 700, false, FontSource::System))
            .collect();
        db_with(&fonts)
    };
    let db = system(&["Aharoni", "Arial", "Zapfino"]);
    assert_eq!(family_of(&db, FontId(0)), "Aharoni");
    let r = db.resolve_detailed("Inter", 800, false).expect("r");
    assert!(r.fallback);
    assert_eq!(family_of(&db, r.id), "Arial");
    // The documented order: Segoe UI before Helvetica before Arial.
    let db = system(&["Aharoni", "Arial", "Helvetica", "Segoe UI"]);
    assert_eq!(
        family_of(&db, db.resolve("Inter", 600, false).expect("r")),
        "Segoe UI"
    );
    let db = system(&["Aharoni", "Arial", "Helvetica"]);
    assert_eq!(
        family_of(&db, db.resolve("Inter", 600, false).expect("r")),
        "Helvetica"
    );
    // The Latin chain a cluster falls back along has them too, after the bundled families.
    let chain: Vec<String> = db
        .fallback_chain(Script::Latin)
        .into_iter()
        .map(|id| family_of(&db, id))
        .collect();
    assert_eq!(chain, ["Helvetica", "Arial"]);
    // None of them: the first face, as before.
    let db = system(&["Aharoni", "Zapfino"]);
    assert_eq!(db.resolve("Inter", 400, false), Some(FontId(0)));
}

#[test]
fn generic_names_map_to_bundled_families() {
    let db = db_with(&[
        ("Inter", 400, false, FontSource::Bundled),
        ("Lora", 400, false, FontSource::Bundled),
    ]);
    assert_eq!(generic_family("Sans-Serif"), Some("Inter"));
    assert_eq!(
        family_of(&db, db.resolve("serif", 400, false).expect("r")),
        "Lora"
    );
    assert_eq!(
        family_of(&db, db.resolve("sans-serif", 400, false).expect("r")),
        "Inter"
    );
    // A generic whose bundled family is absent falls back like any unknown name.
    assert!(
        db.resolve_detailed("monospace", 400, false)
            .expect("r")
            .fallback
    );
}

#[test]
fn ids_and_answers_do_not_depend_on_the_order_fonts_were_added() {
    let fonts = [
        ("Noto Sans", 400, false, FontSource::Bundled),
        ("Inter", 700, false, FontSource::Bundled),
        ("Inter", 400, false, FontSource::Bundled),
        ("Lora", 400, true, FontSource::Project),
        ("Roboto", 300, false, FontSource::System),
    ];
    let mut reversed = fonts;
    reversed.reverse();
    let (a, b) = (db_with(&fonts), db_with(&reversed));
    let shape = |db: &FontDb| {
        db.faces()
            .map(|f| (f.id, f.record.family, f.record.weight, f.source))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&a), shape(&b));
    for (family, w, i) in [
        ("Inter", 600, false),
        ("Lora", 400, false),
        ("Nope", 400, true),
    ] {
        assert_eq!(a.resolve(family, w, i), b.resolve(family, w, i));
    }
    let sources: Vec<FontSource> = a.faces().map(|f| f.source).collect();
    let mut sorted = sources.clone();
    sorted.sort();
    assert_eq!(sources, sorted, "project, bundled, pack, system");
}

// ----- fallback chains -----------------------------------------------------------------------

#[test]
fn a_script_has_a_documented_fallback_chain() {
    let db = db_with(&[
        ("Noto Sans", 400, false, FontSource::Bundled),
        ("Inter", 400, false, FontSource::Bundled),
        ("Inter", 700, false, FontSource::Bundled),
    ]);
    let names = |s| {
        db.fallback_chain(s)
            .into_iter()
            .map(|id| family_of(&db, id))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(Script::Latin), ["Inter", "Noto Sans"]);
    assert_eq!(names(Script::Cyrillic), ["Noto Sans", "Inter"]);
    assert_eq!(names(Script::Greek), ["Noto Sans", "Inter"]);
    // Packs are not installed: the bundled Noto Sans is the last resort of every pack script.
    for s in [
        Script::Cjk,
        Script::Arabic,
        Script::Devanagari,
        Script::Thai,
    ] {
        assert_eq!(names(s), ["Noto Sans"], "{s:?}");
    }
    // No family of the chain exists: the first face. Empty database: nothing.
    let lone = db_with(&[("Lora", 400, false, FontSource::System)]);
    assert_eq!(lone.fallback_chain(Script::Emoji), [FontId(0)]);
    assert_eq!(FontDb::new().fallback_chain(Script::Latin), []);
}

#[test]
fn the_pack_descriptions_match_the_fallback_table() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/packs");
    for script in Script::ALL {
        let Some(id) = script.pack() else { continue };
        let text = std::fs::read_to_string(root.join(id).join("pack.toml"))
            .unwrap_or_else(|e| panic!("assets/fonts/packs/{id}/pack.toml: {e}"));
        let pack: toml::Table = text.parse().expect("TOML");
        assert_eq!(pack["id"].as_str(), Some(id));
        assert_eq!(pack["kind"].as_str(), Some("font"));
        let families: Vec<&str> = pack["families"]
            .as_array()
            .expect("families")
            .iter()
            .filter_map(toml::Value::as_str)
            .collect();
        assert_ne!(families.len(), 0);
        for f in &families {
            assert!(
                script.families().contains(f),
                "{id}: {f} is not in the {script:?} chain"
            );
        }
        assert_eq!(
            pack["items"].as_array().map(Vec::len),
            Some(0),
            "a description only: the pack loader (WP-3G.01) and the content come later"
        );
    }
}

#[test]
fn the_category_table_matches_the_manifest() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let manifest: toml::Table = std::fs::read_to_string(root.join("manifest.toml"))
        .expect("manifest")
        .parse()
        .expect("TOML");
    let mut from_manifest: Vec<(String, String)> = manifest["font"]
        .as_array()
        .expect("fonts")
        .iter()
        .map(|f| {
            (
                f["family"].as_str().unwrap_or("").to_owned(),
                f["category"].as_str().unwrap_or("").to_owned(),
            )
        })
        .collect();
    from_manifest.sort();
    from_manifest.dedup();
    let mut from_code: Vec<(String, String)> = BUNDLED_FAMILIES
        .iter()
        .map(|(f, c)| ((*f).to_owned(), c.as_str().to_owned()))
        .collect();
    from_code.sort();
    assert_eq!(from_manifest, from_code);
    assert_eq!(Category::Monospace.as_str(), "monospace");
}

// ----- the scan and its cached index ------------------------------------------------------------

/// A store whose blobs are all damaged.
struct Junk;

impl IndexStore for Junk {
    fn load(&self, _: &str) -> Option<Vec<u8>> {
        Some(b"{not json".to_vec())
    }
    fn save(&self, _: &str, _: &[u8]) {}
}

static NEXT: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!(
            "cutweave-fonts-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `count` font files, each with its own family name (`Fam0000`, ...), in a few subfolders.
fn synthetic_fonts(dir: &Path, count: usize) {
    for i in 0..count {
        let sub = dir.join(format!("group{}", i % 5));
        std::fs::create_dir_all(&sub).expect("subfolder");
        let data = variant(
            &format!("Fam{i:04}"),
            100 + u16::try_from(i % 9).unwrap_or(0) * 100,
            i % 7 == 0,
        );
        std::fs::write(sub.join(format!("font{i:04}.ttf")), data).expect("write font");
    }
}

fn scan(
    dir: &Path,
    store: &dyn IndexStore,
) -> (FontDb, cutweave_text::fonts::scan::ScanReport, Duration) {
    let mut db = FontDb::new();
    let start = Instant::now();
    let report = db.add_dirs(&[dir.to_path_buf()], FontSource::System, Some(store));
    (db, report, start.elapsed())
}

#[test]
fn a_scan_of_500_fonts_is_fast_cold_and_faster_warm() {
    let dir = TempDir::new("scan500");
    synthetic_fonts(&dir.0, 500);
    // Timing tests on a loaded machine: keep the best of three runs, each from a cold index.
    let mut cold = Duration::MAX;
    for _ in 0..3 {
        let (db, report, took) = scan(&dir.0, &MemoryStore::default());
        assert_eq!(
            (db.len(), report.files, report.parsed, report.reused),
            (500, 500, 500, 0)
        );
        cold = cold.min(took);
    }
    let store = MemoryStore::default();
    scan(&dir.0, &store);
    let mut warm = Duration::MAX;
    for _ in 0..3 {
        let (db, report, took) = scan(&dir.0, &store);
        assert_eq!(
            (db.len(), report.parsed, report.reused),
            (500, 0, 500),
            "the index answers"
        );
        warm = warm.min(took);
    }
    eprintln!("500 fonts: cold {cold:?}, warm {warm:?}");
    assert!(
        cold < Duration::from_millis(1500),
        "cold scan took {cold:?}"
    );
    assert!(warm < Duration::from_millis(100), "warm scan took {warm:?}");
}

#[test]
fn a_warm_scan_gives_the_same_database_and_reparses_only_what_changed() {
    let dir = TempDir::new("scanchange");
    synthetic_fonts(&dir.0, 20);
    let store = MemoryStore::default();
    let (cold_db, ..) = scan(&dir.0, &store);
    let (warm_db, report, _) = scan(&dir.0, &store);
    let shape = |db: &FontDb| {
        db.faces()
            .map(|f| (f.id, f.record, f.path))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&cold_db), shape(&warm_db));
    assert_eq!(report.parsed, 0);

    // One file replaced (a different size), one added, one removed.
    std::fs::write(
        dir.0.join("group0").join("font0000.ttf"),
        variant("Replaced", 700, false),
    )
    .expect("write");
    std::fs::write(
        dir.0.join("group1").join("added.ttf"),
        variant("Added", 400, false),
    )
    .expect("write");
    std::fs::remove_file(dir.0.join("group2").join("font0002.ttf")).expect("remove");
    let (db, report, _) = scan(&dir.0, &store);
    assert_eq!((report.files, report.parsed, report.reused), (20, 2, 18));
    assert!(db.best_in_family("Replaced", 400, false).is_some());
    assert!(db.best_in_family("Added", 400, false).is_some());
    assert!(db.best_in_family("Fam0000", 400, false).is_none());
    assert!(db.best_in_family("Fam0002", 400, false).is_none());
}

/// #429: an agent's frame and an export wait for the background scan instead of laying text out
/// with whatever the scan has published so far, and the preview learns from the generation
/// that the set grew.
#[test]
fn a_running_scan_can_be_waited_for_and_each_publish_moves_the_generation() {
    let catalog = FontCatalog::new(None, None);
    assert!(
        catalog.wait_scanned(Duration::ZERO),
        "no scan was started: nothing to wait for"
    );
    assert_eq!(catalog.generation(), 0);
    let (release, held) = std::sync::mpsc::channel::<()>();
    let scan = catalog.scan_with(move |db| {
        let _ = held.recv();
        db.add_data(variant("Arial", 400, false), FontSource::System)
            .expect("a font");
        ScanReport::default()
    });
    // Marked running before `scan_with` returns, so nobody sees the empty set as final.
    assert!(catalog.is_scanning());
    assert!(
        !catalog.wait_scanned(Duration::from_millis(30)),
        "the scan is held"
    );
    assert!(catalog.snapshot().is_empty());
    assert_eq!(catalog.generation(), 0);
    let waiter = {
        let catalog = std::sync::Arc::clone(&catalog);
        std::thread::spawn(move || catalog.wait_scanned(Duration::from_secs(60)))
    };
    release.send(()).expect("the scan is waiting");
    assert!(waiter.join().expect("the waiter"), "woken by the publish");
    scan.join().expect("the scan");
    assert_eq!(catalog.generation(), 1);
    assert_eq!(catalog.snapshot().len(), 1);
    // A panicking scan still ends, and publishes the set it was given.
    let _ = catalog.scan_with(|_| panic!("a broken font folder")).join();
    assert!(catalog.wait_scanned(Duration::from_secs(60)));
    assert_eq!(catalog.generation(), 2);
    assert_eq!(catalog.snapshot().len(), 1);
}

#[test]
fn a_damaged_or_foreign_index_is_rebuilt_and_non_fonts_are_remembered() {
    let dir = TempDir::new("scanbad");
    synthetic_fonts(&dir.0, 3);
    std::fs::write(dir.0.join("readme.ttf"), b"this is not a font").expect("write");
    let store = MemoryStore::default();
    let (db, report, _) = scan(&dir.0, &store);
    assert_eq!((db.len(), report.files, report.unreadable), (3, 4, 1));
    let (_, again, _) = scan(&dir.0, &store);
    assert_eq!(
        again.parsed, 0,
        "the file that is not a font is not parsed again"
    );
    // Wreck every blob in the store.
    let (db, report, _) = scan(&dir.0, &Junk);
    assert_eq!((db.len(), report.parsed), (3, 4));
}

#[test]
fn the_system_fonts_scan_without_depending_on_which_are_installed() {
    let mut db = FontDb::new();
    let report = db.add_system(None);
    assert_eq!(report.faces, db.len());
    assert!(system_dirs().iter().all(|d| d.is_dir()));
    // Whatever is installed: each face resolves by its own family to a face of that family, and
    // every request resolves to something iff there is any face.
    for face in db.faces().take(50) {
        let id = db
            .resolve(
                &face.record.family,
                face.record.weight,
                face.record.style.is_italic(),
            )
            .expect("resolves");
        let got = db.face(id).expect("face");
        assert!(
            got.record.family.eq_ignore_ascii_case(&face.record.family)
                || got
                    .record
                    .aliases
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(&face.record.family))
        );
    }
    assert_eq!(
        db.resolve("No Such Family 7f3a", 400, false).is_some(),
        !db.is_empty()
    );
    for script in Script::ALL {
        assert_eq!(db.fallback_chain(script).is_empty(), db.is_empty());
    }
    let total: usize = db.families().iter().map(|f| f.faces).sum();
    assert_eq!(total, db.len());
}

#[test]
fn the_fetched_bundled_set_when_present_fits_the_payload_budget_and_resolves() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
    let manifest: toml::Table = std::fs::read_to_string(dir.join("manifest.toml"))
        .expect("manifest")
        .parse()
        .expect("TOML");
    let mut on_disk = 0_u64;
    let mut missing = false;
    for f in manifest["font"].as_array().expect("fonts") {
        if f["tier"].as_str() != Some("bundled") {
            continue;
        }
        match std::fs::metadata(dir.join(f["file"].as_str().unwrap_or(""))) {
            Ok(m) => on_disk += m.len(),
            Err(_) => missing = true,
        }
    }
    if missing {
        eprintln!(
            "bundled fonts not fetched (cargo xtask fetch-fonts): skipping the on-disk checks"
        );
        return;
    }
    assert!(on_disk <= 25_000_000, "bundled payload is {on_disk} bytes");
    let mut db = FontDb::new();
    db.add_dirs(std::slice::from_ref(&dir), FontSource::Bundled, None);
    for (family, _) in BUNDLED_FAMILIES
        .iter()
        .filter(|(f, _)| *f != "Noto Color Emoji")
    {
        let r = db.resolve_detailed(family, 400, false).expect("resolves");
        assert!(!r.fallback, "{family} is bundled");
    }
    let bold = db.resolve("Inter", 700, false).expect("r");
    assert!(
        db.face(bold).expect("f").record.variable,
        "Inter is one variable font"
    );
}
