// SPDX-License-Identifier: GPL-3.0-or-later
//! Layout (WP-3A.03): snapshots of the fixtures the work package names, the auto-fit property
//! and the glyph rectangles the editor's caret and selection sit on.
//!
//! **What makes a snapshot the same on Windows, macOS and Linux.** The database holds only the
//! bytes of the bundled font files, which `cargo xtask fetch-fonts` checks against a SHA-256, so
//! no installed font and no platform font API can take part. Shaping and metrics come from
//! `swash`, which reads the same font tables everywhere; segmentation comes from the ICU
//! dictionary models, which are table lookups with no floating-point step. Every length is
//! quantised to 1/64 px as it leaves the font, so the sums are exact in `f64` and no coordinate
//! depends on the order of addition, and the numbers are written by `serde_json`, whose
//! formatting is the platform-independent shortest round-trip. Only Windows was run here; the
//! other two platforms are unverified.
//!
//! **What the bundled set can and cannot show.** The bundled tier covers Latin, Cyrillic, Greek
//! and (through `Noto Sans`) Devanagari. Arabic, Hebrew, the CJK scripts, Thai and colour emoji
//! are **downloadable packs** that WP-3A.02 left empty until WP-3G.01 writes the loader, so in
//! those fixtures every glyph is the fallback face's `.notdef`. The snapshots still pin what
//! this work package owns for them — the bidi levels and display order, the cluster boundaries,
//! where the lines break and how the words are grouped, all of which are decided from the
//! characters — but not which glyph a shaper would pick. The assertions below check the
//! character-level behaviour directly so those fixtures still bite.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};

use cutweave_model::text::{
    AutoFit, CaseTransform, FontAxis, FontSpec, RichText, Run, RunStyle, TextAlign, TextStyle,
    VerticalAlign,
};
use cutweave_text::fonts::{FontDb, FontId, FontSource};
use cutweave_text::layout::{Fit, LayoutBox, LayoutStyle, TextLayout, layout};
use insta::assert_json_snapshot;
use proptest::prelude::*;

/// The bundled files the fixtures use, in a fixed order, so a [`FontId`] is the same in every
/// run. `Noto Color Emoji` is a downloadable pack (WP-3A.02), so emoji fall back here.
const FILES: &[&str] = &[
    "inter/Inter-Variable.ttf",
    "inter/Inter-Italic-Variable.ttf",
    "notosans/NotoSans-Variable.ttf",
    "jetbrainsmono/JetBrainsMono-Variable.ttf",
    "bebasneue/BebasNeue-Regular.ttf",
];

fn fonts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")
}

/// The database the fixtures lay out with, or `None` when the fonts have not been fetched.
fn bundled() -> Option<FontDb> {
    let dir = fonts_dir();
    let mut db = FontDb::new();
    for file in FILES {
        let bytes = std::fs::read(dir.join(file)).ok()?;
        db.add_data(bytes, FontSource::Bundled).ok()?;
    }
    Some(db)
}

/// Runs `f` with the bundled set, or says why it did not.
fn with_fonts(f: impl FnOnce(&FontDb)) {
    match bundled() {
        Some(db) => f(&db),
        None => eprintln!(
            "bundled fonts not fetched (cargo xtask fetch-fonts): skipping the layout snapshots"
        ),
    }
}

/// A style to vary from: 72 reference pixels of Inter, centred, single-spaced.
fn style() -> TextStyle {
    let mut style = TextStyle::default();
    style.size.set(72.0);
    style.line_height.set(1.2);
    style.letter_spacing.set(0.0);
    style.align = TextAlign::Left;
    style.v_align = VerticalAlign::Top;
    style
}

/// The style's layout half, with the animatable numbers at their base values.
fn resolved(style: &TextStyle) -> LayoutStyle {
    LayoutStyle::from_style(style)
}

fn plain(text: &str) -> RichText {
    RichText::plain(text)
}

/// Whether the glyphs of a byte range run right to left: later characters sit further left.
fn runs_right_to_left(out: &TextLayout, range: std::ops::Range<u32>) -> bool {
    let mut seen: Vec<(u32, f64)> = out
        .glyphs
        .iter()
        .filter(|g| range.contains(&g.cluster))
        .map(|g| (g.cluster, g.x))
        .collect();
    seen.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    seen.dedup_by_key(|(c, _)| *c);
    // Later characters sit further left.
    seen.len() > 1 && seen.windows(2).all(|w| w[1].1 < w[0].1)
}

// ----- the fixtures ------------------------------------------------------------------------------

#[test]
fn latin_in_a_box_wraps_at_the_width() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("The quick brown fox jumps over the lazy dog"),
            &resolved(&style()),
            LayoutBox::new(600.0, 400.0),
            1.0,
        );
        assert!(out.lines.len() > 1, "it should wrap");
        assert_json_snapshot!("latin", out);
    });
}

#[test]
fn per_run_style_changes_font_size_and_case_inside_one_item() {
    with_fonts(|db| {
        let rich = RichText {
            runs: vec![
                Run::plain("plain "),
                Run {
                    text: "small mono ".to_owned(),
                    style: Some(RunStyle {
                        size: Some(36.0),
                        font: Some(FontSpec {
                            family: "JetBrains Mono".to_owned(),
                            weight: 400,
                            italic: false,
                            axes: Vec::new(),
                        }),
                        ..RunStyle::default()
                    }),
                },
                Run {
                    text: "shouted".to_owned(),
                    style: Some(RunStyle {
                        case_transform: Some(CaseTransform::Upper),
                        ..RunStyle::default()
                    }),
                },
            ],
        };
        let out = layout(db, &rich, &resolved(&style()), LayoutBox::unbounded(), 1.0);
        let runs: Vec<u32> = out.glyphs.iter().map(|g| g.run).collect();
        assert!(runs.contains(&0) && runs.contains(&1) && runs.contains(&2));
        assert_json_snapshot!("latin_runs", out);
    });
}

#[test]
fn arabic_is_laid_out_right_to_left() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("مرحبا بالعالم"),
            &resolved(&style()),
            LayoutBox::new(600.0, 200.0),
            1.0,
        );
        assert!(out.lines[0].rtl, "the base direction is right to left");
        assert!(
            runs_right_to_left(&out, 0..u32::try_from("مرحبا".len()).unwrap()),
            "the first word reads right to left"
        );
        assert_json_snapshot!("arabic_rtl", out);
    });
}

#[test]
fn hebrew_is_laid_out_right_to_left() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("שלום עולם"),
            &resolved(&style()),
            LayoutBox::new(600.0, 200.0),
            1.0,
        );
        assert!(out.lines[0].rtl);
        assert!(runs_right_to_left(
            &out,
            0..u32::try_from("שלום עולם".len()).unwrap()
        ));
        assert_json_snapshot!("hebrew", out);
    });
}

#[test]
fn a_right_to_left_word_inside_latin_keeps_its_own_direction() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("Hello שלום world"),
            &resolved(&style()),
            LayoutBox::new(800.0, 200.0),
            1.0,
        );
        assert!(!out.lines[0].rtl, "the paragraph is left to right");
        assert!(out.glyphs.iter().any(|g| g.rtl), "the Hebrew run is not");
        let hebrew = u32::try_from("Hello ".len()).unwrap();
        let end = hebrew + u32::try_from("שלום".len()).unwrap();
        assert!(
            runs_right_to_left(&out, hebrew..end),
            "the Hebrew word reads right to left inside a left-to-right line"
        );
        assert!(
            !runs_right_to_left(&out, 0..hebrew),
            "the Latin word does not"
        );
        assert_json_snapshot!("mixed_bidi", out);
    });
}

#[test]
fn japanese_breaks_inside_the_box_without_spaces() {
    with_fonts(|db| {
        let mut style = style();
        style.size.set(48.0);
        let out = layout(
            db,
            &plain("日本語の文章です。改行を試します。"),
            &resolved(&style),
            LayoutBox::new(300.0, 400.0),
            1.0,
        );
        assert!(out.lines.len() > 1, "a narrow box breaks CJK text");
        let text = "日本語の文章です。改行を試します。";
        for line in &out.lines {
            let first = text[line.start as usize..].chars().next();
            assert!(
                !first.is_some_and(|c| cutweave_text::layout::NOT_AT_LINE_START.contains(c)),
                "kinsoku: a line must not start with {first:?}"
            );
        }
        assert_json_snapshot!("japanese", out);
    });
}

#[test]
fn thai_breaks_between_words_that_have_no_spaces() {
    with_fonts(|db| {
        let text = "ฉันกินกระจกได้";
        let out = layout(
            db,
            &plain(text),
            &resolved(&style()),
            LayoutBox::new(200.0, 400.0),
            1.0,
        );
        // Thai writes without spaces, so every break here came from the dictionary model.
        assert!(out.lines.len() > 1, "{} lines", out.lines.len());
        assert!(!text.contains(' '));
        for line in &out.lines {
            let last = u32::try_from(out.lines.len()).unwrap();
            assert!(line.start < line.end || line.index + 1 == last);
        }
        assert_json_snapshot!("thai", out);
    });
}

#[test]
fn devanagari_clusters_stay_whole() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("नमस्ते दुनिया"),
            &resolved(&style()),
            LayoutBox::new(600.0, 200.0),
            1.0,
        );
        // `Noto Sans` carries Devanagari, so this fixture has real glyphs: the conjunct of
        // न + म + स + ् + त + े must not come out as six separate `.notdef`s.
        assert!(
            out.glyphs.iter().all(|g| g.glyph_id != 0),
            "every glyph is a real one"
        );
        assert!(
            out.glyphs.len() < "नमस्ते दुनिया".chars().count(),
            "the clusters combined: {} glyphs",
            out.glyphs.len()
        );
        assert_json_snapshot!("devanagari", out);
    });
}

#[test]
fn a_zwj_emoji_sequence_is_one_cluster() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("a 👩‍👩‍👧‍👦 b"),
            &resolved(&style()),
            LayoutBox::unbounded(),
            1.0,
        );
        // The family emoji is 25 bytes of one cluster: every glyph of it points at the same
        // offset in the stored text.
        let family: Vec<u32> = out
            .glyphs
            .iter()
            .filter(|g| g.cluster >= 2 && g.cluster < 27)
            .map(|g| g.cluster)
            .collect();
        assert_ne!(family, Vec::<u32>::new());
        assert!(family.iter().all(|c| *c == 2), "one cluster: {family:?}");
        assert_json_snapshot!("emoji_zwj", out);
    });
}

#[test]
fn a_variable_axis_changes_the_advances() {
    with_fonts(|db| {
        let mut thin = style();
        thin.font = FontSpec {
            family: "Inter".to_owned(),
            weight: 400,
            italic: false,
            axes: vec![FontAxis {
                tag: "wght".to_owned(),
                value: 100.0,
            }],
        };
        let mut heavy = thin.clone();
        heavy.font.axes[0].value = 900.0;
        let text = plain("Variable");
        let light = layout(db, &text, &resolved(&thin), LayoutBox::unbounded(), 1.0);
        let bold = layout(db, &text, &resolved(&heavy), LayoutBox::unbounded(), 1.0);
        assert!(
            bold.bounds.width > light.bounds.width,
            "a heavier axis is wider: {} vs {}",
            bold.bounds.width,
            light.bounds.width
        );
        assert_json_snapshot!("variable_font", (light, bold));
    });
}

#[test]
fn letter_spacing_alignment_and_justification_move_the_glyphs() {
    with_fonts(|db| {
        let mut spaced = style();
        spaced.letter_spacing.set(0.25);
        spaced.align = TextAlign::Center;
        let mut justified = style();
        justified.align = TextAlign::Justify;
        justified.size.set(48.0);
        let text = plain("one two three four five six");
        let out = (
            layout(
                db,
                &text,
                &resolved(&spaced),
                LayoutBox::new(900.0, 300.0),
                1.0,
            ),
            layout(
                db,
                &text,
                &resolved(&justified),
                LayoutBox::new(400.0, 300.0),
                1.0,
            ),
        );
        assert_json_snapshot!("spacing_and_alignment", out);
    });
}

#[test]
fn vertical_alignment_and_paragraphs_stack_the_baselines() {
    with_fonts(|db| {
        let mut style = style();
        style.v_align = VerticalAlign::Middle;
        style.align = TextAlign::Right;
        style.size.set(40.0);
        let out = layout(
            db,
            &plain("first line\nsecond line\n"),
            &resolved(&style),
            LayoutBox::new(500.0, 400.0),
            1.0,
        );
        assert_eq!(out.lines.len(), 3, "a trailing break leaves an empty line");
        assert_json_snapshot!("paragraphs", out);
    });
}

#[test]
fn auto_fit_shrinks_until_the_text_fits() {
    with_fonts(|db| {
        let mut style = style();
        style.auto_fit = AutoFit::Shrink;
        style.size.set(200.0);
        let out = layout(
            db,
            &plain("Auto-fit shrinks this title"),
            &resolved(&style),
            LayoutBox::new(600.0, 200.0),
            1.0,
        );
        assert_eq!(out.fit, Fit::Shrunk);
        assert!(out.fit_passes <= 12, "{} passes", out.fit_passes);
        assert!(out.bounds.width <= 600.0 && out.bounds.height <= 200.0);
        assert_json_snapshot!("auto_fit_shrink", out);
    });
}

#[test]
fn grow_box_keeps_the_size_and_reports_the_bounds() {
    with_fonts(|db| {
        let mut style = style();
        style.auto_fit = AutoFit::GrowBox;
        let out = layout(
            db,
            &plain("Grow the box"),
            &resolved(&style),
            LayoutBox::new(100.0, 50.0),
            1.0,
        );
        assert_eq!(out.fit, Fit::Grown);
        assert!(out.text_box.width >= out.bounds.width);
        assert_json_snapshot!("auto_fit_grow", out);
    });
}

// ----- the properties ----------------------------------------------------------------------------

#[test]
fn the_same_input_lays_out_the_same_way_twice() {
    with_fonts(|db| {
        let text = plain("Hello שלום 日本語 ฉันกิน नमस्ते 👩‍👩‍👧‍👦");
        let once = layout(
            db,
            &text,
            &resolved(&style()),
            LayoutBox::new(400.0, 400.0),
            1.0,
        );
        let twice = layout(
            db,
            &text,
            &resolved(&style()),
            LayoutBox::new(400.0, 400.0),
            1.0,
        );
        assert_eq!(once, twice);
    });
}

#[test]
fn scaling_the_canvas_scales_the_layout() {
    with_fonts(|db| {
        let text = plain("preview equals export");
        let one = layout(
            db,
            &text,
            &resolved(&style()),
            LayoutBox::new(800.0, 200.0),
            1.0,
        );
        let two = layout(
            db,
            &text,
            &resolved(&style()),
            LayoutBox::new(800.0, 200.0),
            2.0,
        );
        assert_eq!(one.lines.len(), two.lines.len(), "the same line breaks");
        assert_eq!(one.glyphs.len(), two.glyphs.len());
        for (a, b) in one.glyphs.iter().zip(&two.glyphs) {
            assert_eq!(a.glyph_id, b.glyph_id);
            assert!((b.x - a.x * 2.0).abs() <= 0.5, "{} vs {}", b.x, a.x * 2.0);
        }
    });
}

#[test]
fn a_glyph_rectangle_covers_the_glyph_and_its_line() {
    with_fonts(|db| {
        let out = layout(
            db,
            &plain("caret and selection"),
            &resolved(&style()),
            LayoutBox::new(600.0, 200.0),
            1.0,
        );
        for (i, glyph) in out.glyphs.iter().enumerate() {
            let rect = out.glyph_rect(i).expect("a glyph has a rectangle");
            let line = &out.lines[glyph.line as usize];
            assert!(rect.x <= glyph.x + glyph.advance.abs());
            assert_eq!(rect.height, line.ascent + line.descent);
            assert!(rect.y <= line.baseline);
        }
    });
}

#[test]
fn every_word_sits_on_its_line_and_points_at_the_stored_text() {
    with_fonts(|db| {
        let text = "the words of a caption";
        let out = layout(
            db,
            &plain(text),
            &resolved(&style()),
            LayoutBox::new(400.0, 400.0),
            1.0,
        );
        assert_ne!(out.words.len(), 0);
        for word in &out.words {
            let slice = &text[word.start as usize..word.end as usize];
            assert!(!slice.trim().is_empty(), "a word is not blank: {slice:?}");
            let line = &out.lines[word.line as usize];
            assert!(word.rect.y + word.rect.height <= line.baseline + line.descent + 0.02);
        }
    });
}

#[test]
fn empty_text_lays_out_to_nothing() {
    with_fonts(|db| {
        let out = layout(
            db,
            &RichText::default(),
            &resolved(&style()),
            LayoutBox::new(100.0, 100.0),
            1.0,
        );
        assert_eq!(out, TextLayout::empty(out.size, 1.0));
    });
}

#[test]
fn text_without_a_font_lays_out_to_nothing_rather_than_panicking() {
    let out = layout(
        &FontDb::new(),
        &plain("no fonts at all"),
        &resolved(&style()),
        LayoutBox::new(100.0, 100.0),
        1.0,
    );
    assert_eq!(out.glyphs.len(), 0);
}

// ----- #405: digits, punctuation and letters in one face and one size --------------------------

/// The committed test font (OFL-1.1): capitals, lining digits and parentheses.
const BEBAS: &[u8] = include_bytes!("fonts/BebasNeue-Regular.ttf");

/// The top of a character's ink in `font`, in em (`None`: the face has no ink for it).
fn ink_top(db: &FontDb, font: FontId, ch: char) -> Option<f64> {
    let data = db.data(font)?;
    let index = db.face(font)?.record.index;
    let face = ttf_parser::Face::parse(&data, index).ok()?;
    let glyph = face.glyph_index(ch)?;
    let top = face.glyph_bounding_box(glyph)?.y_max;
    Some(f64::from(top) / f64::from(face.units_per_em()))
}

/// "(c) CC BY 3.0", the credit line of the dogfood edit, laid out in every built-in style with
/// `db`: one face and one size for every glyph, and a face whose digits stand as tall as its
/// capitals and whose parentheses reach them (not the x-height digits and short parentheses
/// of #405). Returns the family it landed on.
fn credit_line_is_uniform(db: &FontDb) -> String {
    const TEXT: &str = "(c) CC BY 3.0";
    let mut families = Vec::new();
    for named in cutweave_model::text::builtin_styles() {
        let out = layout(
            db,
            &plain(TEXT),
            &LayoutStyle::from_style(&named.style),
            LayoutBox::unbounded(),
            1.0,
        );
        let name = &named.name;
        assert_eq!(out.glyphs.len(), TEXT.chars().count(), "{name}: {out:?}");
        let font = out.glyphs[0].font;
        assert!(
            out.glyphs.iter().all(|g| g.font == font),
            "{name}: the glyphs come from more than one face: {:?}",
            out.fonts
        );
        // One size: every line of the layout is the face's own height at the style's size.
        assert!(out.size > 0.0 && out.lines.len() == 1, "{name}: {out:?}");
        let cap = ["C", "B", "Y"]
            .iter()
            .filter_map(|c| ink_top(db, font, c.chars().next().unwrap_or('C')))
            .fold(0.0f64, f64::max);
        for ch in ['3', '0'] {
            let top = ink_top(db, font, ch).expect("a digit");
            assert!(
                (top - cap).abs() <= 0.05 * cap,
                "{name}: '{ch}' stands {top:.3} em tall against capitals of {cap:.3} em"
            );
        }
        for ch in ['(', ')'] {
            let top = ink_top(db, font, ch).expect("a parenthesis");
            assert!(
                top >= 0.95 * cap,
                "{name}: '{ch}' reaches {top:.3} em, short of capitals of {cap:.3} em"
            );
        }
        families.push(db.face(font).expect("the face").record.family);
    }
    families.dedup();
    assert_eq!(families.len(), 1, "{families:?}");
    families.remove(0)
}

/// #405: digits, punctuation and letters get the same face and the same size in every built-in
/// style. The cause was not shaping: on a machine without the bundled set the styles' family,
/// Inter, fell back to whichever installed face sorts first, which on Windows is Aharoni Bold,
/// whose digits stand at x-height. Three databases: the test font as the only system face
/// beside one that sorts before it; the machine's own fonts alone, as the dogfood engine and
/// the app's recordings ran (skipped where no family of `SYSTEM_SANS` is installed); and the
/// bundled set when it is fetched.
#[test]
fn digits_punctuation_and_letters_share_one_face_and_size_in_every_builtin_style() {
    let mut db = FontDb::new();
    db.add_data(BEBAS.to_vec(), FontSource::System)
        .expect("a font");
    assert_eq!(credit_line_is_uniform(&db), "Bebas Neue");

    let mut system = FontDb::new();
    system.add_system(None);
    let installed = cutweave_text::fonts::SYSTEM_SANS
        .iter()
        .any(|f| system.best_in_family(f, 400, false).is_some());
    if installed {
        let family = credit_line_is_uniform(&system);
        assert!(
            cutweave_text::fonts::SYSTEM_SANS.contains(&family.as_str()),
            "{family}"
        );
    } else {
        eprintln!("no system sans-serif of SYSTEM_SANS installed: skipping the machine's fonts");
    }

    with_fonts(|db| assert_eq!(credit_line_is_uniform(db), "Inter"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(48))]

    /// `auto_fit: shrink` converges in at most 12 passes and the bounds it returns are inside
    /// the box, unless even the smallest size would overflow, which the result says.
    #[test]
    fn auto_fit_converges_and_never_overflows(
        words in prop::collection::vec("[A-Za-z]{1,12}", 1..12),
        width in 60.0f64..1200.0,
        height in 40.0f64..800.0,
        size in 8.0f64..400.0,
        spacing in -0.1f64..0.5,
    ) {
        let Some(db) = bundled() else { return Ok(()) };
        let mut style = style();
        style.auto_fit = AutoFit::Shrink;
        style.size.set(size);
        style.letter_spacing.set(spacing);
        let out = layout(
            &db,
            &plain(&words.join(" ")),
            &resolved(&style),
            LayoutBox::new(width, height),
            1.0,
        );
        prop_assert!(out.fit_passes <= 12, "{} passes", out.fit_passes);
        if out.fit == Fit::Overflows {
            prop_assert!(
                out.size <= 1.0,
                "only the smallest size may overflow, not {}",
                out.size
            );
        } else {
            prop_assert!(
                out.bounds.width <= width,
                "{} wider than {}", out.bounds.width, width
            );
            prop_assert!(
                out.bounds.height <= height,
                "{} higher than {}", out.bounds.height, height
            );
        }
    }

    /// Whatever the text, every glyph belongs to a line that exists and sits inside it, and the
    /// line's glyph range holds it.
    #[test]
    fn every_glyph_belongs_to_a_line_that_holds_it(
        text in "[\\x{0020}-\\x{007e}\\x{0590}-\\x{05ea}\\x{0e01}-\\x{0e3a}\\x{3040}-\\x{30ff}]{0,80}",
        width in 40.0f64..600.0,
    ) {
        let Some(db) = bundled() else { return Ok(()) };
        let out = layout(
            &db,
            &plain(&text),
            &resolved(&style()),
            LayoutBox::new(width, 2000.0),
            1.0,
        );
        for (i, glyph) in out.glyphs.iter().enumerate() {
            let line = out.lines.get(glyph.line as usize);
            prop_assert!(line.is_some(), "glyph {i} names line {}", glyph.line);
            let line = line.unwrap();
            let i = u32::try_from(i).unwrap();
            prop_assert!(i >= line.glyph_start && i < line.glyph_end);
            prop_assert!(glyph.cluster <= u32::try_from(text.len()).unwrap());
        }
        for line in &out.lines {
            prop_assert!(line.width <= out.bounds.width + 0.02);
        }
    }
}
