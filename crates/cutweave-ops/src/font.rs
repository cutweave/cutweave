// SPDX-License-Identifier: GPL-3.0-or-later
//! The `font` namespace (WP-3A.02; arch §5.1, §8, §11): `font.list`, `font.get` and
//! `font.import`. All three are **catalog** commands (R37): an agent reaches them through
//! `cutweave_query`, `cutweave_execute` or search; no core MCP tool is added.
//!
//! - `font.list{query, category, source}` lists families: the project's font files, the bundled
//!   OFL set, installed packs and the system fonts. The system scan runs in the background; the
//!   answer says whether it is still running.
//! - `font.get{family, weight, italic}` resolves a request the way the renderer will (see
//!   [`cutweave_text::fonts`] for the rules) and shows the face it lands on, with its licence
//!   and embedding flags, and whether it is a fallback.
//! - `font.import{path}` parses a font file, shows its licence and embedding flags, and adds it
//!   to the project (`assets.fonts`, keyed by content hash; importing the same bytes again
//!   changes nothing). The file stays where it is; `project.collect` and `project.archive` copy
//!   it into the copy's `fonts/` folder and point the copy at it. Only the file's names,
//!   weights and flags are read: nothing from inside the font is shown beyond them.
//!
//! **Missing fonts.** A project font whose file is gone, or changed since it was imported, is
//! not an error: [`project_fonts`] leaves it out of the database and says so in a
//! [`FontWarning`], and text that names a family nobody has resolves to the documented
//! fallback ([`text_font_warnings`] lists those).
//!
//! **The catalog.** Bundled and system fonts are process-wide: [`catalog`] starts the scan on
//! first use; the engine may [`install_catalog`] one whose index is kept in `cache.sqlite`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use cutweave_commands::{
    CmdError, Command, Query, QueryCtx, QuotedText, Registry, RegistryError, Tx, command, query,
    wire,
};
use cutweave_model::{
    FONT_HASH_LEN, FontAsset, FontEmbedding, FontStyleKind, ItemId, MAX_FONT_ASSETS, Project,
};
use cutweave_text::fonts::scan::{FontCatalog, IndexStore, bundled_dir, system_dirs};
use cutweave_text::fonts::{
    Category, Embedding, FontDb, FontMeta, FontSource, FontStyle, content_hash, parse_meta,
};

use crate::util::check_abs_path;

/// Largest font file `font.import` reads.
pub const MAX_FONT_FILE_BYTES: u64 = 64 << 20;
/// The folder of a collected project that holds its fonts.
pub const FONTS_FOLDER: &str = "fonts";
/// Most families `font.list` returns in one answer.
pub const MAX_LIST_LIMIT: u32 = 500;
/// Families `font.list` returns when `limit` is not given.
pub const DEFAULT_LIST_LIMIT: u32 = 100;

/// Registers the `font.*` commands and queries.
pub fn register(registry: &mut Registry) -> Result<(), RegistryError> {
    registry
        .register::<FontList>()?
        .register::<FontGet>()?
        .register::<FontImport>()?;
    Ok(())
}

// ----- the catalog --------------------------------------------------------------------------------

static CATALOG: OnceLock<Arc<FontCatalog>> = OnceLock::new();

/// Installs the process's font catalog (before the first [`catalog`] call). Returns `false` when
/// one is already there. The engine uses this to scan with the index in `cache.sqlite`.
pub fn install_catalog(catalog: Arc<FontCatalog>) -> bool {
    CATALOG.set(catalog).is_ok()
}

/// The process's font catalog: the bundled set at once and the system fonts, scanned in the
/// background (without a cached index; see [`install_catalog`]). Created on first use.
pub fn catalog() -> &'static Arc<FontCatalog> {
    CATALOG.get_or_init(|| start_catalog(None))
}

/// A catalog with the bundled fonts loaded and the system scan started, keeping its index in
/// `store` when given.
#[must_use]
pub fn start_catalog(store: Option<Arc<dyn IndexStore>>) -> Arc<FontCatalog> {
    let catalog = FontCatalog::new(bundled_dir().as_deref(), store.as_deref());
    // The scan runs detached: `snapshot` shows the system fonts once it publishes.
    drop(catalog.scan_async(system_dirs(), store));
    catalog
}

// ----- wire types ----------------------------------------------------------------------------------

/// Where a font comes from.
#[wire]
#[derive(Copy, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum FontSourceKind {
    /// A font file of the project.
    Project,
    /// The bundled OFL set.
    Bundled,
    /// A downloaded script pack.
    Pack,
    /// Installed in the operating system.
    System,
}

impl From<FontSource> for FontSourceKind {
    fn from(s: FontSource) -> FontSourceKind {
        match s {
            FontSource::Project => FontSourceKind::Project,
            FontSource::Bundled => FontSourceKind::Bundled,
            FontSource::Pack => FontSourceKind::Pack,
            FontSource::System => FontSourceKind::System,
        }
    }
}

/// The kind of design a family is.
#[wire]
#[derive(Copy, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum FontCategoryKind {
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
    /// Not classified (project and system fonts that are not fixed pitch).
    Other,
}

impl From<Category> for FontCategoryKind {
    fn from(c: Category) -> FontCategoryKind {
        match c {
            Category::SansSerif => FontCategoryKind::SansSerif,
            Category::Serif => FontCategoryKind::Serif,
            Category::Display => FontCategoryKind::Display,
            Category::Handwriting => FontCategoryKind::Handwriting,
            Category::Monospace => FontCategoryKind::Monospace,
            Category::Emoji => FontCategoryKind::Emoji,
            Category::Other => FontCategoryKind::Other,
        }
    }
}

/// One family of one source, as `font.list` shows it.
#[wire]
pub struct FontFamilyRow {
    /// The family name, as `text.set_style{font:{family}}` takes it.
    pub family: String,
    /// Where it comes from.
    pub source: FontSourceKind,
    /// Its category.
    pub category: FontCategoryKind,
    /// Distinct weights it offers, ascending (a variable font offers the hundreds of its range).
    pub weights: Vec<u16>,
    /// Has an italic or oblique face.
    pub italic: bool,
    /// Has a variable face (any weight in its range).
    pub variable: bool,
    /// Number of faces.
    pub faces: u32,
    /// For project fonts, the content hashes of the files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<String>,
}

/// A problem with a font the project uses.
#[wire]
pub struct FontWarning {
    /// `font_missing` (a project font file is gone), `font_changed` (its content differs from
    /// the import) or `font_fallback` (text names a family nobody has).
    pub code: String,
    /// The family concerned.
    pub family: String,
    /// What happened and what is used instead.
    pub message: String,
    /// The text item, for `font_fallback`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
    /// The font asset, for `font_missing` and `font_changed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

/// One variation axis.
#[wire]
pub struct FontAxisInfo {
    /// The four-letter tag (`wght`, `wdth`, `opsz`, ...).
    pub tag: String,
    /// Lowest value.
    pub min: f64,
    /// Default value.
    pub default: f64,
    /// Highest value.
    pub max: f64,
}

/// What a font file says about itself: its licence and embedding flags.
#[wire]
#[allow(clippy::struct_excessive_bools)] // the flags are the font file's own (variable, colour, fsType bits)
pub struct FontDetail {
    /// Family name.
    pub family: String,
    /// Where it comes from.
    pub source: FontSourceKind,
    /// Its category.
    pub category: FontCategoryKind,
    /// Slant.
    pub style: FontStyleKind,
    /// Weight of the default instance.
    pub weight: u16,
    /// Lowest weight the file covers.
    pub weight_min: u16,
    /// Highest weight the file covers.
    pub weight_max: u16,
    /// Has variation axes.
    pub variable: bool,
    /// The axes.
    pub axes: Vec<FontAxisInfo>,
    /// Full name.
    pub full_name: Option<String>,
    /// Version.
    pub version: Option<String>,
    /// Copyright notice.
    pub copyright: Option<String>,
    /// SPDX id of the licence when it is one we recognise (`OFL-1.1`, `Apache-2.0`).
    pub license: Option<String>,
    /// The licence text the font carries.
    pub license_text: Option<String>,
    /// The licence URL the font carries.
    pub license_url: Option<String>,
    /// What the embedding flags (OS/2 `fsType`) say.
    pub embedding: FontEmbedding,
    /// Only a subset may be embedded.
    pub subsetting_allowed: bool,
    /// Only bitmaps may be embedded.
    pub bitmap_embedding_only: bool,
    /// Number of glyphs.
    pub glyph_count: u32,
    /// Has colour glyphs.
    pub colour: bool,
    /// Faces in the file (more than one for a collection).
    pub faces_in_file: u32,
    /// The file, when it is on disk.
    pub file: Option<String>,
    /// For a project font, its content hash.
    pub asset: Option<String>,
    /// Notes for the person choosing it: a licence we do not recognise, restricted embedding.
    pub notes: Vec<String>,
}

fn embedding_kind(e: Embedding) -> FontEmbedding {
    match e {
        Embedding::Installable => FontEmbedding::Installable,
        Embedding::Editable => FontEmbedding::Editable,
        Embedding::PreviewAndPrint => FontEmbedding::PreviewAndPrint,
        Embedding::Restricted => FontEmbedding::Restricted,
        Embedding::Unspecified => FontEmbedding::Unspecified,
    }
}

fn style_kind(s: FontStyle) -> FontStyleKind {
    match s {
        FontStyle::Normal => FontStyleKind::Normal,
        FontStyle::Italic => FontStyleKind::Italic,
        FontStyle::Oblique => FontStyleKind::Oblique,
    }
}

/// What to tell a person about a font's licence and flags.
fn notes_of(meta: &FontMeta) -> Vec<String> {
    let mut notes = Vec::new();
    match meta.spdx.as_deref() {
        Some("OFL-1.1") => {}
        Some(other) => notes.push(format!(
            "licence {other}: check that it lets you use the font in videos you publish"
        )),
        None => notes.push(
            "the font does not state a licence we recognise: check that you may use it".to_owned(),
        ),
    }
    if meta.embedding == Embedding::Restricted {
        notes.push(
            "the licence restricts embedding; an exported video contains only pictures of the text, but confirm the licence allows that"
                .to_owned(),
        );
    }
    if meta.embedding == Embedding::PreviewAndPrint {
        notes.push("the licence allows preview and print only".to_owned());
    }
    notes
}

fn axis_f64(v: f32) -> f64 {
    f64::from(v)
}

fn detail_of(
    meta: &FontMeta,
    source: FontSource,
    category: Category,
    file: Option<String>,
    asset: Option<String>,
) -> FontDetail {
    FontDetail {
        family: meta.face.family.clone(),
        source: source.into(),
        category: category.into(),
        style: style_kind(meta.face.style),
        weight: meta.face.weight,
        weight_min: meta.face.weight_min,
        weight_max: meta.face.weight_max,
        variable: meta.face.variable,
        axes: meta
            .axes
            .iter()
            .map(|a| FontAxisInfo {
                tag: a.tag.clone(),
                min: axis_f64(a.min),
                default: axis_f64(a.default),
                max: axis_f64(a.max),
            })
            .collect(),
        full_name: meta.full_name.clone(),
        version: meta.version.clone(),
        copyright: meta.copyright.clone(),
        license: meta.spdx.clone(),
        license_text: meta.license.clone(),
        license_url: meta.license_url.clone(),
        embedding: embedding_kind(meta.embedding),
        subsetting_allowed: meta.subsetting_allowed,
        bitmap_embedding_only: meta.bitmap_embedding_only,
        glyph_count: u32::from(meta.glyph_count),
        colour: meta.colour,
        faces_in_file: meta.faces_in_file,
        file,
        asset,
        notes: notes_of(meta),
    }
}

// ----- the project's fonts ------------------------------------------------------------------------

/// The fonts a project can be drawn with.
#[derive(Debug)]
pub struct ProjectFonts {
    /// The catalog's fonts and the project's own (priority: project, bundled, pack, system).
    pub db: FontDb,
    /// Project fonts that could not be used.
    pub warnings: Vec<FontWarning>,
}

fn asset_candidates(asset: &FontAsset, project_root: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = &asset.path_abs {
        out.push(PathBuf::from(p));
    }
    if let (Some(root), Some(rel)) = (project_root, &asset.path_rel) {
        out.push(root.join(rel));
    }
    out
}

/// The catalog's fonts `base` plus the project's font files, read from `path_abs` or, failing
/// that, from `path_rel` below `project_root`. A file that is gone or whose content hash is not
/// the imported one is left out and reported ([`FontWarning`]).
#[must_use]
pub fn project_fonts(doc: &Project, base: &FontDb, project_root: Option<&Path>) -> ProjectFonts {
    let mut db = base.clone();
    let mut warnings = Vec::new();
    for asset in doc.assets.fonts.values() {
        let mut changed = false;
        let mut loaded = false;
        for path in asset_candidates(asset, project_root) {
            let Ok(bytes) = fs::read(&path) else { continue };
            if content_hash(&bytes) != asset.hash {
                changed = true;
                continue;
            }
            loaded = db.add_data(bytes, FontSource::Project).is_ok();
            break;
        }
        if !loaded {
            let (code, what) = if changed {
                ("font_changed", "its file differs from the one imported")
            } else {
                ("font_missing", "its file cannot be found")
            };
            warnings.push(FontWarning {
                code: code.to_owned(),
                family: asset.family.clone(),
                message: format!(
                    "project font {} ({}): {what}; text using it falls back to another font",
                    asset.family, asset.file_name
                ),
                item: None,
                asset: Some(asset.hash.clone()),
            });
        }
    }
    ProjectFonts { db, warnings }
}

/// Text items whose font nobody has: each resolves to the documented fallback (the first
/// family of `cutweave_text::fonts::FALLBACK_FAMILIES` that exists). One warning per item and
/// family, in document order.
#[must_use]
pub fn text_font_warnings(doc: &Project, db: &FontDb) -> Vec<FontWarning> {
    let mut out = Vec::new();
    for sequence in doc.sequences.values() {
        for track in sequence.tracks_in_order() {
            for item in track.items.iter() {
                let Some(text) = item.as_text() else { continue };
                let mut seen: Vec<(String, u16, bool)> = Vec::new();
                let style = text.resolved_style();
                let mut specs = vec![&style.font];
                specs.extend(
                    text.content
                        .runs
                        .iter()
                        .filter_map(|r| r.style.as_ref()?.font.as_ref()),
                );
                for spec in specs {
                    let key = (spec.family.clone(), spec.weight, spec.italic);
                    if seen.contains(&key) {
                        continue;
                    }
                    seen.push(key);
                    let Some(r) = db.resolve_detailed(&spec.family, spec.weight, spec.italic)
                    else {
                        continue;
                    };
                    if r.fallback {
                        let used = db.face(r.id).map_or_else(String::new, |f| f.record.family);
                        out.push(FontWarning {
                            code: "font_fallback".to_owned(),
                            family: spec.family.clone(),
                            message: format!(
                                "font {} is not available; text uses {used} instead",
                                spec.family
                            ),
                            item: Some(item.id()),
                            asset: None,
                        });
                    }
                }
            }
        }
    }
    out
}

// ----- font.list ------------------------------------------------------------------------------------

/// The filter of `font.list`.
#[derive(Clone, Debug, Default)]
pub struct ListFilter {
    /// Case-insensitive text the family name contains.
    pub query: Option<String>,
    /// Only this category.
    pub category: Option<FontCategoryKind>,
    /// Only this source.
    pub source: Option<FontSourceKind>,
}

fn fold(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// The weights a file covers: the hundreds of a variable range, else its weight.
fn weights_of(a: &FontAsset) -> Vec<u16> {
    if a.variable && a.weight_min != a.weight_max {
        (1..=10)
            .map(|h| h * 100)
            .filter(|w| (a.weight_min..=a.weight_max).contains(w))
            .collect()
    } else {
        vec![a.weight]
    }
}

/// The families `db` and the project's font assets offer, filtered, in a fixed order: project
/// fonts, then bundled, packs and system fonts, each by family name (ignoring case). Returns
/// every match; callers cut it to a limit.
#[must_use]
pub fn list_fonts(doc: &Project, db: &FontDb, filter: &ListFilter) -> Vec<FontFamilyRow> {
    let mut rows: Vec<FontFamilyRow> = Vec::new();
    for asset in doc.assets.fonts.values() {
        let category = cutweave_text::fonts::category_of(&asset.family, FontSource::Project, false);
        let found = rows
            .iter()
            .position(|r| fold(&r.family) == fold(&asset.family));
        let slot = found.unwrap_or_else(|| {
            rows.push(FontFamilyRow {
                family: asset.family.clone(),
                source: FontSourceKind::Project,
                category: category.into(),
                weights: Vec::new(),
                italic: false,
                variable: false,
                faces: 0,
                assets: Vec::new(),
            });
            rows.len() - 1
        });
        let row = &mut rows[slot];
        row.weights.extend(weights_of(asset));
        row.italic |= asset.style != FontStyleKind::Normal;
        row.variable |= asset.variable;
        row.faces += 1;
        row.assets.push(asset.hash.clone());
    }
    for row in &mut rows {
        row.weights.sort_unstable();
        row.weights.dedup();
    }
    rows.sort_by_key(|r| fold(&r.family));
    rows.extend(
        db.families()
            .into_iter()
            .filter(|f| f.source != FontSource::Project)
            .map(|f| FontFamilyRow {
                family: f.family,
                source: f.source.into(),
                category: f.category.into(),
                weights: f.weights,
                italic: f.italic,
                variable: f.variable,
                faces: u32::try_from(f.faces).unwrap_or(u32::MAX),
                assets: Vec::new(),
            }),
    );
    let query = filter.query.as_deref().map(fold).filter(|q| !q.is_empty());
    rows.retain(|r| {
        query
            .as_ref()
            .is_none_or(|q| fold(&r.family).contains(q.as_str()))
            && filter.category.is_none_or(|c| r.category == c)
            && filter.source.is_none_or(|s| r.source == s)
    });
    rows
}

/// Result of `font.list`.
#[wire]
pub struct FontListOutput {
    /// The families, project fonts first, then bundled, packs and system fonts.
    pub fonts: Vec<FontFamilyRow>,
    /// How many families matched before `limit` cut the list.
    pub total: u32,
    /// The system-font scan is still running: more system fonts may appear.
    pub scanning: bool,
    /// Project fonts that cannot be used, and text whose font falls back.
    pub warnings: Vec<FontWarning>,
}

/// Lists font families: the project's fonts, the bundled OFL set (Inter, Roboto, Montserrat,
/// Poppins, Oswald, Bebas Neue, Anton, Playfair Display, Lora, Merriweather, Caveat, Pacifico,
/// Lobster, Bangers, Space Grotesk, JetBrains Mono, Noto Sans), installed packs and the system
/// fonts. `query` is text the name contains, `category` one of `sans-serif`, `serif`,
/// `display`, `handwriting`, `monospace`, `emoji`, `other`; `source` one of `project`,
/// `bundled`, `pack`, `system`. Use a listed `family` in `text.set_style{style:{font:{family}}}`.
/// An unknown family renders with a documented fallback (Inter, else Noto Sans); `warnings`
/// names such text. The system scan runs in the background: `scanning` says when it is not
/// done.
#[query(
    name = "font.list",
    summary = "List font families (project, bundled, system) by name, category or source",
    mcp = "catalog"
)]
pub struct FontList {
    /// Text the family name contains (ignoring case).
    pub query: Option<String>,
    /// Only this category.
    pub category: Option<FontCategoryKind>,
    /// Only this source.
    pub source: Option<FontSourceKind>,
    /// Most families to return (default 100, at most 500).
    pub limit: Option<u32>,
}

/// `font.list` against an explicit catalog snapshot (the query uses the process's).
///
/// # Errors
/// `Invalid` for a `limit` of 0 or over [`MAX_LIST_LIMIT`].
pub fn run_list(
    params: &FontList,
    doc: &Project,
    base: &FontDb,
    scanning: bool,
) -> Result<FontListOutput, CmdError> {
    let limit = params.limit.unwrap_or(DEFAULT_LIST_LIMIT);
    if limit == 0 || limit > MAX_LIST_LIMIT {
        return Err(CmdError::invalid(
            "/limit",
            format!("limit must be 1 to {MAX_LIST_LIMIT}"),
        ));
    }
    let filter = ListFilter {
        query: params.query.clone(),
        category: params.category,
        source: params.source,
    };
    let pf = project_fonts(doc, base, None);
    let mut rows = list_fonts(doc, &pf.db, &filter);
    let total = u32::try_from(rows.len()).unwrap_or(u32::MAX);
    rows.truncate(limit as usize);
    let mut warnings = pf.warnings;
    warnings.extend(text_font_warnings(doc, &pf.db));
    Ok(FontListOutput {
        fonts: rows,
        total,
        scanning,
        warnings,
    })
}

impl Query for FontList {
    type Output = FontListOutput;

    fn run(&self, ctx: &QueryCtx<'_>) -> Result<FontListOutput, CmdError> {
        let catalog = catalog();
        run_list(self, ctx.doc(), &catalog.snapshot(), catalog.is_scanning())
    }
}

// ----- font.get --------------------------------------------------------------------------------------

/// Result of `font.get`.
#[wire]
pub struct FontGetOutput {
    /// The family that was asked for.
    pub requested: String,
    /// `true` when nobody has that family and the documented fallback answered.
    pub fallback: bool,
    /// The face it resolves to.
    pub font: FontDetail,
}

/// Resolves a font request the way the renderer does and shows the face it lands on, with its
/// licence and embedding flags. `weight` defaults to 400 and `italic` to false. The family may
/// be one of `font.list`, a project font, or a generic name (`sans-serif`, `serif`,
/// `monospace`, `cursive`, `fantasy`). When nobody has the family, `fallback` is true and the
/// face is the documented fallback (Inter, else Noto Sans, else the first font known).
#[query(
    name = "font.get",
    summary = "Resolve a font request to a face; shows its licence and embedding flags",
    mcp = "catalog"
)]
pub struct FontGet {
    /// Family name.
    pub family: String,
    /// Weight, 1 to 1000 (default 400).
    pub weight: Option<u16>,
    /// Italic or oblique (default false).
    pub italic: Option<bool>,
}

/// `font.get` against an explicit catalog snapshot.
///
/// # Errors
/// `Invalid` for an empty family or a weight outside 1 to 1000, `NotFound` when no font is
/// known at all.
pub fn run_get(params: &FontGet, doc: &Project, base: &FontDb) -> Result<FontGetOutput, CmdError> {
    if params.family.trim().is_empty() || params.family.chars().any(char::is_control) {
        return Err(CmdError::invalid(
            "/family",
            "the family must be a non-empty name",
        ));
    }
    let weight = params.weight.unwrap_or(400);
    if !(1..=1000).contains(&weight) {
        return Err(CmdError::invalid("/weight", "the weight must be 1 to 1000"));
    }
    let pf = project_fonts(doc, base, None);
    let Some(r) = pf
        .db
        .resolve_detailed(&params.family, weight, params.italic.unwrap_or(false))
    else {
        return Err(CmdError::invalid(
            "/family",
            "no fonts are available yet (the system scan is still running and no bundled fonts were found)",
        ));
    };
    let face = pf
        .db
        .face(r.id)
        .ok_or_else(|| CmdError::internal("a resolved font has no face"))?;
    let data = pf
        .db
        .data(r.id)
        .ok_or_else(|| CmdError::internal("the font file cannot be read"))?;
    let meta = parse_meta(&data).map_err(|e| CmdError::internal(e.to_string()))?;
    let asset = (face.source == FontSource::Project).then(|| content_hash(&data));
    let detail = detail_of(&meta, face.source, face.category, face.path, asset);
    Ok(FontGetOutput {
        requested: params.family.clone(),
        fallback: r.fallback,
        font: detail,
    })
}

impl Query for FontGet {
    type Output = FontGetOutput;

    fn run(&self, ctx: &QueryCtx<'_>) -> Result<FontGetOutput, CmdError> {
        run_get(self, ctx.doc(), &catalog().snapshot())
    }
}

// ----- font.import -----------------------------------------------------------------------------------

/// Result of `font.import`.
#[wire]
pub struct FontImportOutput {
    /// `false` when the project already had this file (same content): nothing changed.
    pub added: bool,
    /// The project asset's key: the content hash.
    pub asset: String,
    /// What the font says about itself, including its licence and embedding flags.
    pub font: FontDetail,
}

/// Adds a font file (`.ttf`, `.otf`, `.ttc`, `.otc`, at most 64 MB) to the project so text can
/// use its family on any machine that has the project. Shows the font's licence and embedding
/// flags in `font`, with `notes` when the licence is not one we recognise or restricts
/// embedding. The same file imported twice is one asset. The file is referenced where it is;
/// `project.collect` and `project.archive` copy it into the copy's `fonts/` folder. Use the
/// family with `text.set_style`.
#[command(
    name = "font.import",
    summary = "Add a font file to the project; shows its licence and embedding flags",
    undoable,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct FontImport {
    /// Absolute path of the font file.
    pub path: String,
}

struct Parsed {
    asset: FontAsset,
    meta: FontMeta,
}

impl FontImport {
    fn parse(&self) -> Result<Parsed, CmdError> {
        check_abs_path("/path", &self.path)?;
        let path = Path::new(&self.path);
        let ext_ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "ttf" | "otf" | "ttc" | "otc"
            )
        });
        if !ext_ok {
            return Err(CmdError::invalid(
                "/path",
                "a font file ends in .ttf, .otf, .ttc or .otc",
            ));
        }
        // The font file's path goes in `quoted`, never in the message (#347).
        let quote = |e: CmdError| e.quoting(QuotedText::path(&self.path));
        let meta = fs::metadata(path).map_err(|e| {
            quote(CmdError::invalid(
                "/path",
                format!("cannot read the file: {e}"),
            ))
        })?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_FONT_FILE_BYTES {
            return Err(quote(CmdError::invalid(
                "/path",
                format!("not a font file of up to {} MB", MAX_FONT_FILE_BYTES >> 20),
            )));
        }
        let bytes = fs::read(path).map_err(|e| {
            quote(CmdError::invalid(
                "/path",
                format!("cannot read the file: {e}"),
            ))
        })?;
        let font = parse_meta(&bytes).map_err(|e| {
            quote(CmdError::invalid(
                "/path",
                format!("not a usable font: {e}"),
            ))
        })?;
        if font.face.family.trim().is_empty() {
            return Err(CmdError::invalid("/path", "the font has no family name"));
        }
        let hash = content_hash(&bytes);
        debug_assert_eq!(hash.len(), FONT_HASH_LEN);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("font.ttf")
            .to_owned();
        let asset = FontAsset {
            hash,
            family: font.face.family.clone(),
            style: style_kind(font.face.style),
            weight: font.face.weight.clamp(1, 1000),
            weight_min: font
                .face
                .weight_min
                .clamp(1, 1000)
                .min(font.face.weight.clamp(1, 1000)),
            weight_max: font
                .face
                .weight_max
                .clamp(1, 1000)
                .max(font.face.weight.clamp(1, 1000)),
            variable: font.face.variable,
            file_name,
            size: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
            path_abs: Some(self.path.clone()),
            path_rel: None,
            license: font.spdx.clone(),
            embedding: embedding_kind(font.embedding),
        };
        if let Some(reason) = asset.problem() {
            return Err(CmdError::invalid(
                "/path",
                format!("the font cannot be added: {reason}"),
            ));
        }
        Ok(Parsed { asset, meta: font })
    }
}

impl Command for FontImport {
    type Output = FontImportOutput;

    fn validate(&self, ctx: &QueryCtx<'_>) -> Result<(), CmdError> {
        let parsed = self.parse()?;
        let doc = ctx.doc();
        if !doc.assets.fonts.contains_key(&parsed.asset.hash)
            && doc.assets.fonts.len() >= MAX_FONT_ASSETS
        {
            return Err(CmdError::invalid(
                "/path",
                format!("a project carries at most {MAX_FONT_ASSETS} font files"),
            ));
        }
        Ok(())
    }

    fn apply(&self, tx: &mut Tx<'_>) -> Result<FontImportOutput, CmdError> {
        let Parsed { asset, meta } = self.parse()?;
        let key = asset.hash.clone();
        let present = tx.doc().assets.fonts.contains_key(&key);
        if !present {
            if tx.doc().assets.fonts.len() >= MAX_FONT_ASSETS {
                return Err(CmdError::invalid(
                    "/path",
                    format!("a project carries at most {MAX_FONT_ASSETS} font files"),
                ));
            }
            tx.update(|doc| {
                doc.assets.fonts.insert(key.clone(), asset.clone());
                Ok(())
            })?;
        }
        let category = cutweave_text::fonts::category_of(
            &asset.family,
            FontSource::Project,
            meta.face.monospaced,
        );
        Ok(FontImportOutput {
            added: !present,
            asset: key.clone(),
            font: detail_of(
                &meta,
                FontSource::Project,
                category,
                asset.path_abs.clone(),
                Some(key),
            ),
        })
    }
}
