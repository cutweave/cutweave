// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-plugin.toml`, manifest v0 ([`Manifest`]): the subset of research/07 §7 that
//! first-party content needs. Normative description: `docs/reference/plugin-manifest.md`; JSON
//! Schema: `schema/plugin-manifest.json` ([`manifest_schema`]).
//!
//! [`parse_manifest`] reports every problem as a [`Diagnostic`] with the manifest's path and
//! the line and column of the offending value: syntax errors and schema errors from the TOML
//! parser's spans, the checks after parsing (repeated ids) from toml's spanned document tree.

use std::{collections::BTreeMap, num::NonZeroU32, path::Path};

use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    diagnostic::{Diagnostic, DiagnosticCode},
    ids::{ContributionId, License, PluginId, PluginVersion, RelPath, VersionRequirement},
    kinds::ContributionKind,
    spans::{Key, TomlSpans, key_path},
};

/// The manifest file name every plugin folder has.
pub const MANIFEST_FILE: &str = "cutweave-plugin.toml";

/// The manifest format this version reads (`schema = 1`). Manifest v0 is format 1: additive
/// keys (Phase 6's permissions, WASM component, commands, panels) keep it; a breaking change
/// bumps it.
pub const MANIFEST_SCHEMA: u32 = 1;

/// The version of the plugin host API this build provides, which a manifest's `host_api`
/// requirement must match. `0.x` while the interfaces settle (WIT packages arrive in Phase 6).
pub const HOST_API: &str = "0.1.0";

/// The host API version as a semantic version.
#[must_use]
pub fn host_api_version() -> semver::Version {
    semver::Version::new(0, 1, 0)
}

/// Largest manifest read, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// Longest display name, in characters.
pub const MAX_NAME_CHARS: usize = 64;

/// Longest description, in characters.
pub const MAX_DESCRIPTION_CHARS: usize = 1000;

/// A plugin's manifest (`cutweave-plugin.toml`), format 1 ("manifest v0").
///
/// ```toml
/// schema = 1
/// id = "cutweave.fx-core"
/// name = "Core effects"
/// version = "1.0.0"
/// license = "GPL-3.0-or-later"
/// host_api = "^0.1"
///
/// [[contributes.effects]]
/// id = "cutweave.fx.gaussian-blur"
/// path = "effects/gaussian-blur/effect.toml"
/// ```
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "cutweave-plugin.toml (manifest v0)")]
#[non_exhaustive]
pub struct Manifest {
    /// The manifest format; this version of Cutweave reads `1`.
    #[schemars(range(min = 1, max = 1))]
    pub schema: u32,
    /// The plugin id, reverse-DNS style (`com.example.glitch-pack`); first-party plugins use
    /// `cutweave.*`. Also the plugin's namespace in project `custom` data.
    pub id: PluginId,
    /// The name shown in the app (1 to 64 characters).
    #[schemars(length(min = 1, max = 64))]
    pub name: String,
    /// The plugin version (semver). Projects pin it (`^version`).
    pub version: PluginVersion,
    /// The plugin's licence, an SPDX expression (required). First-party plugins are
    /// `GPL-3.0-or-later`; data may be `CC0-1.0` or `CC-BY-4.0` (ADR-0011).
    pub license: License,
    /// The host API versions the plugin works with, in Cargo's syntax (`^0.1`). This version
    /// of Cutweave provides host API `0.1.0`; a plugin whose requirement it does not meet is
    /// not loaded.
    pub host_api: VersionRequirement,
    /// One or two sentences about the plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(max = 1000))]
    pub description: Option<String>,
    /// Who made it (`"Name <email>"`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// Where its source lives (a URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// What the plugin contributes.
    #[serde(default, skip_serializing_if = "Contributes::is_empty")]
    pub contributes: Contributes,
}

/// The `[contributes]` table: one array of tables per kind (`[[contributes.effects]]`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct Contributes {
    /// GPU effects, transitions, generators and blend modes (L1; `effect.toml`, WP-4A.01).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<ContributionDecl>,
    /// Programmable compositions (L1.5; `composition.toml`, WP-3B.05).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compositions: Vec<ContributionDecl>,
    /// Caption styles (L0; `caption-style.toml`, WP-3E.03).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub caption_styles: Vec<ContributionDecl>,
    /// Text presets (L0; `text-preset.json`, WP-3C.05).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub text_presets: Vec<ContributionDecl>,
    /// Asset packs: stickers, overlays, music, sound effects, emoji, fonts, LUTs (L0;
    /// `pack.toml`, WP-3G.01).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs: Vec<ContributionDecl>,
    /// Clip in/out/combo animation presets (L0; `clip-anim.toml`, WP-4E.01).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clip_animations: Vec<ContributionDecl>,
    /// Colour filters (L0; `filter.toml`, WP-4D.01).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<ContributionDecl>,
}

impl Contributes {
    /// The entries of `kind`.
    #[must_use]
    pub fn of(&self, kind: ContributionKind) -> &[ContributionDecl] {
        match kind {
            ContributionKind::Effect => &self.effects,
            ContributionKind::Composition => &self.compositions,
            ContributionKind::CaptionStyle => &self.caption_styles,
            ContributionKind::TextPreset => &self.text_presets,
            ContributionKind::Pack => &self.packs,
            ContributionKind::ClipAnimation => &self.clip_animations,
            ContributionKind::Filter => &self.filters,
        }
    }

    /// Every entry with its kind and its index in the kind's table, in manifest order.
    pub fn iter(&self) -> impl Iterator<Item = (ContributionKind, usize, &ContributionDecl)> {
        ContributionKind::ALL.into_iter().flat_map(move |kind| {
            self.of(kind)
                .iter()
                .enumerate()
                .map(move |(i, decl)| (kind, i, decl))
        })
    }

    /// Whether it contributes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.iter().next().is_none()
    }
}

fn first_version() -> NonZeroU32 {
    NonZeroU32::MIN
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde's `skip_serializing_if` passes a reference
fn is_first_version(v: &NonZeroU32) -> bool {
    *v == NonZeroU32::MIN
}

/// One `[[contributes.<kind>]]` entry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ContributionDecl {
    /// The contribution id, unique among every installed plugin's contributions
    /// (`cutweave.fx.gaussian-blur`). Projects refer to it as `<id>@<version>`.
    pub id: ContributionId,
    /// The contribution's interface version (a positive integer, default 1). Bump it when a
    /// change would break projects that use it (a parameter renamed or removed): they then show
    /// a placeholder instead of using the new version wrongly.
    #[serde(default = "first_version", skip_serializing_if = "is_first_version")]
    pub version: NonZeroU32,
    /// The contribution's own file, relative to the plugin folder (`effects/blur/effect.toml`).
    pub path: RelPath,
    /// The name shown in the app; defaults to the file's `name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(length(min = 1, max = 64))]
    pub name: Option<String>,
    /// Search tags; default to the file's `tags`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// The JSON Schema of `cutweave-plugin.toml` (draft 2020-12).
#[must_use]
pub fn manifest_schema() -> Value {
    let mut schema = SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<Manifest>()
        .to_value();
    if let Value::Object(map) = &mut schema {
        map.insert(
            "description".into(),
            Value::String(
                "The plugin manifest `cutweave-plugin.toml`, format 1 (manifest v0, WP-3B.01; \
                 docs/reference/plugin-manifest.md). Written in TOML; this schema describes the \
                 parsed document."
                    .into(),
            ),
        );
    }
    schema
}

/// The problems of a display name, if any.
fn name_problem(name: &str) -> Option<String> {
    let chars = name.chars().count();
    if chars == 0 || chars > MAX_NAME_CHARS || name.trim() != name {
        Some(format!(
            "the name must be 1 to {MAX_NAME_CHARS} characters without leading or trailing spaces"
        ))
    } else if name.chars().any(char::is_control) {
        Some("the name must not contain control characters".into())
    } else {
        None
    }
}

/// A toml error as a diagnostic of `file` at the error's position.
fn toml_error(
    file: &Path,
    source: &str,
    code: DiagnosticCode,
    message: String,
    e: &toml::de::Error,
) -> Diagnostic {
    let d = Diagnostic::error(code, file, message);
    match e.span() {
        Some(span) => d.at_offset(source, span.start),
        None => d,
    }
}

/// Places diagnostics of one manifest at the keys they are about.
struct Locator<'a> {
    file: &'a Path,
    source: &'a str,
    spans: TomlSpans<'a>,
}

impl Locator<'_> {
    /// An error about `path`, at its position.
    fn error(&self, code: DiagnosticCode, message: String, path: &[Key<'_>]) -> Diagnostic {
        let d = Diagnostic::error(code, self.file, message).with_key(key_path(path));
        match self.spans.span(path) {
            Some(span) => d.at_offset(self.source, span.start),
            None => d,
        }
    }

    /// The format and the host API, checked before the full parse: a newer manifest may use
    /// keys this version does not know, and saying that is more useful than "unknown key".
    fn precheck(&self) -> Option<Diagnostic> {
        if let Some(schema) = self.spans.top_integer("schema")
            && schema != i64::from(MANIFEST_SCHEMA)
        {
            let message = if schema > i64::from(MANIFEST_SCHEMA) {
                format!(
                    "manifest format {schema} needs a newer Cutweave; this version reads `schema = {MANIFEST_SCHEMA}`"
                )
            } else {
                format!("unknown manifest format {schema}; write `schema = {MANIFEST_SCHEMA}`")
            };
            return Some(self.error(
                DiagnosticCode::UnsupportedSchema,
                message,
                &[Key::Field("schema")],
            ));
        }
        if let Some(req) = self.spans.top_string("host_api")
            && let Ok(req) = VersionRequirement::parse(req)
            && !req.matches(&host_api_version())
        {
            return Some(self.error(
                DiagnosticCode::HostApi,
                format!(
                    "the plugin needs host API `{}`, and this version of Cutweave provides \
                     {HOST_API}; update Cutweave or use a version of the plugin made for it",
                    req.as_str()
                ),
                &[Key::Field("host_api")],
            ));
        }
        None
    }

    /// The checks after parsing: names, the description length, repeated contribution ids.
    fn check(&self, manifest: &Manifest) -> Vec<Diagnostic> {
        let mut problems = Vec::new();
        if let Some(why) = name_problem(&manifest.name) {
            problems.push(self.error(DiagnosticCode::Schema, why, &[Key::Field("name")]));
        }
        if let Some(d) = &manifest.description
            && d.chars().count() > MAX_DESCRIPTION_CHARS
        {
            problems.push(self.error(
                DiagnosticCode::Schema,
                format!("the description must be at most {MAX_DESCRIPTION_CHARS} characters"),
                &[Key::Field("description")],
            ));
        }
        let mut seen: BTreeMap<&ContributionId, (ContributionKind, usize)> = BTreeMap::new();
        for (kind, i, decl) in manifest.contributes.iter() {
            let entry = |field| {
                [
                    Key::Field("contributes"),
                    Key::Field(kind.table()),
                    Key::Index(i),
                    Key::Field(field),
                ]
            };
            if let Some(name) = &decl.name
                && let Some(why) = name_problem(name)
            {
                problems.push(self.error(DiagnosticCode::Schema, why, &entry("name")));
            }
            if let Some(&(first_kind, first)) = seen.get(&decl.id) {
                problems.push(self.error(
                    DiagnosticCode::DuplicateContribution,
                    format!(
                        "`{}` is already contributed by contributes.{}[{first}]; every \
                         contribution needs its own id",
                        decl.id,
                        first_kind.table()
                    ),
                    &entry("id"),
                ));
            } else {
                seen.insert(&decl.id, (kind, i));
            }
        }
        problems
    }
}

/// Parses and checks the manifest `source` read from `file`.
///
/// Returns the manifest, or every problem that keeps it from loading (as errors with
/// positions). Checks after parsing: names, the description length and repeated contribution
/// ids; before it, the format and the host API requirement. The contribution files are
/// checked when the plugin folder is loaded.
pub fn parse_manifest(file: &Path, source: &str) -> Result<Manifest, Vec<Diagnostic>> {
    let Some(spans) = TomlSpans::parse(source) else {
        let Err(e) = toml::from_str::<toml::Table>(source) else {
            return Err(vec![Diagnostic::error(
                DiagnosticCode::Syntax,
                file,
                "not valid TOML",
            )]);
        };
        let message = format!("not valid TOML: {}", e.message());
        return Err(vec![toml_error(
            file,
            source,
            DiagnosticCode::Syntax,
            message,
            &e,
        )]);
    };
    let locator = Locator {
        file,
        source,
        spans,
    };
    if let Some(d) = locator.precheck() {
        return Err(vec![d]);
    }
    let manifest = toml::from_str::<Manifest>(source).map_err(|e| {
        vec![toml_error(
            file,
            source,
            DiagnosticCode::Schema,
            e.message().to_owned(),
            &e,
        )]
    })?;
    let problems = locator.check(&manifest);
    if problems.is_empty() {
        Ok(manifest)
    } else {
        Err(problems)
    }
}

/// The position of `contributes.<kind>[i].<field>` in the manifest `source`, as a diagnostic
/// of `file`.
pub(crate) fn locate_entry(
    d: Diagnostic,
    source: &str,
    kind: ContributionKind,
    index: usize,
    field: &str,
) -> Diagnostic {
    let path = [
        Key::Field("contributes"),
        Key::Field(kind.table()),
        Key::Index(index),
        Key::Field(field),
    ];
    let d = d.with_key(key_path(&path));
    match TomlSpans::parse(source).and_then(|s| s.span(&path)) {
        Some(span) => d.at_offset(source, span.start),
        None => d,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const GOOD: &str = r#"schema = 1
id = "cutweave.fx-core"
name = "Core effects"
version = "1.0.0"
license = "GPL-3.0-or-later"
host_api = "^0.1"

[[contributes.effects]]
id = "cutweave.fx.gaussian-blur"
path = "effects/gaussian-blur/effect.toml"

[[contributes.effects]]
id = "cutweave.fx.cross-dissolve"
version = 2
path = "effects/cross-dissolve/effect.toml"
name = "Cross dissolve"
"#;

    fn file() -> &'static Path {
        Path::new("fx-core/cutweave-plugin.toml")
    }

    fn one_error(source: &str) -> Diagnostic {
        let mut errors = parse_manifest(file(), source).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        errors.remove(0)
    }

    #[test]
    fn a_good_manifest_parses_and_round_trips() {
        let m = parse_manifest(file(), GOOD).unwrap();
        assert_eq!(m.id.as_str(), "cutweave.fx-core");
        assert_eq!(m.contributes.effects.len(), 2);
        assert_eq!(m.contributes.effects[0].version.get(), 1);
        assert_eq!(m.contributes.effects[1].version.get(), 2);
        let again = toml::to_string(&m).unwrap();
        assert_eq!(parse_manifest(file(), &again).unwrap(), m);
    }

    #[test]
    fn errors_carry_file_line_and_column() {
        let d = one_error(&GOOD.replace("license = \"GPL-3.0-or-later\"", "licence = \"MIT\""));
        assert_eq!(d.code, DiagnosticCode::Schema);
        assert_eq!(d.file, file().display().to_string());
        assert_eq!(d.line, Some(5), "{d}");
        assert!(d.message.contains("licence"), "{d}");

        let d = one_error(&GOOD.replace("\"cutweave.fx-core\"", "\"FX\""));
        assert_eq!(
            (d.code, d.line, d.column),
            (DiagnosticCode::Schema, Some(2), Some(6))
        );
        assert!(d.message.contains("plugin id"), "{d}");

        let d = one_error(&GOOD.replace("version = \"1.0.0\"", "version = \"1.0\""));
        assert_eq!(d.line, Some(4), "{d}");

        let d = one_error(&GOOD.replace(
            "path = \"effects/gaussian-blur/effect.toml\"",
            "path = \"../x.toml\"",
        ));
        assert_eq!(d.line, Some(10), "{d}");

        let d = one_error(&GOOD.replace("version = 2", "version = 0"));
        assert_eq!(d.line, Some(14), "{d}");

        let d = one_error("schema = 1\nid = \"a.b\nname = \"x\"\n");
        assert_eq!((d.code, d.line), (DiagnosticCode::Syntax, Some(2)), "{d}");

        let d = one_error(&GOOD.replace(
            "[[contributes.effects]]\nid = \"cutweave.fx.gaussian-blur\"",
            "[[contributes.panels]]\nid = \"cutweave.fx.gaussian-blur\"",
        ));
        assert_eq!(d.line, Some(8), "{d}");
        assert!(d.message.contains("panels"), "{d}");
    }

    #[test]
    fn checks_after_parsing_point_at_the_value() {
        let d = one_error(&GOOD.replace("cutweave.fx.cross-dissolve", "cutweave.fx.gaussian-blur"));
        assert_eq!(d.code, DiagnosticCode::DuplicateContribution);
        assert_eq!((d.line, d.column), (Some(13), Some(6)), "{d}");
        assert_eq!(d.key.as_deref(), Some("contributes.effects[1].id"));

        let d = one_error(&GOOD.replace("name = \"Core effects\"", "name = \" \""));
        assert_eq!((d.code, d.line), (DiagnosticCode::Schema, Some(3)), "{d}");
    }

    #[test]
    fn newer_formats_and_hosts_are_named_first() {
        let d = one_error(&GOOD.replace("schema = 1", "schema = 2\n[permissions]\nnet = []"));
        assert_eq!(
            (d.code, d.line),
            (DiagnosticCode::UnsupportedSchema, Some(1))
        );
        let d = one_error(&GOOD.replace("^0.1", "^1.0"));
        assert_eq!((d.code, d.line), (DiagnosticCode::HostApi, Some(6)));
        assert!(d.message.contains(HOST_API), "{d}");
    }

    #[test]
    fn the_schema_is_strict_where_the_parser_is() {
        let schema = manifest_schema();
        assert_eq!(schema["additionalProperties"], false);
        let required: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        for key in ["schema", "id", "name", "version", "license", "host_api"] {
            assert!(required.contains(&key), "{key} not required");
        }
    }
}
