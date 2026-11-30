// SPDX-License-Identifier: GPL-3.0-or-later
//! The on-disk glyph cache: a trait the atlas reads through, the byte form of one generated
//! glyph, and a directory-backed store.
//!
//! The key is the BLAKE3 hash of `(generator version, font file hash, glyph, weight, em size,
//! range, largest cell)`: anything that changes the pixels changes the key, so a stale file is
//! never read back as a fresh one. A file that fails to parse is a miss.

use std::sync::Arc;

use super::{FallbackReason, GlyphKind, Params};

/// Bumped whenever the generator's output changes for the same input.
pub const GENERATOR_VERSION: u32 = 1;

/// A cache key: a 32-byte hash.
pub type StoreKey = [u8; 32];

/// Where generated glyphs are kept between runs. Implementations must be thread safe: the
/// generation threads call both methods.
pub trait GlyphStore: Send + Sync {
    /// The bytes saved under `key`, if any.
    fn load(&self, key: &StoreKey) -> Option<Vec<u8>>;
    /// Saves `bytes` under `key`. Best effort: a failure only means a later miss.
    fn save(&self, key: &StoreKey, bytes: &[u8]);
}

/// The key of one glyph at one set of parameters.
#[must_use]
pub fn store_key(
    font_hash: &[u8; 32],
    glyph: u16,
    weight: u16,
    params: Params,
    max_cell: u32,
) -> StoreKey {
    let mut h = blake3::Hasher::new();
    h.update(b"cutweave-msdf");
    h.update(&GENERATOR_VERSION.to_le_bytes());
    h.update(font_hash);
    h.update(&glyph.to_le_bytes());
    h.update(&weight.to_le_bytes());
    h.update(&params.em_px.to_le_bytes());
    h.update(&params.range_px.to_le_bytes());
    h.update(&max_cell.to_le_bytes());
    *h.finalize().as_bytes()
}

/// One generated glyph, ready to pack.
#[derive(Clone, Debug, PartialEq)]
pub struct Generated {
    /// What it is.
    pub kind: GlyphKind,
    /// Cell width in texels (0 when there are no pixels).
    pub width: u32,
    /// Cell height in texels.
    pub height: u32,
    /// The cell's rectangle in em, `[left, bottom, right, top]`, y up.
    pub plane: [f32; 4],
    /// The font's advance in em.
    pub advance: f32,
    /// RGBA8 rows top to bottom; empty unless `kind` is `Msdf`.
    pub pixels: Vec<u8>,
}

const MAGIC: u8 = 0xC7;
const HEADER: usize = 30;

fn kind_code(k: GlyphKind) -> u8 {
    match k {
        GlyphKind::Msdf => 0,
        GlyphKind::Empty | GlyphKind::Placeholder => 1,
        GlyphKind::Fallback(FallbackReason::Colour) => 2,
        GlyphKind::Fallback(FallbackReason::Bitmap) => 3,
        GlyphKind::Fallback(FallbackReason::Oversize) => 4,
    }
}

impl Generated {
    /// The byte form kept on disk.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + self.pixels.len());
        out.push(MAGIC);
        out.push(kind_code(self.kind));
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&self.advance.to_le_bytes());
        for v in self.plane {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.pixels);
        out
    }

    /// Reads the byte form back; `None` for anything that is not exactly one glyph.
    #[must_use]
    pub fn decode(b: &[u8]) -> Option<Generated> {
        if b.len() < HEADER || b[0] != MAGIC {
            return None;
        }
        let kind = match b[1] {
            0 => GlyphKind::Msdf,
            1 => GlyphKind::Empty,
            2 => GlyphKind::Fallback(FallbackReason::Colour),
            3 => GlyphKind::Fallback(FallbackReason::Bitmap),
            4 => GlyphKind::Fallback(FallbackReason::Oversize),
            _ => return None,
        };
        let u = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let f = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let (width, height) = (u(2), u(6));
        let pixels = b[HEADER..].to_vec();
        let want = if kind == GlyphKind::Msdf {
            u64::from(width) * u64::from(height) * 4
        } else {
            0
        };
        if pixels.len() as u64 != want {
            return None;
        }
        Some(Generated {
            kind,
            width,
            height,
            advance: f(10),
            plane: [f(14), f(18), f(22), f(26)],
            pixels,
        })
    }
}

/// A store that keeps one file per glyph in a directory (`<dir>/<hash[0..2]>/<hash>.msdf`).
/// Files are written to a temporary name and renamed into place, so a reader never sees half a
/// file. It has no size cap: a glyph file is a few kilobytes, and capping and least-recently-used
/// eviction belong to whichever store the application puts here (WP-3A.04 follow-up).
#[derive(Clone, Debug)]
pub struct DirStore {
    dir: std::path::PathBuf,
}

impl DirStore {
    /// A store under `dir` (created on first save).
    #[must_use]
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Arc<DirStore> {
        Arc::new(DirStore { dir: dir.into() })
    }

    fn path(&self, key: &StoreKey) -> std::path::PathBuf {
        use std::fmt::Write as _;
        let mut hex = String::with_capacity(64);
        for b in key {
            let _ = write!(hex, "{b:02x}");
        }
        self.dir.join(&hex[..2]).join(format!("{hex}.msdf"))
    }
}

impl GlyphStore for DirStore {
    fn load(&self, key: &StoreKey) -> Option<Vec<u8>> {
        std::fs::read(self.path(key)).ok()
    }

    fn save(&self, key: &StoreKey, bytes: &[u8]) {
        let path = self.path(key);
        let Some(parent) = path.parent() else { return };
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}
