// SPDX-License-Identifier: GPL-3.0-or-later
//! Discovery: the plugin folders under each [`PluginRoot`] (the bundled `plugins/` folder and
//! the user's plugin folder), and loading one folder: its manifest, then each contribution's
//! file.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use cutweave_commands::wire;
use cutweave_model::PluginRef;

use crate::{
    diagnostic::{Diagnostic, DiagnosticCode},
    kinds::{ContributionKind, validate_file},
    manifest::{
        ContributionDecl, MANIFEST_FILE, MAX_MANIFEST_BYTES, Manifest, locate_entry, parse_manifest,
    },
    registry::Contribution,
    spans::{Key, TomlSpans},
};

/// Largest contribution file read, in bytes (its head is checked; assets it names are not
/// read).
pub const MAX_CONTRIBUTION_BYTES: u64 = 4 * 1024 * 1024;

/// Where a plugin folder was found.
#[wire]
#[derive(Copy, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PluginSource {
    /// The `plugins/` folder that ships with Cutweave (first-party content).
    Bundled,
    /// The user's plugin folder.
    User,
}

/// A folder whose subfolders are plugins.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginRoot {
    /// The folder.
    pub path: PathBuf,
    /// Bundled or the user's.
    pub source: PluginSource,
}

impl PluginRoot {
    /// The bundled plugins folder.
    #[must_use]
    pub fn bundled(path: impl Into<PathBuf>) -> PluginRoot {
        PluginRoot {
            path: path.into(),
            source: PluginSource::Bundled,
        }
    }

    /// The user's plugin folder.
    #[must_use]
    pub fn user(path: impl Into<PathBuf>) -> PluginRoot {
        PluginRoot {
            path: path.into(),
            source: PluginSource::User,
        }
    }
}

/// The plugin folders directly inside `root`: every subfolder (not starting with `.`) that has
/// a `cutweave-plugin.toml`, by folder name. A root that does not exist has none (a user who
/// installed nothing yet); one that cannot be read is an error.
pub(crate) fn plugin_dirs(root: &PluginRoot) -> Result<Vec<PathBuf>, Diagnostic> {
    let entries = match fs::read_dir(&root.path) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(Diagnostic::error(
                DiagnosticCode::Io,
                &root.path,
                format!("cannot read the plugin folder: {e}"),
            ));
        }
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| root.path.join(e.file_name()))
        .filter(|dir| dir.is_dir() && dir.join(MANIFEST_FILE).is_file())
        .collect();
    dirs.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(dirs)
}

/// What loading one plugin folder found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Loaded {
    pub(crate) manifest: Option<Manifest>,
    /// The `id` the manifest text gives, also when it does not parse (to name the folder).
    pub(crate) raw_id: Option<String>,
    /// The contributions whose entry and file are valid, in manifest order.
    pub(crate) contributions: Vec<Contribution>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// Reads a text file of at most `max` bytes, without a leading byte-order mark.
fn read_text(file: &Path, max: u64) -> Result<String, Diagnostic> {
    let io_error = |e: io::Error| {
        Diagnostic::error(
            DiagnosticCode::Io,
            file,
            format!("cannot read the file: {e}"),
        )
    };
    let len = fs::metadata(file).map_err(io_error)?.len();
    if len > max {
        return Err(Diagnostic::error(
            DiagnosticCode::TooLarge,
            file,
            format!("the file is {len} bytes; at most {max} are read"),
        ));
    }
    let bytes = fs::read(file).map_err(io_error)?;
    let text = String::from_utf8(bytes).map_err(|e| {
        Diagnostic::error(
            DiagnosticCode::Syntax,
            file,
            format!("the file is not UTF-8 text ({e})"),
        )
    })?;
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    })
}

/// Loads the plugin folder `dir`.
pub(crate) fn load_dir(dir: &Path) -> Loaded {
    let manifest_file = dir.join(MANIFEST_FILE);
    let mut out = Loaded {
        manifest: None,
        raw_id: None,
        contributions: Vec::new(),
        diagnostics: Vec::new(),
    };
    let source = match read_text(&manifest_file, MAX_MANIFEST_BYTES) {
        Ok(source) => source,
        Err(d) => {
            out.diagnostics.push(d);
            return out;
        }
    };
    out.raw_id = TomlSpans::parse(&source).and_then(|s| s.top_string("id").map(str::to_owned));
    let manifest = match parse_manifest(&manifest_file, &source) {
        Ok(m) => m,
        Err(problems) => {
            out.diagnostics.extend(problems);
            return out;
        }
    };
    let canonical_dir = fs::canonicalize(dir).ok();
    let spans = TomlSpans::parse(&source);
    for (kind, index, decl) in manifest.contributes.iter() {
        let entry = Entry {
            dir,
            canonical_dir: canonical_dir.as_deref(),
            manifest_file: &manifest_file,
            manifest_source: &source,
            manifest: &manifest,
            kind,
            index,
            decl,
        };
        match entry.load() {
            Ok(mut c) => {
                c.id_at = spans
                    .as_ref()
                    .and_then(|s| {
                        s.span(&[
                            Key::Field("contributes"),
                            Key::Field(kind.table()),
                            Key::Index(index),
                            Key::Field("id"),
                        ])
                    })
                    .map(|span| crate::diagnostic::line_column(&source, span.start));
                out.contributions.push(c);
            }
            Err(d) => out.diagnostics.push(d),
        }
    }
    if manifest.contributes.is_empty() {
        out.diagnostics.push(Diagnostic::warning(
            DiagnosticCode::Empty,
            &manifest_file,
            "the plugin contributes nothing: add a [[contributes.<kind>]] table",
        ));
    }
    out.manifest = Some(manifest);
    out
}

/// One manifest entry being loaded.
struct Entry<'a> {
    dir: &'a Path,
    canonical_dir: Option<&'a Path>,
    manifest_file: &'a Path,
    manifest_source: &'a str,
    manifest: &'a Manifest,
    kind: ContributionKind,
    index: usize,
    decl: &'a ContributionDecl,
}

impl Entry<'_> {
    /// An error about the entry's `path`, at its position in the manifest.
    fn path_error(&self, code: DiagnosticCode, message: String) -> Diagnostic {
        locate_entry(
            Diagnostic::error(code, self.manifest_file, message),
            self.manifest_source,
            self.kind,
            self.index,
            "path",
        )
    }

    fn load(&self) -> Result<Contribution, Diagnostic> {
        let decl = self.decl;
        let kind = self.kind;
        let ext_ok = decl.path.extension().is_some_and(|e| {
            kind.extensions()
                .iter()
                .any(|want| e.eq_ignore_ascii_case(want))
        });
        if !ext_ok {
            return Err(self.path_error(
                DiagnosticCode::Path,
                format!(
                    "`{}` is not a {} file: name a `.{}` file (by convention `{}`)",
                    decl.path,
                    kind.name(),
                    kind.extensions().join("` or `."),
                    kind.file_name()
                ),
            ));
        }
        let file = decl.path.under(self.dir);
        match fs::metadata(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(self.path_error(
                    DiagnosticCode::MissingFile,
                    format!(
                        "`{}` does not exist in the plugin folder ({})",
                        decl.path,
                        file.display()
                    ),
                ));
            }
            Err(e) => {
                return Err(self.path_error(
                    DiagnosticCode::Io,
                    format!("cannot read `{}`: {e}", decl.path),
                ));
            }
            Ok(meta) if meta.is_dir() => {
                return Err(self.path_error(
                    DiagnosticCode::Path,
                    format!(
                        "`{}` is a folder: name the {} file in it (by convention `{}`)",
                        decl.path,
                        kind.name(),
                        kind.file_name()
                    ),
                ));
            }
            Ok(_) => {}
        }
        if let (Some(root), Ok(real)) = (self.canonical_dir, fs::canonicalize(&file))
            && !real.starts_with(root)
        {
            return Err(self.path_error(
                DiagnosticCode::Path,
                format!(
                    "`{}` leaves the plugin folder through a link; contribution files must be inside it",
                    decl.path
                ),
            ));
        }
        let source = read_text(&file, MAX_CONTRIBUTION_BYTES)?;
        let info = validate_file(kind, &decl.id, &file, &source)?;
        // A contribution id has the plugin-ref grammar and the version is positive, so this
        // holds; reported like any bad entry if it ever does not.
        let reference =
            PluginRef::new(decl.id.as_str(), Some(decl.version.get())).map_err(|e| {
                locate_entry(
                    Diagnostic::error(DiagnosticCode::Schema, self.manifest_file, e.to_string()),
                    self.manifest_source,
                    kind,
                    self.index,
                    "id",
                )
            })?;
        Ok(Contribution {
            kind,
            id: decl.id.clone(),
            version: decl.version,
            name: decl.name.clone().or(info.name),
            description: info.description,
            tags: if decl.tags.is_empty() {
                info.tags
            } else {
                decl.tags.clone()
            },
            subkind: info.subkind,
            plugin: self.manifest.id.clone(),
            plugin_version: self.manifest.version.clone(),
            path: decl.path.clone(),
            file,
            reference,
            id_at: None,
        })
    }
}
