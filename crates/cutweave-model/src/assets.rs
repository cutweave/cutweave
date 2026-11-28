// SPDX-License-Identifier: GPL-3.0-or-later
//! Project assets other than media (arch §4: `assets: { fonts, luts, packs }`): today the
//! project's font files (WP-3A.02).
//!
//! A font asset is a font file the project carries: a text style can name its family and the
//! project still renders on a machine that does not have it. The file is identified by its
//! content hash (BLAKE3 of the bytes, lower-case hex), which is also its key, so importing the
//! same file twice is one asset and the key never needs an ID generator. `path_rel` is
//! relative to the project folder (`fonts/<hash>.<ext>` after `font.import` copied it there);
//! `path_abs` is where the file was last found. Collecting or archiving a project copies the
//! `fonts/` folder with it. A font that cannot be found when the project opens is not an
//! error: the text falls back to another face and a warning says so.
//!
//! Like `collections`, the whole `assets` object is left out of the file while it is empty, so
//! documents without project fonts are unchanged (R37: it joined the unreleased schema v3).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Most font files a project may carry.
pub const MAX_FONT_ASSETS: usize = 256;
/// Length of a font content hash: BLAKE3, 32 bytes as hex.
pub const FONT_HASH_LEN: usize = 64;

/// Slant of a font file.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum FontStyleKind {
    /// Upright.
    Normal,
    /// A true italic.
    Italic,
    /// A slanted upright.
    Oblique,
}

/// What a font file's licence lets a video editor do with it (OS/2 `fsType`).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, specta::Type,
)]
#[serde(rename_all = "snake_case")]
pub enum FontEmbedding {
    /// No restrictions.
    Installable,
    /// Documents may embed it and be edited.
    Editable,
    /// Preview and print only.
    PreviewAndPrint,
    /// The licence forbids embedding.
    Restricted,
    /// The font states nothing.
    Unspecified,
}

/// A font file of the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema, specta::Type)]
pub struct FontAsset {
    /// Content hash of the file: BLAKE3, 64 lower-case hex digits (also its key in
    /// `Assets::fonts`).
    pub hash: String,
    /// Family name, 1 to 255 characters without control characters.
    pub family: String,
    /// Slant of the first face of the file.
    pub style: FontStyleKind,
    /// Weight of the first face (1 to 1000); a variable font covers `weight_min..=weight_max`.
    pub weight: u16,
    /// Lowest weight the file covers.
    pub weight_min: u16,
    /// Highest weight the file covers.
    pub weight_max: u16,
    /// The file has variation axes.
    pub variable: bool,
    /// The file name it was imported from.
    pub file_name: String,
    /// Size of the file in bytes, at least 1 (a font file is far smaller than 4 GB).
    pub size: u32,
    /// Where the file was last found (absolute).
    pub path_abs: Option<String>,
    /// Path relative to the project folder, used when the project is moved or collected.
    pub path_rel: Option<String>,
    /// SPDX id of the licence when it is one we recognise (`OFL-1.1`, `Apache-2.0`).
    pub license: Option<String>,
    /// What the file's embedding flags say.
    pub embedding: FontEmbedding,
}

impl FontAsset {
    /// What is wrong with this asset, if anything (the checks of `Project::validate`).
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        if !is_font_hash(&self.hash) {
            return Some("hash must be 64 lower-case hex digits".into());
        }
        let family = self.family.trim();
        if family.is_empty()
            || self.family.chars().count() > 255
            || self.family.chars().any(char::is_control)
        {
            return Some("family must be 1 to 255 characters without control characters".into());
        }
        if !(1..=1000).contains(&self.weight)
            || self.weight_min < 1
            || self.weight_max > 1000
            || self.weight_min > self.weight
            || self.weight > self.weight_max
        {
            return Some(
                "weights must be within 1 to 1000 with weight_min <= weight <= weight_max".into(),
            );
        }
        if self.size == 0 {
            return Some("size must be at least 1".into());
        }
        if self.file_name.is_empty() || self.file_name.chars().any(char::is_control) {
            return Some("file_name must be non-empty without control characters".into());
        }
        if self.path_abs.as_deref().is_some_and(str::is_empty)
            || self.path_rel.as_deref().is_some_and(str::is_empty)
        {
            return Some("a path must not be empty".into());
        }
        None
    }
}

/// Whether `s` is a font content hash.
#[must_use]
pub fn is_font_hash(s: &str) -> bool {
    s.len() == FONT_HASH_LEN && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// The project's non-media assets.
#[derive(
    Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema, specta::Type,
)]
pub struct Assets {
    /// Font files, keyed by content hash. Left out of the file while empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fonts: BTreeMap<String, FontAsset>,
}

impl Assets {
    /// No assets at all (the whole object is then left out of the file).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }
}
