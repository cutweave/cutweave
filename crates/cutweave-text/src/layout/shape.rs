// SPDX-License-Identifier: GPL-3.0-or-later
//! Shaping: the flattened text becomes glyph clusters in **font units**, once, independently of
//! the font size. Scaling, line breaking and placement happen afterwards, so the auto-fit search
//! re-measures without re-shaping (and the layout of one size is exactly the layout of another
//! scaled, which is what makes a snapshot stable).
//!
//! The work per paragraph: the bidi levels (UAX #9, `unicode-bidi`), itemisation into stretches
//! of one run, one level and one script, cluster parsing and font fallback per cluster
//! (`swash::text::cluster`, which keeps a ZWJ emoji sequence in one cluster), then shaping with
//! `swash::shape` (complex scripts, marks, ligatures, variable-font axes).

use std::collections::BTreeMap;
use std::sync::Arc;

use cutweave_model::text::{FontSpec, RichText, RunStyle, TextDirection};
use swash::text::cluster::{CharCluster, Parser, Status, Token};
use swash::text::{Codepoint as _, Script};
use swash::{FontRef, Setting, shape::ShapeContext};
use unicode_bidi::{BidiInfo, Level};

use super::flatten::{Flat, FlatChar};
use super::types::{FontUse, LayoutStyle};
use crate::fonts::{FontDb, FontId, Script as FallbackScript};

/// One shaped glyph, in font units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShapedGlyph {
    /// The glyph in its face.
    pub id: u16,
    /// Horizontal offset from the pen.
    pub x: f32,
    /// Vertical offset from the baseline (down is positive in layout space, so this is negated
    /// from the shaper's y, which points up).
    pub y: f32,
    /// Its advance.
    pub advance: f32,
}

/// One shaped cluster: the smallest thing a line break, a caret or an animator can address.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ShapedCluster {
    /// Byte offset of the cluster in the flattened text.
    pub start: u32,
    /// One past its last byte there.
    pub end: u32,
    /// Byte offset of the first character it came from, in the stored plain text.
    pub source: u32,
    /// The face it was shaped with: an index into [`Shaped::fonts`].
    pub slot: u32,
    /// Its bidi level.
    pub level: u8,
    /// The run of the [`RichText`] it came from.
    pub run: u32,
    /// Sum of its glyph advances, in font units.
    pub advance: f32,
    /// Its glyphs, in logical order.
    pub glyphs: Vec<ShapedGlyph>,
    /// Whether it is whitespace (it is dropped at the end of a wrapped line).
    pub whitespace: bool,
}

/// A face as the shaper used it: one entry per (face, variation setting) pair.
#[derive(Clone, Debug)]
pub(super) struct FontSlot {
    /// Which face.
    pub id: FontId,
    /// Design units per em.
    pub upem: f64,
    /// The face's ascent, in font units.
    pub ascent: f64,
    /// Its descent (positive downwards), in font units.
    pub descent: f64,
}

/// Everything the placement step needs.
#[derive(Clone, Debug, Default)]
pub(super) struct Shaped {
    /// The clusters, in logical order, paragraph after paragraph.
    pub clusters: Vec<ShapedCluster>,
    /// Byte ranges of [`Flat::paragraphs`] as cluster index ranges.
    pub paragraphs: Vec<(u32, u32)>,
    /// The base direction each paragraph resolved to.
    pub paragraph_rtl: Vec<bool>,
    /// The faces used, in the order they were first needed.
    pub fonts: Vec<FontSlot>,
    /// The same faces as the result reports them.
    pub uses: Vec<FontUse>,
}

/// The fallback chain of a `swash` script.
fn fallback_script(script: Script) -> FallbackScript {
    match script {
        Script::Cyrillic => FallbackScript::Cyrillic,
        Script::Greek => FallbackScript::Greek,
        Script::Han | Script::Hiragana | Script::Katakana | Script::Hangul | Script::Bopomofo => {
            FallbackScript::Cjk
        }
        Script::Arabic | Script::Hebrew | Script::Syriac | Script::Thaana => FallbackScript::Arabic,
        Script::Devanagari
        | Script::Bengali
        | Script::Gujarati
        | Script::Gurmukhi
        | Script::Kannada
        | Script::Malayalam
        | Script::Oriya
        | Script::Tamil
        | Script::Telugu => FallbackScript::Devanagari,
        Script::Thai | Script::Lao | Script::Khmer | Script::Myanmar => FallbackScript::Thai,
        _ => FallbackScript::Latin,
    }
}

/// The font a run asks for.
fn run_font<'a>(run: Option<&'a RunStyle>, style: &'a LayoutStyle) -> &'a FontSpec {
    run.and_then(|r| r.font.as_ref()).unwrap_or(&style.font)
}

/// The variation settings for a face: the axes the style names, plus `wght` from the requested
/// weight when the style does not set it (a variable face covers a weight range, so this is how
/// a weight becomes a design).
fn variations(spec: &FontSpec) -> Vec<Setting<f32>> {
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a variation axis value is an f32 in the font"
    )]
    let narrow = |v: f64| v as f32;
    let mut out: Vec<Setting<f32>> = spec
        .axes
        .iter()
        .filter(|a| a.tag.len() == 4)
        .map(|a| Setting {
            tag: swash::tag_from_str_lossy(&a.tag),
            value: narrow(a.value),
        })
        .collect();
    let wght = swash::tag_from_bytes(b"wght");
    if !out.iter().any(|s| s.tag == wght) {
        out.push(Setting {
            tag: wght,
            value: f32::from(spec.weight),
        });
    }
    out.sort_by_key(|s| s.tag);
    out
}

/// A face plus the variation setting it is used with.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct SlotKey {
    font: FontId,
    coords: Vec<i16>,
}

/// Loads faces, keeps their bytes alive and numbers the (face, variation) pairs.
struct Faces<'a> {
    db: &'a FontDb,
    data: BTreeMap<FontId, Arc<Vec<u8>>>,
    slots: BTreeMap<SlotKey, u32>,
    out: Shaped,
}

impl<'a> Faces<'a> {
    fn new(db: &'a FontDb) -> Faces<'a> {
        Faces {
            db,
            data: BTreeMap::new(),
            slots: BTreeMap::new(),
            out: Shaped::default(),
        }
    }

    /// The face's bytes, read once.
    fn bytes(&mut self, id: FontId) -> Option<&Arc<Vec<u8>>> {
        if !self.data.contains_key(&id) {
            self.data.insert(id, self.db.data(id)?);
        }
        self.data.get(&id)
    }

    /// A `swash` view of the face.
    fn font_ref(&self, id: FontId) -> Option<FontRef<'_>> {
        let data = self.data.get(&id)?;
        let index = self.db.face(id).map_or(0, |f| f.record.index);
        FontRef::from_index(data.as_slice(), index as usize)
    }

    /// The normalized variation coordinates of `spec` on face `id`.
    fn coords(&self, id: FontId, spec: &FontSpec) -> Vec<i16> {
        let Some(font) = self.font_ref(id) else {
            return Vec::new();
        };
        font.variations()
            .normalized_coords(variations(spec))
            .collect()
    }

    /// The slot number of a (face, variation) pair, loading its metrics the first time.
    fn slot(&mut self, id: FontId, coords: Vec<i16>, requested: &str) -> Option<u32> {
        let key = SlotKey { font: id, coords };
        if let Some(n) = self.slots.get(&key) {
            return Some(*n);
        }
        let font = self.font_ref(id)?;
        // Unscaled metrics are in font units; the proxy takes the variation coordinates without
        // tying them to the face's lifetime.
        let varied =
            swash::proxy::MetricsProxy::from_font(&font).materialize_metrics(&font, &key.coords);
        let upem = f64::from(varied.units_per_em.max(1));
        let family = self
            .db
            .face(id)
            .map_or_else(String::new, |f| f.record.family);
        let n = u32::try_from(self.out.fonts.len()).ok()?;
        self.out.fonts.push(FontSlot {
            upem,
            ascent: f64::from(varied.ascent),
            descent: f64::from(varied.descent),
            id,
        });
        self.out.uses.push(FontUse {
            font: id,
            requested: (!family.eq_ignore_ascii_case(requested)).then(|| requested.to_owned()),
            family,
        });
        self.slots.insert(key, n);
        Some(n)
    }
}

/// The faces to try for a run and a script, in order: the face the run asks for, then the
/// script's documented chain, then the emoji chain, then Latin's. The first face that covers a
/// cluster shapes it.
fn candidates(db: &FontDb, spec: &FontSpec, script: Script) -> Vec<FontId> {
    let mut out = Vec::new();
    if let Some(r) = db.resolve_detailed(&spec.family, spec.weight, spec.italic) {
        out.push(r.id);
    }
    for script in [
        fallback_script(script),
        FallbackScript::Emoji,
        FallbackScript::Latin,
    ] {
        for id in db.fallback_chain(script) {
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

/// A stretch of one run, one bidi level and one script.
struct Item {
    chars: (usize, usize),
    level: u8,
    script: Script,
    run: u32,
}

/// Splits a paragraph's characters into items. A character whose script is common, inherited or
/// unknown continues the item before it, so `"abc, 123"` stays one item.
fn items(chars: &[FlatChar], levels: &[Level], base: u32) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for (i, c) in chars.iter().enumerate() {
        let level = levels
            .get((c.offset - base) as usize)
            .map_or(0, Level::number);
        let script = c.ch.properties().script();
        let real = script.is_real();
        match out.last_mut() {
            Some(last)
                if last.level == level
                    && last.run == c.run
                    && (!real || last.script == script || !last.script.is_real()) =>
            {
                if real && !last.script.is_real() {
                    last.script = script;
                }
                last.chars.1 = i + 1;
            }
            _ => out.push(Item {
                chars: (i, i + 1),
                level,
                script,
                run: c.run,
            }),
        }
    }
    for item in &mut out {
        if !item.script.is_real() {
            item.script = Script::Latin;
        }
    }
    out
}

/// The tokens of an item, carrying the index of each character in `chars` as user data so the
/// shaped clusters can be mapped back to the stored text.
fn tokens(chars: &[FlatChar], first: usize) -> Vec<Token> {
    chars
        .iter()
        .enumerate()
        .map(|(i, c)| Token {
            ch: c.ch,
            offset: c.offset,
            len: u8::try_from(c.ch.len_utf8()).unwrap_or(1),
            info: c.ch.properties().into(),
            data: u32::try_from(first + i).unwrap_or(u32::MAX),
        })
        .collect()
}

/// Maps `cluster` with face `id` and says how well it fits; `None` when the face cannot be read.
fn map_with(cluster: &mut CharCluster, faces: &mut Faces<'_>, id: FontId) -> Option<Status> {
    // Read the file only when a face is actually tried, so a Latin line never touches the
    // fallback chain's files.
    faces.bytes(id)?;
    let font = faces.font_ref(id)?;
    let charmap = font.charmap();
    Some(cluster.map(|ch| charmap.map(ch)))
}

/// Picks the face that covers `cluster` best and leaves the cluster mapped with it.
fn choose(cluster: &mut CharCluster, faces: &mut Faces<'_>, chain: &[FontId]) -> Option<FontId> {
    let mut best = None;
    for id in chain {
        match map_with(cluster, faces, *id) {
            Some(Status::Complete) => return Some(*id),
            Some(Status::Keep) => best = Some(*id),
            Some(Status::Discard) | None => {}
        }
    }
    if let Some(id) = best {
        map_with(cluster, faces, id);
    }
    best.or_else(|| chain.first().copied())
}

/// The clusters of one item, with the face chosen for each.
fn parse_item(
    faces: &mut Faces<'_>,
    chars: &[FlatChar],
    item: &Item,
    chain: &[FontId],
) -> Vec<(CharCluster, FontId)> {
    let slice = &chars[item.chars.0..item.chars.1];
    let mut parser = Parser::new(item.script, tokens(slice, item.chars.0).into_iter());
    let mut cluster = CharCluster::new();
    let mut out = Vec::new();
    while parser.next(&mut cluster) {
        if let Some(id) = choose(&mut cluster, faces, chain) {
            out.push((cluster, id));
        }
    }
    out
}

/// Shapes one stretch of clusters that share a face.
fn shape_span(
    ctx: &mut ShapeContext,
    faces: &mut Faces<'_>,
    span: &[(CharCluster, FontId)],
    item: &Item,
    spec: &FontSpec,
    chars: &[FlatChar],
    out: &mut Vec<ShapedCluster>,
) {
    let Some((_, id)) = span.first() else { return };
    let id = *id;
    let coords = faces.coords(id, spec);
    let Some(slot) = faces.slot(id, coords.clone(), &spec.family) else {
        return;
    };
    let Some(font) = faces.font_ref(id) else {
        return;
    };
    let rtl = item.level % 2 == 1;
    let mut shaper = ctx
        .builder(font)
        .script(item.script)
        .direction(if rtl {
            swash::shape::Direction::RightToLeft
        } else {
            swash::shape::Direction::LeftToRight
        })
        .normalized_coords(coords.iter().copied())
        .build();
    for (cluster, _) in span {
        shaper.add_cluster(cluster);
    }
    shaper.shape_with(|cluster| {
        out.push(shaped_cluster(cluster, item, slot, chars));
    });
}

/// One `swash` glyph cluster as a [`ShapedCluster`].
fn shaped_cluster(
    cluster: &swash::shape::cluster::GlyphCluster<'_>,
    item: &Item,
    slot: u32,
    chars: &[FlatChar],
) -> ShapedCluster {
    let glyphs: Vec<ShapedGlyph> = cluster
        .glyphs
        .iter()
        .map(|g| ShapedGlyph {
            id: g.id,
            x: g.x,
            y: -g.y,
            advance: g.advance,
        })
        .collect();
    let advance = glyphs.iter().map(|g| g.advance).sum();
    let source = chars
        .get(cluster.data as usize)
        .map_or(cluster.source.start, |c| c.source);
    ShapedCluster {
        start: cluster.source.start,
        end: cluster.source.end,
        source,
        slot,
        level: item.level,
        run: item.run,
        advance,
        glyphs,
        whitespace: cluster.info.is_whitespace(),
    }
}

/// Shapes every paragraph of `flat`. The result is in logical order and in font units.
pub(super) fn shape(db: &FontDb, flat: &Flat, rich: &RichText, style: &LayoutStyle) -> Shaped {
    let mut faces = Faces::new(db);
    let mut ctx = ShapeContext::new();
    // Slot 0 is the face the item asks for, whether or not any cluster lands on it: an empty
    // line still has that face's height.
    if let Some(r) = db.resolve_detailed(&style.font.family, style.font.weight, style.font.italic) {
        faces.bytes(r.id);
        let coords = faces.coords(r.id, &style.font);
        faces.slot(r.id, coords, &style.font.family);
    }
    let base = match style.direction {
        TextDirection::Auto => None,
        TextDirection::Ltr => Some(Level::ltr()),
        TextDirection::Rtl => Some(Level::rtl()),
    };
    for &(start, end) in &flat.paragraphs {
        let text = &flat.text[start as usize..end as usize];
        let bidi = BidiInfo::new(text, base);
        let rtl = bidi.paragraphs.first().is_some_and(|p| p.level.is_rtl());
        let chars: Vec<FlatChar> = flat
            .chars
            .iter()
            .copied()
            .filter(|c| c.offset >= start && c.offset < end)
            .collect();
        let first = u32::try_from(faces.out.clusters.len()).unwrap_or(u32::MAX);
        shape_paragraph(
            &mut ctx,
            &mut faces,
            &chars,
            &bidi.levels,
            start,
            rich,
            style,
        );
        let last = u32::try_from(faces.out.clusters.len()).unwrap_or(u32::MAX);
        faces.out.paragraphs.push((first, last));
        faces.out.paragraph_rtl.push(rtl);
    }
    faces.out
}

/// Shapes the items of one paragraph.
fn shape_paragraph(
    ctx: &mut ShapeContext,
    faces: &mut Faces<'_>,
    chars: &[FlatChar],
    levels: &[Level],
    base: u32,
    rich: &RichText,
    style: &LayoutStyle,
) {
    for item in items(chars, levels, base) {
        let run = rich
            .runs
            .get(item.run as usize)
            .and_then(|r| r.style.as_ref());
        let spec = run_font(run, style).clone();
        let chain = candidates(faces.db, &spec, item.script);
        let clusters = parse_item(faces, chars, &item, &chain);
        let mut out = Vec::new();
        for span in clusters.chunk_by(|a, b| a.1 == b.1) {
            shape_span(ctx, faces, span, &item, &spec, chars, &mut out);
        }
        faces.out.clusters.append(&mut out);
    }
}
