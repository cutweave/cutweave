// SPDX-License-Identifier: GPL-3.0-or-later
//! What a font file says about itself: its names, weight and style, variation axes, licence and
//! embedding permissions. Pure (bytes in, data out), so it runs everywhere `cutweave-text` does.

use serde::{Deserialize, Serialize};
use ttf_parser::{Face, PlatformId, name_id};

use super::FontError;

/// Slant of a face.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontStyle {
    /// Upright.
    Normal,
    /// A true italic.
    Italic,
    /// A slanted upright.
    Oblique,
}

impl FontStyle {
    /// Whether a request for `italic` is met by this style (oblique counts as italic).
    #[must_use]
    pub const fn is_italic(self) -> bool {
        !matches!(self, FontStyle::Normal)
    }
}

/// One variation axis (`fvar`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    /// The four-letter tag (`wght`, `wdth`, `opsz`, `ital`, `slnt`, ...).
    pub tag: String,
    /// Lowest value.
    pub min: f32,
    /// Value of the default instance.
    pub default: f32,
    /// Highest value.
    pub max: f32,
}

/// What a face is, as the font file states it. This is the record the scan index stores.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaceRecord {
    /// The family name the face is known by (typographic family, else family; English).
    pub family: String,
    /// Other family names (other languages, the legacy family of a typographic one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// PostScript name.
    pub post_script_name: String,
    /// Slant.
    pub style: FontStyle,
    /// Weight of the default instance (OS/2 `usWeightClass`, 1 to 1000).
    pub weight: u16,
    /// Lowest weight the face covers: the `wght` axis minimum of a variable font, else `weight`.
    pub weight_min: u16,
    /// Highest weight the face covers.
    pub weight_max: u16,
    /// Width class, 1 (ultra condensed) to 9 (ultra expanded); 5 is normal.
    pub stretch: u16,
    /// Fixed-pitch.
    pub monospaced: bool,
    /// Has an `fvar` table.
    pub variable: bool,
    /// Index of the face in its file (0 unless a collection).
    pub index: u32,
}

/// Who may embed the font (OS/2 `fsType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Embedding {
    /// Installable embedding: no restrictions on use.
    Installable,
    /// Editable embedding: documents may embed it and be edited.
    Editable,
    /// Preview and print only.
    PreviewAndPrint,
    /// Restricted licence: no embedding.
    Restricted,
    /// The font has no OS/2 table, so it states nothing.
    Unspecified,
}

impl Embedding {
    /// Whether a rendered video (which embeds no font data, only pictures made from it) may be
    /// exported with it without further checks. Restricted fonts need the owner's confirmation.
    #[must_use]
    pub const fn allows_export(self) -> bool {
        !matches!(self, Embedding::Restricted)
    }
}

/// Everything `font.import` and `font.get` show about a font file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FontMeta {
    /// The face's record (the first face of a collection).
    pub face: FaceRecord,
    /// How many faces the file holds (more than one for a collection).
    pub faces_in_file: u32,
    /// Full name (name ID 4).
    pub full_name: Option<String>,
    /// Version string (name ID 5).
    pub version: Option<String>,
    /// Copyright notice (name ID 0).
    pub copyright: Option<String>,
    /// Licence description (name ID 13).
    pub license: Option<String>,
    /// Licence URL (name ID 14).
    pub license_url: Option<String>,
    /// The SPDX id when the licence text is one we recognise (`OFL-1.1`, `Apache-2.0`).
    pub spdx: Option<String>,
    /// Embedding permission.
    pub embedding: Embedding,
    /// The font allows embedding a subset only (`fsType` bit 8).
    pub subsetting_allowed: bool,
    /// Only bitmaps may be embedded (`fsType` bit 9).
    pub bitmap_embedding_only: bool,
    /// Variation axes, empty for a static font.
    pub axes: Vec<Axis>,
    /// Number of glyphs.
    pub glyph_count: u16,
    /// Has colour glyphs (COLR, SBIX, CBDT or SVG).
    pub colour: bool,
}

/// Names of the faces in `data`: how many faces it holds (1 for a single font).
#[must_use]
pub fn face_count(data: &[u8]) -> u32 {
    ttf_parser::fonts_in_collection(data).unwrap_or(1)
}

fn is_english(name: &ttf_parser::name::Name<'_>) -> bool {
    match name.platform_id {
        PlatformId::Windows | PlatformId::Unicode => {
            name.platform_id == PlatformId::Unicode || name.language_id & 0x3FF == 9
        }
        PlatformId::Macintosh => name.language_id == 0,
        _ => false,
    }
}

/// The first English string with `id` (else the first with `id`).
fn name_of(face: &Face<'_>, id: u16) -> Option<String> {
    let mut first = None;
    for name in face.names() {
        if name.name_id != id {
            continue;
        }
        let Some(text) = name
            .to_string()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if is_english(&name) {
            return Some(text);
        }
        first.get_or_insert(text);
    }
    first
}

/// Every distinct string with `id`, in file order.
fn all_names(face: &Face<'_>, id: u16) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in face.names() {
        if name.name_id == id
            && let Some(text) = name
                .to_string()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
            && !out.contains(&text)
        {
            out.push(text);
        }
    }
    out
}

/// The record of face `index` of `data`.
///
/// # Errors
/// [`FontError::Parse`] when `data` is not a font or has no such face.
pub fn face_record(data: &[u8], index: u32) -> Result<FaceRecord, FontError> {
    let face = Face::parse(data, index).map_err(|e| FontError::Parse(e.to_string()))?;
    Ok(record_of(&face, index))
}

/// A `wght` axis bound as a weight class (whole numbers 1 to 1000).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped to 1..=1000 first
fn axis_weight(value: f32) -> u16 {
    value.round().clamp(1.0, 1000.0) as u16
}

fn record_of(face: &Face<'_>, index: u32) -> FaceRecord {
    let family = name_of(face, name_id::TYPOGRAPHIC_FAMILY)
        .or_else(|| name_of(face, name_id::FAMILY))
        .unwrap_or_default();
    let mut aliases = all_names(face, name_id::TYPOGRAPHIC_FAMILY);
    aliases.extend(all_names(face, name_id::FAMILY));
    aliases.retain(|a| *a != family);
    aliases.dedup();
    let weight = face.weight().to_number();
    let (mut weight_min, mut weight_max) = (weight, weight);
    for axis in face.variation_axes() {
        if axis.tag.to_bytes() == *b"wght" {
            // Axis bounds are whole numbers in every font that matters; clamp to the OS/2 range.
            weight_min = axis_weight(axis.min_value);
            weight_max = axis_weight(axis.max_value);
        }
    }
    let style = if face.is_italic() {
        FontStyle::Italic
    } else if face.is_oblique() {
        FontStyle::Oblique
    } else {
        FontStyle::Normal
    };
    FaceRecord {
        family,
        aliases,
        post_script_name: name_of(face, name_id::POST_SCRIPT_NAME).unwrap_or_default(),
        style,
        weight,
        weight_min: weight_min.min(weight),
        weight_max: weight_max.max(weight),
        stretch: face.width().to_number(),
        monospaced: face.is_monospaced(),
        variable: face.is_variable(),
        index,
    }
}

/// The SPDX id of a licence text, for the licences fonts commonly carry.
#[must_use]
pub fn spdx_of(license: Option<&str>, url: Option<&str>) -> Option<String> {
    let text = format!("{} {}", license.unwrap_or(""), url.unwrap_or("")).to_lowercase();
    if text.contains("open font license")
        || text.contains("scripts.sil.org/ofl")
        || text.contains("openfontlicense")
    {
        // Every Google Fonts file says "Version 1.1"; a font that says 1.0 is not covered.
        if text.contains("version 1.0") {
            return Some("OFL-1.0".to_owned());
        }
        return Some("OFL-1.1".to_owned());
    }
    if text.contains("apache.org/licenses/license-2.0")
        || text.contains("apache license, version 2.0")
    {
        return Some("Apache-2.0".to_owned());
    }
    None
}

/// Parses the first face of `data` for `font.import` and `font.get`.
///
/// # Errors
/// [`FontError::Parse`] when `data` is not a font.
pub fn parse_meta(data: &[u8]) -> Result<FontMeta, FontError> {
    let face = Face::parse(data, 0).map_err(|e| FontError::Parse(e.to_string()))?;
    let record = record_of(&face, 0);
    let license = name_of(&face, name_id::LICENSE);
    let license_url = name_of(&face, name_id::LICENSE_URL);
    let embedding = match face.permissions() {
        None => Embedding::Unspecified,
        Some(ttf_parser::Permissions::Installable) => Embedding::Installable,
        Some(ttf_parser::Permissions::Restricted) => Embedding::Restricted,
        Some(ttf_parser::Permissions::PreviewAndPrint) => Embedding::PreviewAndPrint,
        Some(ttf_parser::Permissions::Editable) => Embedding::Editable,
    };
    let tables = face.tables();
    let colour = tables.colr.is_some()
        || tables.sbix.is_some()
        || tables.cbdt.is_some()
        || tables.svg.is_some();
    Ok(FontMeta {
        spdx: spdx_of(license.as_deref(), license_url.as_deref()),
        face: record,
        faces_in_file: face_count(data),
        full_name: name_of(&face, name_id::FULL_NAME),
        version: name_of(&face, name_id::VERSION),
        copyright: name_of(&face, name_id::COPYRIGHT_NOTICE),
        license,
        license_url,
        embedding,
        subsetting_allowed: face.is_subsetting_allowed(),
        bitmap_embedding_only: !face.is_outline_embedding_allowed(),
        axes: face
            .variation_axes()
            .into_iter()
            .map(|a| Axis {
                tag: String::from_utf8_lossy(&a.tag.to_bytes()).into_owned(),
                min: a.min_value,
                default: a.def_value,
                max: a.max_value,
            })
            .collect(),
        glyph_count: face.number_of_glyphs(),
        colour,
    })
}

/// The content hash of a font file: BLAKE3, lower-case hex (as media files are hashed).
#[must_use]
pub fn content_hash(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}
