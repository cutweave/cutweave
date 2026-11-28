// SPDX-License-Identifier: GPL-3.0-or-later
//! Placement: shaped clusters (font units) become lines of positioned glyphs at one size.
//!
//! Every length is quantised to 1/64 px the moment it leaves the font ([`q`]), so the sums that
//! follow are exact in `f64` and the order they are added in cannot change a coordinate. Lines
//! are filled greedily from the break opportunities of [`breaks`](super::breaks), reordered for
//! display with the Unicode bidirectional algorithm's rule L2, then aligned.

use cutweave_model::text::{TextAlign, VerticalAlign};

use super::flatten::Flat;
use super::shape::{Shaped, ShapedCluster};
use super::types::{
    Fit, GlyphPos, LayoutBox, LayoutLine, LayoutStyle, LayoutWord, Rect, TextLayout,
};

/// Rounds to 1/64 px: the quantum every length in a layout is a multiple of.
#[must_use]
pub(super) fn q(v: f64) -> f64 {
    (v * 64.0).round() / 64.0
}

/// The box's side in output pixels, rounded **down** to 1/64 px. A limit is never rounded up,
/// so text that fits the quantised box fits the box the caller asked for.
#[must_use]
pub(super) fn q_limit(v: f64) -> f64 {
    (v * 64.0).floor() / 64.0
}

/// A count as a number. Counts here are line, word and glyph counts, far below 2^53.
fn count(n: usize) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

/// The text ready to be placed at any size: shaped once, segmented once.
#[derive(Clone, Debug, Default)]
pub(super) struct Prepared {
    /// The shaped clusters and the faces.
    pub shaped: Shaped,
    /// Per paragraph, the byte offsets of [`Flat::text`] a line may break at.
    pub breaks: Vec<Vec<u32>>,
    /// Per cluster, the word it belongs to, or `u32::MAX`.
    pub cluster_word: Vec<u32>,
    /// Per word, its byte range in [`Flat::text`].
    pub word_ranges: Vec<(u32, u32)>,
}

/// One line as the filling step found it.
struct Line {
    start: u32,
    end: u32,
    width: f64,
    ascent: f64,
    descent: f64,
    rtl: bool,
}

/// The scale factors of one size: output pixels per font unit, per face.
struct Scales {
    /// Output pixels per font unit, one per face slot.
    per_unit: Vec<f64>,
    /// Ascent of each face, in output pixels.
    ascent: Vec<f64>,
    /// Descent of each face, in output pixels.
    descent: Vec<f64>,
    /// Extra space after every cluster.
    letter_spacing: f64,
    /// Distance between baselines.
    line_height: f64,
}

impl Scales {
    fn new(shaped: &Shaped, style: &LayoutStyle, size: f64) -> Scales {
        let mut per_unit = Vec::with_capacity(shaped.fonts.len());
        let mut ascent = Vec::with_capacity(shaped.fonts.len());
        let mut descent = Vec::with_capacity(shaped.fonts.len());
        for slot in &shaped.fonts {
            let f = size / slot.upem;
            per_unit.push(f);
            ascent.push(q(slot.ascent.abs() * f));
            descent.push(q(slot.descent.abs() * f));
        }
        Scales {
            per_unit,
            ascent,
            descent,
            letter_spacing: q(style.letter_spacing * size),
            line_height: q(style.line_height * size),
        }
    }

    /// The advance of one cluster, letter spacing included.
    fn advance(&self, cluster: &ShapedCluster) -> f64 {
        let f = self
            .per_unit
            .get(cluster.slot as usize)
            .copied()
            .unwrap_or(0.0);
        q(f64::from(cluster.advance) * f) + self.letter_spacing
    }
}

/// Fills one paragraph into lines, breaking only where `allowed` says and never leaving a line
/// empty (a cluster wider than the box gets a line of its own).
fn fill(
    clusters: &[ShapedCluster],
    range: (u32, u32),
    scales: &Scales,
    allowed: &[u32],
    limit: Option<f64>,
) -> Vec<(u32, u32)> {
    let (first, last) = range;
    if first >= last {
        return vec![(first, first)];
    }
    let mut out = Vec::new();
    let mut i = first;
    while i < last {
        let mut width = 0.0;
        let mut ink = 0.0;
        let mut best: Option<u32> = None;
        let mut j = i;
        while j < last {
            let cluster = &clusters[j as usize];
            let next = width + scales.advance(cluster);
            let next_ink = if cluster.whitespace { ink } else { next };
            if let Some(limit) = limit
                && next_ink > limit
                && j > i
            {
                break;
            }
            width = next;
            ink = next_ink;
            j += 1;
            if allowed
                .binary_search(&clusters[(j - 1) as usize].end)
                .is_ok()
            {
                best = Some(j);
            }
        }
        let end = if j >= last {
            last
        } else {
            best.filter(|b| *b > i && *b <= j).unwrap_or(j)
        };
        out.push((i, end));
        i = end;
    }
    out
}

/// The ink width of a cluster range (trailing whitespace left out) and its vertical metrics.
fn measure(
    clusters: &[ShapedCluster],
    range: (u32, u32),
    scales: &Scales,
    fallback: usize,
) -> Line {
    let mut width = 0.0;
    let mut ink = 0.0;
    let mut ascent: f64 = 0.0;
    let mut descent: f64 = 0.0;
    let mut rtl = None;
    for i in range.0..range.1 {
        let cluster = &clusters[i as usize];
        width += scales.advance(cluster);
        if !cluster.whitespace {
            ink = width;
        }
        let slot = cluster.slot as usize;
        ascent = ascent.max(scales.ascent.get(slot).copied().unwrap_or(0.0));
        descent = descent.max(scales.descent.get(slot).copied().unwrap_or(0.0));
        if rtl.is_none() {
            rtl = Some(cluster.level % 2 == 1);
        }
    }
    if range.0 >= range.1 {
        ascent = scales.ascent.get(fallback).copied().unwrap_or(0.0);
        descent = scales.descent.get(fallback).copied().unwrap_or(0.0);
    }
    Line {
        start: range.0,
        end: range.1,
        width: ink,
        ascent,
        descent,
        rtl: rtl.unwrap_or(false),
    }
}

/// Rule L2 of the bidirectional algorithm: from the highest level down to the lowest odd one,
/// reverse every stretch of clusters at or above that level. The result is display order.
fn reorder(clusters: &[ShapedCluster], range: (u32, u32)) -> Vec<u32> {
    let mut order: Vec<u32> = (range.0..range.1).collect();
    let levels: Vec<u8> = order.iter().map(|i| clusters[*i as usize].level).collect();
    let Some(&max) = levels.iter().max() else {
        return order;
    };
    let min_odd = levels
        .iter()
        .copied()
        .filter(|l| l % 2 == 1)
        .min()
        .unwrap_or(max.saturating_add(1));
    let mut level = max;
    while level >= min_odd && level > 0 {
        let mut i = 0;
        while i < levels.len() {
            if levels[i] < level {
                i += 1;
                continue;
            }
            let mut j = i;
            while j < levels.len() && levels[j] >= level {
                j += 1;
            }
            order[i..j].reverse();
            i = j;
        }
        level -= 1;
    }
    order
}

/// The left edge of a line, and the extra space to spread between its words when justifying.
fn align(style: &LayoutStyle, line: &Line, avail: f64, is_last: bool) -> (f64, f64) {
    let slack = avail - line.width;
    match style.align {
        TextAlign::Left => (0.0, 0.0),
        TextAlign::Right => (slack, 0.0),
        TextAlign::Center => (q(slack / 2.0), 0.0),
        TextAlign::Justify if is_last || slack <= 0.0 => (0.0, 0.0),
        TextAlign::Justify => (0.0, slack),
    }
}

/// Where the first baseline sits: the block is `lines * line_height` high and `v_align` puts it
/// in the box, then half-leading puts the baseline inside its own line.
fn block_top(style: &LayoutStyle, lines: usize, scales: &Scales, height: Option<f64>) -> f64 {
    let block = scales.line_height * count(lines);
    match (height, style.v_align) {
        (Some(h), VerticalAlign::Middle) => q((h - block) / 2.0),
        (Some(h), VerticalAlign::Bottom) => h - block,
        _ => 0.0,
    }
}

/// Everything one line's glyphs need.
struct Placing<'a> {
    clusters: &'a [ShapedCluster],
    scales: &'a Scales,
    prepared: &'a Prepared,
    flat: &'a Flat,
    plain_len: u32,
}

/// Where one line goes: its index, left edge, baseline and the space to spread when justifying.
struct Spot {
    index: u32,
    x0: f64,
    slack: f64,
    baseline: f64,
}

/// Places one line's glyphs and words; returns the line record.
fn place_line(
    p: &Placing<'_>,
    line: &Line,
    spot: &Spot,
    glyphs: &mut Vec<GlyphPos>,
    words: &mut Vec<LayoutWord>,
) -> LayoutLine {
    let Spot {
        index,
        x0,
        slack,
        baseline,
    } = *spot;
    let glyph_start = u32::try_from(glyphs.len()).unwrap_or(u32::MAX);
    let word_start = u32::try_from(words.len()).unwrap_or(u32::MAX);
    let order = reorder(p.clusters, (line.start, line.end));
    let gaps = order
        .iter()
        .filter(|i| p.clusters[**i as usize].whitespace)
        .count();
    let share = if gaps > 0 {
        q(slack / count(gaps))
    } else {
        0.0
    };
    let mut pen = x0;
    for i in &order {
        let cluster = &p.clusters[*i as usize];
        let mut inner = pen;
        for g in &cluster.glyphs {
            let f = p
                .scales
                .per_unit
                .get(cluster.slot as usize)
                .copied()
                .unwrap_or(0.0);
            let advance = q(f64::from(g.advance) * f);
            glyphs.push(GlyphPos {
                glyph_id: g.id,
                font: p.prepared.shaped.fonts[cluster.slot as usize].id,
                cluster: cluster.source,
                x: inner + q(f64::from(g.x) * f),
                y: baseline + q(f64::from(g.y) * f),
                advance,
                line: index,
                word: p
                    .prepared
                    .cluster_word
                    .get(*i as usize)
                    .copied()
                    .unwrap_or(u32::MAX),
                run: cluster.run,
                rtl: cluster.level % 2 == 1,
            });
            inner += advance;
        }
        pen += p.scales.advance(cluster) + if cluster.whitespace { share } else { 0.0 };
    }
    let glyph_end = u32::try_from(glyphs.len()).unwrap_or(u32::MAX);
    collect_words(p, line, index, glyphs, glyph_start, words);
    LayoutLine {
        index,
        start: p.flat.source_of(
            p.clusters.get(line.start as usize).map_or(0, |c| c.start),
            p.plain_len,
        ),
        end: p.flat.source_of(
            line.end
                .checked_sub(1)
                .and_then(|i| p.clusters.get(i as usize))
                .map_or(0, |c| c.end),
            p.plain_len,
        ),
        x: x0,
        baseline,
        width: line.width,
        ascent: line.ascent,
        descent: line.descent,
        height: p.scales.line_height,
        glyph_start,
        glyph_end,
        word_start,
        word_end: u32::try_from(words.len()).unwrap_or(u32::MAX),
        rtl: line.rtl,
    }
}

/// One [`LayoutWord`] per word that has glyphs on this line, in logical order.
fn collect_words(
    p: &Placing<'_>,
    line: &Line,
    index: u32,
    glyphs: &[GlyphPos],
    glyph_start: u32,
    words: &mut Vec<LayoutWord>,
) {
    let mut seen: Vec<u32> = Vec::new();
    for i in line.start..line.end {
        let word = p
            .prepared
            .cluster_word
            .get(i as usize)
            .copied()
            .unwrap_or(u32::MAX);
        if word != u32::MAX && !seen.contains(&word) {
            seen.push(word);
        }
    }
    for word in seen {
        let mut rect = Rect::default();
        let mut lo = u32::MAX;
        let mut hi = 0u32;
        for (n, g) in glyphs.iter().enumerate().skip(glyph_start as usize) {
            if g.word != word {
                continue;
            }
            let n = u32::try_from(n).unwrap_or(u32::MAX);
            lo = lo.min(n);
            hi = hi.max(n + 1);
            rect = rect.union(Rect {
                x: g.x.min(g.x + g.advance),
                y: g.y - line.ascent,
                width: g.advance.abs(),
                height: line.ascent + line.descent,
            });
        }
        let (start, end) = p.prepared.word_ranges[word as usize];
        words.push(LayoutWord {
            index: u32::try_from(words.len()).unwrap_or(u32::MAX),
            line: index,
            start: p.flat.source_of(start, p.plain_len),
            end: p.flat.source_of(end, p.plain_len),
            rect,
            glyph_start: lo.min(hi),
            glyph_end: hi,
        });
    }
}

/// Lays the prepared text out at `size` output pixels. `fit` and `fit_passes` are filled in by
/// the auto-fit search.
pub(super) fn place(
    prepared: &Prepared,
    flat: &Flat,
    style: &LayoutStyle,
    text_box: LayoutBox,
    scale: f64,
    size: f64,
    plain_len: u32,
) -> TextLayout {
    let scales = Scales::new(&prepared.shaped, style, size);
    let limit = text_box.width.map(|w| q_limit(w * scale));
    let clusters = &prepared.shaped.clusters;
    let mut raw: Vec<Line> = Vec::new();
    for (p, range) in prepared.shaped.paragraphs.iter().enumerate() {
        let allowed = prepared.breaks.get(p).map_or(&[][..], Vec::as_slice);
        for span in fill(clusters, *range, &scales, allowed, limit) {
            let mut line = measure(clusters, span, &scales, 0);
            if range.0 >= range.1 || line.end == line.start {
                line.rtl = prepared
                    .shaped
                    .paragraph_rtl
                    .get(p)
                    .copied()
                    .unwrap_or(false);
            }
            raw.push(line);
        }
    }
    let content = raw.iter().fold(0.0f64, |m, l| m.max(l.width));
    let avail = limit.unwrap_or(content);
    let height = text_box.height.map(|h| q_limit(h * scale));
    let top = block_top(style, raw.len(), &scales, height);
    let placing = Placing {
        clusters,
        scales: &scales,
        prepared,
        flat,
        plain_len,
    };
    let mut glyphs = Vec::new();
    let mut words = Vec::new();
    let mut lines = Vec::new();
    for (n, line) in raw.iter().enumerate() {
        let is_last = n + 1 == raw.len();
        let (x0, slack) = align(style, line, avail, is_last);
        let half = q((scales.line_height - (line.ascent + line.descent)) / 2.0);
        let spot = Spot {
            index: u32::try_from(n).unwrap_or(u32::MAX),
            x0,
            slack,
            baseline: top + scales.line_height * count(n) + half + line.ascent,
        };
        lines.push(place_line(&placing, line, &spot, &mut glyphs, &mut words));
    }
    let bounds = Rect {
        x: lines.iter().map(|l| l.x).fold(f64::INFINITY, f64::min),
        y: top,
        width: content,
        height: scales.line_height * count(raw.len()),
    };
    TextLayout {
        size,
        scale,
        fit: Fit::AsAsked,
        fit_passes: 1,
        lines,
        glyphs,
        words,
        bounds: if raw.is_empty() {
            Rect::default()
        } else {
            bounds
        },
        text_box: Rect {
            x: 0.0,
            y: 0.0,
            width: avail.max(bounds.width),
            height: height.unwrap_or(bounds.height),
        },
        fonts: prepared.shaped.uses.clone(),
    }
}
