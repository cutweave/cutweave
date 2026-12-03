// SPDX-License-Identifier: GPL-3.0-or-later
//! Fonts (WP-3A.02; arch §8, §11; ADR-0007): [`FontDb`] knows every face the editor can draw
//! with, resolves a `(family, weight, italic)` request to one of them, and gives the fallback
//! chain of a script. Shaping and drawing (WP-3A.03, 3A.05) take their faces from it.
//!
//! **Sources**, in priority order: `Project` (fonts the project carries), `Bundled` (the OFL set
//! of `assets/fonts/`, fetched by `cargo xtask fetch-fonts`), `Pack` (downloadable script packs,
//! WP-3G.01) and `System` (what the OS has installed). The pure core here builds for
//! `wasm32-unknown-unknown`; reading font folders, the cached index and the background scan
//! need the `system` feature ([`scan`]).
//!
//! # Resolution (documented, deterministic)
//!
//! [`FontDb::resolve`] picks a face in these steps; nothing depends on the order fonts were
//! added, on file names or on the machine, only on the faces present.
//!
//! 1. A generic name (`sans-serif`, `serif`, `monospace`, `cursive`, `fantasy`, `system-ui`) is
//!    replaced by [`generic_family`]'s bundled family.
//! 2. The candidates are the faces whose family name or alias equals the request, ignoring case
//!    and surrounding or repeated spaces.
//! 3. Among them the best face minimises, in this order: italic mismatch (oblique counts as
//!    italic), distance of the requested weight from the face's weight range (a variable font
//!    covers its whole `wght` axis, so distance 0), distance of its width from normal, source
//!    priority (project, bundled, pack, system), then the face's place in the total order
//!    (family, slant, weight, width, PostScript name, path, index).
//! 4. No candidate: the **fallback**. The first family of [`FALLBACK_FAMILIES`] that exists
//!    answers (with the same weight and italic matching): the bundled Inter, Noto Sans, then a
//!    system sans-serif ([`SYSTEM_SANS`], #405). If none exists, the first face of the database
//!    in the total order. The result says it was a fallback
//!    ([`Resolution::fallback`]) so callers can warn ("font X is missing, using Y"). An empty
//!    database resolves to `None`.
//!
//! # Identity
//!
//! A [`FontId`] is a **position** in the database's total order: stable for one database state,
//! and the same on every machine for the same set of fonts, but it moves when a face is added
//! that sorts before it. Because [`FaceKey`] (the total order) begins with the source, that is a
//! face of a higher-priority source or an earlier face of the same source: adding **system**
//! fonts never moves a project, bundled or pack id, while adding a project font moves every
//! other id by one. A test checks both halves of that.
//!
//! [`FaceKey`] is the same face's identity *without* the position: what a cache keyed by
//! [`FontId`] is remapped through when the font set changes
//! ([`Atlas::set_fonts`](crate::msdf::Atlas::set_fonts)).

mod meta;
#[cfg(feature = "system")]
pub mod scan;

#[cfg(feature = "system")]
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub use meta::{
    Axis, Embedding, FaceRecord, FontMeta, FontStyle, content_hash, face_count, face_record,
    parse_meta, spdx_of,
};

/// A face of one [`FontDb`] state. See [Identity](self#identity): it is a position, so it is
/// meaningful only together with the database that gave it. [`FaceKey`] is the same face's
/// position-free identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FontId(pub u32);

/// A face's identity, independent of any [`FontDb`] state: the fields the total order is built
/// from, in that order. The same face has the same key in every database that holds it, so a
/// cache keyed by [`FontId`] can be **remapped** across a change of the font set instead of
/// cleared ([`FontDb::face_key`], [`FontDb::id_of_key`]).
///
/// Making one reads no file and hashes nothing: every field is already in the record the
/// database holds. The key names the face, not its bytes — two entries for the same file and
/// face index share a key, as do two faces added from identical bytes under the same source,
/// and they are interchangeable because the glyphs are the same. A file replaced on disk at the
/// same path keeps its key; that is the one case where a remapped glyph could be stale, and the
/// scan notices the change (size and modification time) before the face is used again.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FaceKey {
    /// Where the face comes from (the first component of the total order).
    pub source: FontSource,
    /// The family name, lower case, as the total order compares it.
    pub family: String,
    /// Slant.
    pub style: FontStyle,
    /// Weight of the default instance.
    pub weight: u16,
    /// Width class.
    pub stretch: u16,
    /// PostScript name.
    pub post_script_name: String,
    /// The file the face is in, with `/` separators; empty for a face held in memory.
    pub path: String,
    /// The face's index in that file.
    pub index: u32,
}

impl std::fmt::Display for FontId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "font#{}", self.0)
    }
}

/// Where a face comes from; the order is the priority of [`FontDb::resolve`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSource {
    /// A font file of the open project.
    Project,
    /// The bundled OFL set.
    Bundled,
    /// A downloaded script pack (CJK, Arabic, Devanagari, Thai).
    Pack,
    /// Installed in the operating system.
    System,
}

impl FontSource {
    /// The name used in commands and in the catalog.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            FontSource::Project => "project",
            FontSource::Bundled => "bundled",
            FontSource::Pack => "pack",
            FontSource::System => "system",
        }
    }
}

/// The kind of design a family is, for browsing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Sans serif text faces.
    SansSerif,
    /// Serif text faces.
    Serif,
    /// Titles and posters.
    Display,
    /// Script and hand-drawn faces.
    Handwriting,
    /// Fixed pitch.
    Monospace,
    /// Emoji.
    Emoji,
    /// Not classified (system and project fonts that are not fixed pitch).
    Other,
}

impl Category {
    /// The name used in commands.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Category::SansSerif => "sans-serif",
            Category::Serif => "serif",
            Category::Display => "display",
            Category::Handwriting => "handwriting",
            Category::Monospace => "monospace",
            Category::Emoji => "emoji",
            Category::Other => "other",
        }
    }
}

/// The bundled families and their categories; `assets/fonts/manifest.toml` lists the same
/// families (a test keeps the two equal). The order is the order `font.list` shows them in
/// among bundled fonts.
pub const BUNDLED_FAMILIES: &[(&str, Category)] = &[
    ("Inter", Category::SansSerif),
    ("Roboto", Category::SansSerif),
    ("Montserrat", Category::SansSerif),
    ("Poppins", Category::SansSerif),
    ("Space Grotesk", Category::SansSerif),
    ("Noto Sans", Category::SansSerif),
    ("Oswald", Category::Display),
    ("Bebas Neue", Category::Display),
    ("Anton", Category::Display),
    ("Lobster", Category::Display),
    ("Bangers", Category::Display),
    ("Playfair Display", Category::Serif),
    ("Lora", Category::Serif),
    ("Merriweather", Category::Serif),
    ("Caveat", Category::Handwriting),
    ("Pacifico", Category::Handwriting),
    ("JetBrains Mono", Category::Monospace),
    ("Noto Color Emoji", Category::Emoji),
];

/// Families tried, in order, when a request names a family that does not exist: the bundled
/// Inter and Noto Sans, then [`SYSTEM_SANS`].
pub const FALLBACK_FAMILIES: &[&str] = &[
    "Inter",
    "Noto Sans",
    "Segoe UI",
    "Helvetica Neue",
    "Helvetica",
    "Arial",
    "DejaVu Sans",
    "Liberation Sans",
];

/// The plain sans-serif text faces the common systems install (Windows, macOS, Linux), tried
/// after the bundled families when a family is missing (#405). Without them a machine that
/// lacks the bundled set (a build whose fonts were never fetched, a binary copied on its own)
/// fell back to the database's first face in the total order, which is whichever installed
/// family sorts first by name: on Windows that was Aharoni Bold, a Hebrew face whose Latin
/// digits stand at x-height and whose parentheses are short, so "CC BY 3.0" in a built-in style
/// showed "3.0" smaller than the letters. Every family here has lining figures.
pub const SYSTEM_SANS: &[&str] = &[
    "Segoe UI",
    "Helvetica Neue",
    "Helvetica",
    "Arial",
    "DejaVu Sans",
    "Liberation Sans",
];

/// The bundled family a CSS-style generic name stands for.
#[must_use]
pub fn generic_family(name: &str) -> Option<&'static str> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "sans-serif" | "system-ui" | "ui-sans-serif" => "Inter",
        "serif" | "ui-serif" => "Lora",
        "monospace" | "ui-monospace" => "JetBrains Mono",
        "cursive" => "Caveat",
        "fantasy" => "Bangers",
        _ => return None,
    })
}

/// The category of a family: the bundled table, else monospace for a fixed-pitch face, else other.
#[must_use]
pub fn category_of(family: &str, source: FontSource, monospaced: bool) -> Category {
    if matches!(source, FontSource::Bundled | FontSource::Pack)
        && let Some((_, c)) = BUNDLED_FAMILIES
            .iter()
            .find(|(f, _)| f.eq_ignore_ascii_case(family))
    {
        return *c;
    }
    if monospaced {
        Category::Monospace
    } else {
        Category::Other
    }
}

/// A script a fallback chain is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Script {
    /// Latin.
    Latin,
    /// Cyrillic.
    Cyrillic,
    /// Greek.
    Greek,
    /// Chinese, Japanese and Korean (Han, kana, hangul).
    Cjk,
    /// Arabic.
    Arabic,
    /// Devanagari.
    Devanagari,
    /// Thai.
    Thai,
    /// Emoji and pictographs.
    Emoji,
}

impl Script {
    /// Every script.
    pub const ALL: [Script; 8] = [
        Script::Latin,
        Script::Cyrillic,
        Script::Greek,
        Script::Cjk,
        Script::Arabic,
        Script::Devanagari,
        Script::Thai,
        Script::Emoji,
    ];

    /// The id of the downloadable pack that holds this script's faces (`None`: bundled).
    #[must_use]
    pub const fn pack(self) -> Option<&'static str> {
        match self {
            Script::Cjk => Some("cjk"),
            Script::Arabic => Some("arabic"),
            Script::Devanagari => Some("devanagari"),
            Script::Thai => Some("thai"),
            _ => None,
        }
    }

    /// The families tried for this script, in order (the documented fallback chain). The pack's
    /// own family comes first, then installed families that cover the script on common systems
    /// (Windows, macOS, Linux), then the bundled `Noto Sans` as the last resort. Latin, Cyrillic
    /// and Greek try the bundled families first, then [`SYSTEM_SANS`].
    #[must_use]
    pub const fn families(self) -> &'static [&'static str] {
        match self {
            Script::Latin => &[
                "Inter",
                "Noto Sans",
                "Segoe UI",
                "Helvetica Neue",
                "Helvetica",
                "Arial",
                "DejaVu Sans",
                "Liberation Sans",
            ],
            Script::Cyrillic | Script::Greek => &[
                "Noto Sans",
                "Inter",
                "Segoe UI",
                "Helvetica Neue",
                "Helvetica",
                "Arial",
                "DejaVu Sans",
                "Liberation Sans",
            ],
            Script::Cjk => &[
                "Noto Sans CJK SC",
                "Noto Sans CJK JP",
                "Noto Sans CJK KR",
                "Noto Sans CJK TC",
                "Microsoft YaHei",
                "Yu Gothic",
                "Malgun Gothic",
                "PingFang SC",
                "Hiragino Sans",
                "Apple SD Gothic Neo",
                "Noto Sans",
            ],
            Script::Arabic => &[
                "Noto Sans Arabic",
                "Noto Naskh Arabic",
                "Segoe UI",
                "Geeza Pro",
                "Noto Sans",
            ],
            Script::Devanagari => &[
                "Noto Sans Devanagari",
                "Nirmala UI",
                "Kohinoor Devanagari",
                "Noto Sans",
            ],
            Script::Thai => &["Noto Sans Thai", "Leelawadee UI", "Thonburi", "Noto Sans"],
            Script::Emoji => &["Noto Color Emoji", "Segoe UI Emoji", "Apple Color Emoji"],
        }
    }
}

/// Why a font could not be read or added.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FontError {
    /// The bytes are not a font.
    #[error("not a font file: {0}")]
    Parse(String),
    /// The file could not be read.
    #[error("cannot read {path}: {message}")]
    Io {
        /// The file.
        path: String,
        /// What the OS said.
        message: String,
    },
}

/// Where a face's bytes are.
#[derive(Clone, Debug)]
enum Location {
    #[cfg(feature = "system")]
    File(PathBuf),
    Memory(Arc<Vec<u8>>),
}

#[derive(Clone, Debug)]
struct Entry {
    record: FaceRecord,
    location: Location,
    source: FontSource,
    category: Category,
}

impl Entry {
    /// The face's identity, which is also its place in the total order: the one definition of
    /// both, so the two cannot drift apart.
    fn key(&self) -> FaceKey {
        FaceKey {
            source: self.source,
            family: self.record.family.to_lowercase(),
            style: self.record.style,
            weight: self.record.weight,
            stretch: self.record.stretch,
            post_script_name: self.record.post_script_name.clone(),
            path: self.path_key(),
            index: self.record.index,
        }
    }

    fn path_key(&self) -> String {
        match &self.location {
            #[cfg(feature = "system")]
            Location::File(p) => p.to_string_lossy().replace('\\', "/"),
            Location::Memory(_) => String::new(),
        }
    }
}

/// A face as a caller sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct FontFace {
    /// Its id in this database state.
    pub id: FontId,
    /// Where it comes from.
    pub source: FontSource,
    /// What the font file says.
    pub record: FaceRecord,
    /// Its family's category.
    pub category: Category,
    /// The file, for a face that is not in memory.
    pub path: Option<String>,
}

/// One family of one source, with the faces it has (for listings).
#[derive(Clone, Debug, PartialEq)]
pub struct FamilyInfo {
    /// The family name.
    pub family: String,
    /// The source.
    pub source: FontSource,
    /// The category.
    pub category: Category,
    /// Distinct weights, ascending; a variable font contributes the hundreds its range covers.
    pub weights: Vec<u16>,
    /// Has an italic or oblique face.
    pub italic: bool,
    /// Has a variable face.
    pub variable: bool,
    /// Number of faces.
    pub faces: usize,
}

/// The answer of [`FontDb::resolve_detailed`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolution {
    /// The face.
    pub id: FontId,
    /// `true` when the requested family was not found and a fallback answered.
    pub fallback: bool,
}

/// The fonts the editor can use. See the [module](self) for how requests resolve.
#[derive(Clone, Default)]
pub struct FontDb {
    entries: Vec<Entry>,
    db: fontdb::Database,
    ids: Vec<fontdb::ID>,
}

impl std::fmt::Debug for FontDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontDb")
            .field("faces", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// Lower case, with runs of spaces collapsed: how family names are compared.
fn norm(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl FontDb {
    /// An empty database.
    #[must_use]
    pub fn new() -> FontDb {
        FontDb::default()
    }

    /// Number of faces.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are no faces.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds every face of a font held in memory (a collection adds all its faces) and returns
    /// how many were added. Faces without a family name are skipped.
    ///
    /// # Errors
    /// [`FontError::Parse`] when `data` is not a font.
    pub fn add_data(&mut self, data: Vec<u8>, source: FontSource) -> Result<usize, FontError> {
        let count = face_count(&data);
        let mut records = Vec::new();
        for index in 0..count {
            records.push(face_record(&data, index)?);
        }
        let data = Arc::new(data);
        let added = self.add_records(
            records
                .into_iter()
                .map(|r| (r, Location::Memory(Arc::clone(&data)))),
            source,
        );
        Ok(added)
    }

    fn add_records(
        &mut self,
        records: impl IntoIterator<Item = (FaceRecord, Location)>,
        source: FontSource,
    ) -> usize {
        let before = self.entries.len();
        for (record, location) in records {
            if record.family.trim().is_empty() {
                continue;
            }
            let category = category_of(&record.family, source, record.monospaced);
            self.entries.push(Entry {
                record,
                location,
                source,
                category,
            });
        }
        let added = self.entries.len() - before;
        if added > 0 {
            self.sort();
        }
        added
    }

    /// Adds faces known by file (from the scan index or the scan itself); the files are not
    /// opened.
    #[cfg(feature = "system")]
    pub(crate) fn add_file_records(
        &mut self,
        records: impl IntoIterator<Item = (FaceRecord, PathBuf)>,
        source: FontSource,
    ) -> usize {
        self.add_records(
            records.into_iter().map(|(r, p)| (r, Location::File(p))),
            source,
        )
    }

    /// Puts the faces in their total order and rebuilds the `fontdb` view.
    fn sort(&mut self) {
        self.entries.sort_by_key(Entry::key);
        self.db = fontdb::Database::new();
        self.ids.clear();
        for e in &self.entries {
            let source = match &e.location {
                #[cfg(feature = "system")]
                Location::File(p) => fontdb::Source::File(p.clone()),
                Location::Memory(data) => fontdb::Source::Binary(Arc::clone(data) as _),
            };
            let r = &e.record;
            let mut families = vec![(r.family.clone(), fontdb::Language::English_UnitedStates)];
            families.extend(
                r.aliases
                    .iter()
                    .map(|a| (a.clone(), fontdb::Language::English_UnitedStates)),
            );
            let id = self.db.push_face_info(fontdb::FaceInfo {
                id: fontdb::ID::dummy(),
                source,
                index: r.index,
                families,
                post_script_name: r.post_script_name.clone(),
                style: match r.style {
                    FontStyle::Normal => fontdb::Style::Normal,
                    FontStyle::Italic => fontdb::Style::Italic,
                    FontStyle::Oblique => fontdb::Style::Oblique,
                },
                weight: fontdb::Weight(r.weight),
                stretch: stretch_of(r.stretch),
                monospaced: r.monospaced,
            });
            self.ids.push(id);
        }
    }

    /// The `fontdb` database holding the same faces, for the shaper (cosmic-text builds its
    /// font system from it). Use [`font_id_of`](Self::font_id_of) to map its ids back.
    #[must_use]
    pub fn database(&self) -> &fontdb::Database {
        &self.db
    }

    /// The [`FontId`] of a face of [`database`](Self::database).
    #[must_use]
    pub fn font_id_of(&self, id: fontdb::ID) -> Option<FontId> {
        self.ids
            .iter()
            .position(|i| *i == id)
            .and_then(|p| u32::try_from(p).ok())
            .map(FontId)
    }

    /// The face `id`.
    #[must_use]
    pub fn face(&self, id: FontId) -> Option<FontFace> {
        let e = self.entries.get(id.0 as usize)?;
        Some(FontFace {
            id,
            source: e.source,
            record: e.record.clone(),
            category: e.category,
            path: match &e.location {
                #[cfg(feature = "system")]
                Location::File(p) => Some(p.to_string_lossy().into_owned()),
                Location::Memory(_) => None,
            },
        })
    }

    /// The identity of face `id`: what the face is, rather than where it sits. See [`FaceKey`].
    #[must_use]
    pub fn face_key(&self, id: FontId) -> Option<FaceKey> {
        self.entries.get(id.0 as usize).map(Entry::key)
    }

    /// The face with this identity, when this database holds it. `O(log n)`: the entries are in
    /// [`FaceKey`] order, which is the total order.
    #[must_use]
    pub fn id_of_key(&self, key: &FaceKey) -> Option<FontId> {
        self.entries
            .binary_search_by(|e| e.key().cmp(key))
            .ok()
            .and_then(|p| u32::try_from(p).ok())
            .map(FontId)
    }

    /// Every face, in the total order.
    pub fn faces(&self) -> impl Iterator<Item = FontFace> + '_ {
        (0..self.entries.len()).filter_map(|i| self.face(FontId(u32::try_from(i).ok()?)))
    }

    /// The bytes of the font file holding face `id` (a collection's whole file), read from disk
    /// when the face is a file (`system` feature).
    #[must_use]
    pub fn data(&self, id: FontId) -> Option<Arc<Vec<u8>>> {
        match &self.entries.get(id.0 as usize)?.location {
            Location::Memory(d) => Some(Arc::clone(d)),
            #[cfg(feature = "system")]
            Location::File(p) => std::fs::read(p).ok().map(Arc::new),
        }
    }

    /// The families, grouped by source and name, in the total order of their first face.
    #[must_use]
    pub fn families(&self) -> Vec<FamilyInfo> {
        let mut out: Vec<FamilyInfo> = Vec::new();
        for e in &self.entries {
            let r = &e.record;
            let found = out
                .iter()
                .position(|f| f.source == e.source && norm(&f.family) == norm(&r.family));
            let slot = found.unwrap_or_else(|| {
                out.push(FamilyInfo {
                    family: r.family.clone(),
                    source: e.source,
                    category: e.category,
                    weights: Vec::new(),
                    italic: false,
                    variable: false,
                    faces: 0,
                });
                out.len() - 1
            });
            let f = &mut out[slot];
            f.faces += 1;
            f.italic |= r.style.is_italic();
            f.variable |= r.variable;
            if r.variable && r.weight_min != r.weight_max {
                for w in (1..=10).map(|h| h * 100) {
                    if (r.weight_min..=r.weight_max).contains(&w) {
                        f.weights.push(w);
                    }
                }
            } else {
                f.weights.push(r.weight);
            }
        }
        for f in &mut out {
            f.weights.sort_unstable();
            f.weights.dedup();
        }
        out
    }

    /// The best face of `family` for a weight and slant, among all sources (steps 2 and 3 of
    /// the [module](self) rules); `None` when no face has that family.
    #[must_use]
    pub fn best_in_family(&self, family: &str, weight: u16, italic: bool) -> Option<FontId> {
        let want = norm(family);
        let weight = weight.clamp(1, 1000);
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                norm(&e.record.family) == want || e.record.aliases.iter().any(|a| norm(a) == want)
            })
            .min_by_key(|(i, e)| {
                let r = &e.record;
                let weight_distance = if (r.weight_min..=r.weight_max).contains(&weight) {
                    0
                } else {
                    weight.abs_diff(if weight < r.weight_min {
                        r.weight_min
                    } else {
                        r.weight_max
                    })
                };
                (
                    r.style.is_italic() != italic,
                    weight_distance,
                    r.stretch.abs_diff(5),
                    e.source,
                    *i,
                )
            })
            .and_then(|(i, _)| u32::try_from(i).ok())
            .map(FontId)
    }

    /// Resolves a request; see the [module](self) rules. `None` only for an empty database.
    #[must_use]
    pub fn resolve(&self, family: &str, weight: u16, italic: bool) -> Option<FontId> {
        self.resolve_detailed(family, weight, italic).map(|r| r.id)
    }

    /// [`resolve`](Self::resolve), also saying whether a fallback answered.
    #[must_use]
    pub fn resolve_detailed(&self, family: &str, weight: u16, italic: bool) -> Option<Resolution> {
        if self.entries.is_empty() {
            return None;
        }
        let name = generic_family(family).unwrap_or(family);
        if let Some(id) = self.best_in_family(name, weight, italic) {
            return Some(Resolution {
                id,
                fallback: false,
            });
        }
        let id = FALLBACK_FAMILIES
            .iter()
            .find_map(|f| self.best_in_family(f, weight, italic))
            .unwrap_or(FontId(0));
        Some(Resolution { id, fallback: true })
    }

    /// The fallback chain of `script`: the face of each family of [`Script::families`] that
    /// exists (regular weight, upright), in that order. When none exists the chain is the
    /// first face of the database, so it is empty only for an empty database.
    #[must_use]
    pub fn fallback_chain(&self, script: Script) -> Vec<FontId> {
        let mut chain: Vec<FontId> = Vec::new();
        for family in script.families() {
            if let Some(id) = self.best_in_family(family, 400, false)
                && !chain.contains(&id)
            {
                chain.push(id);
            }
        }
        if chain.is_empty() && !self.entries.is_empty() {
            chain.push(FontId(0));
        }
        chain
    }
}

fn stretch_of(class: u16) -> fontdb::Stretch {
    match class {
        1 => fontdb::Stretch::UltraCondensed,
        2 => fontdb::Stretch::ExtraCondensed,
        3 => fontdb::Stretch::Condensed,
        4 => fontdb::Stretch::SemiCondensed,
        6 => fontdb::Stretch::SemiExpanded,
        7 => fontdb::Stretch::Expanded,
        8 => fontdb::Stretch::ExtraExpanded,
        9 => fontdb::Stretch::UltraExpanded,
        _ => fontdb::Stretch::Normal,
    }
}
