// SPDX-License-Identifier: GPL-3.0-or-later
//! The contribution kinds of manifest v0 ([`ContributionKind`]) and the L0 validators of their
//! files: each kind's file is TOML or JSON, and its head (`id`, `name`, `description`, `tags`
//! and the kind's discriminator) must match the kind's JSON Schema ([`kind_schema`]).
//!
//! The schemas are open (`additionalProperties` allowed): the work package that owns a kind
//! specifies the rest of its file and tightens the schema (see [`ContributionKind::owner`]).

use std::path::Path;

use cutweave_commands::wire;
use schemars::{JsonSchema, generate::SchemaSettings};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{
    diagnostic::{Diagnostic, DiagnosticCode},
    ids::ContributionId,
    spans::{Key, TomlSpans, json_key_offset},
};

/// What a plugin contributes (the `[[contributes.<table>]]` tables of manifest v0).
#[wire]
#[derive(Copy, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ContributionKind {
    /// A GPU effect, transition, generator or blend mode (L1, `effect.toml` + WGSL).
    Effect,
    /// A programmable composition: motion graphics, a text animation (L1.5,
    /// `composition.toml`).
    Composition,
    /// A caption style (L0 data, optionally with a composition; `caption-style.toml`).
    CaptionStyle,
    /// A text preset: style, animations and sample text (L0, `text-preset.json`).
    TextPreset,
    /// An asset pack: stickers, overlays, music, sound effects, emoji, fonts, LUTs (L0,
    /// `pack.toml`).
    Pack,
    /// A clip in/out/combo animation preset (L0, `clip-anim.toml`).
    ClipAnimation,
    /// A colour filter: a LUT or a recipe (L0, `filter.toml`).
    Filter,
}

impl ContributionKind {
    /// Every kind, in manifest order.
    pub const ALL: [ContributionKind; 7] = [
        ContributionKind::Effect,
        ContributionKind::Composition,
        ContributionKind::CaptionStyle,
        ContributionKind::TextPreset,
        ContributionKind::Pack,
        ContributionKind::ClipAnimation,
        ContributionKind::Filter,
    ];

    /// The wire name (`effect`, `caption_style`, …).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            ContributionKind::Effect => "effect",
            ContributionKind::Composition => "composition",
            ContributionKind::CaptionStyle => "caption_style",
            ContributionKind::TextPreset => "text_preset",
            ContributionKind::Pack => "pack",
            ContributionKind::ClipAnimation => "clip_animation",
            ContributionKind::Filter => "filter",
        }
    }

    /// The manifest table (`[[contributes.effects]]`).
    #[must_use]
    pub const fn table(self) -> &'static str {
        match self {
            ContributionKind::Effect => "effects",
            ContributionKind::Composition => "compositions",
            ContributionKind::CaptionStyle => "caption_styles",
            ContributionKind::TextPreset => "text_presets",
            ContributionKind::Pack => "packs",
            ContributionKind::ClipAnimation => "clip_animations",
            ContributionKind::Filter => "filters",
        }
    }

    /// The plugin layer of arch §15: `L0` (data), `L1` (GPU effects) or `L1.5` (compositions).
    #[must_use]
    pub const fn layer(self) -> &'static str {
        match self {
            ContributionKind::Effect => "L1",
            ContributionKind::Composition => "L1.5",
            _ => "L0",
        }
    }

    /// The file extensions a contribution file of this kind may have.
    #[must_use]
    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            ContributionKind::TextPreset => &["json"],
            _ => &["toml"],
        }
    }

    /// The conventional file name.
    #[must_use]
    pub const fn file_name(self) -> &'static str {
        match self {
            ContributionKind::Effect => "effect.toml",
            ContributionKind::Composition => "composition.toml",
            ContributionKind::CaptionStyle => "caption-style.toml",
            ContributionKind::TextPreset => "text-preset.json",
            ContributionKind::Pack => "pack.toml",
            ContributionKind::ClipAnimation => "clip-anim.toml",
            ContributionKind::Filter => "filter.toml",
        }
    }

    /// The work package that specifies the full file format.
    #[must_use]
    pub const fn owner(self) -> &'static str {
        match self {
            ContributionKind::Effect => "WP-4A.01",
            ContributionKind::Composition => "WP-3B.05",
            ContributionKind::CaptionStyle => "WP-3E.03",
            ContributionKind::TextPreset => "WP-3C.05",
            ContributionKind::Pack => "WP-3G.01",
            ContributionKind::ClipAnimation => "WP-4E.01",
            ContributionKind::Filter => "WP-4D.01",
        }
    }

    /// The kind whose manifest table is `table`.
    #[must_use]
    pub fn from_table(table: &str) -> Option<ContributionKind> {
        ContributionKind::ALL
            .into_iter()
            .find(|k| k.table() == table)
    }
}

/// The head every contribution file may have.
struct Head {
    id: Option<ContributionId>,
    name: Option<String>,
    description: Option<String>,
    tags: Option<Vec<String>>,
}

/// Defines a contribution file's v0 schema: the common head plus the kind's own optional
/// fields (no `#[serde(flatten)]`, which would lose the position of an error).
macro_rules! kind_file {
    ($(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Deserialize, JsonSchema)]
        struct $name {
            /// The contribution id; when present it must equal the manifest entry's `id`.
            #[serde(default)]
            id: Option<ContributionId>,
            /// The name shown in the app (1 to 64 characters).
            #[serde(default)]
            #[schemars(length(min = 1, max = 64))]
            name: Option<String>,
            /// One or two sentences for the browser and for agents.
            #[serde(default)]
            #[schemars(length(max = 1000))]
            description: Option<String>,
            /// Search tags (`blur`, `glitch`, `retro`).
            #[serde(default)]
            tags: Option<Vec<String>>,
            $(
                $(#[$fmeta])*
                #[serde(default)]
                $field: Option<$ty>,
            )*
        }

        impl $name {
            /// The head, and the kind's discriminator as its wire name.
            fn split(self) -> (Head, Option<String>) {
                let subkind: Option<String> = None;
                $(let subkind = subkind.or_else(|| self.$field.and_then(variant_name));)*
                (
                    Head {
                        id: self.id,
                        name: self.name,
                        description: self.description,
                        tags: self.tags,
                    },
                    subkind,
                )
            }
        }
    };
}

/// An effect's kind (`effect.toml` `kind`, WP-4A.01).
#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum EffectKind {
    Effect,
    Transition,
    Generator,
    Blend,
}

/// A pack's kind (`pack.toml` `kind`, WP-3G.01).
#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum PackKind {
    Sticker,
    Overlay,
    Music,
    Sfx,
    Emoji,
    Font,
    Lut,
}

/// A clip animation's slot (`clip-anim.toml` `slot`, WP-4E.01).
#[derive(Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
enum AnimSlot {
    In,
    Out,
    Combo,
}

kind_file! {
    /// `effect.toml` (head; WP-4A.01 specifies params, inputs and passes).
    EffectFile {
        /// `effect` (the default), `transition`, `generator` or `blend`.
        kind: EffectKind,
    }
}

kind_file! {
    /// `pack.toml` (head; WP-3G.01 specifies the items).
    PackFile {
        /// What the pack holds.
        kind: PackKind,
    }
}

kind_file! {
    /// `clip-anim.toml` (head; WP-4E.01 specifies the tracks).
    ClipAnimationFile {
        /// Where the animation plays: `in`, `out` or `combo`.
        slot: AnimSlot,
    }
}

kind_file! {
    /// A contribution file whose v0 schema is the head alone.
    HeadFile {}
}

/// What the registry keeps from a valid contribution file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FileInfo {
    pub(crate) name: Option<String>,
    pub(crate) description: Option<String>,
    pub(crate) tags: Vec<String>,
    /// The kind's discriminator (effect `kind`, pack `kind`, clip animation `slot`).
    pub(crate) subkind: Option<String>,
}

fn variant_name<T: Serialize>(value: T) -> Option<String> {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
}

/// The JSON Schema of `kind`'s contribution file (draft 2020-12).
#[must_use]
pub fn kind_schema(kind: ContributionKind) -> Value {
    let generator = SchemaSettings::draft2020_12().into_generator();
    let mut schema = match kind {
        ContributionKind::Effect => generator.into_root_schema_for::<EffectFile>(),
        ContributionKind::Pack => generator.into_root_schema_for::<PackFile>(),
        ContributionKind::ClipAnimation => generator.into_root_schema_for::<ClipAnimationFile>(),
        _ => generator.into_root_schema_for::<HeadFile>(),
    }
    .to_value();
    if let Value::Object(map) = &mut schema {
        map.insert(
            "title".into(),
            Value::String(format!("{} ({})", kind.file_name(), kind.layer())),
        );
        map.insert(
            "description".into(),
            Value::String(format!(
                "Head of a contribution file of kind `{}` (manifest v0, WP-3B.01). Other keys \
                 are allowed: {} specifies the full format.",
                kind.name(),
                kind.owner()
            )),
        );
    }
    schema
}

/// Every kind's schema, by kind name.
#[must_use]
pub fn kind_schemas() -> Value {
    let kinds: serde_json::Map<String, Value> = ContributionKind::ALL
        .into_iter()
        .map(|k| (k.name().to_owned(), kind_schema(k)))
        .collect();
    serde_json::json!({
        "title": "Cutweave plugin contribution files (v0)",
        "description": "The JSON Schema of each contribution kind's file head, by kind (docs/reference/plugin-manifest.md).",
        "kinds": kinds,
    })
}

/// A JSON error's position as a diagnostic position.
fn json_at(d: Diagnostic, e: &serde_json::Error) -> Diagnostic {
    d.at(
        u32::try_from(e.line()).unwrap_or(u32::MAX),
        u32::try_from(e.column()).unwrap_or(u32::MAX),
    )
}

/// Parses `source` (the text of `file`) as `T` by the file's format. Returns the value and the
/// byte offset of its top-level `id` value (for a later mismatch), or the problem with its
/// position.
fn parse_as<T: DeserializeOwned>(
    file: &Path,
    source: &str,
    json: bool,
) -> Result<(T, Option<usize>), Diagnostic> {
    if json {
        let value: Value = serde_json::from_str(source).map_err(|e| {
            json_at(
                Diagnostic::error(DiagnosticCode::Syntax, file, format!("not valid JSON: {e}")),
                &e,
            )
        })?;
        if !value.is_object() {
            return Err(Diagnostic::error(
                DiagnosticCode::Schema,
                file,
                "the file must be a JSON object",
            )
            .at(1, 1));
        }
        let parsed = serde_json::from_str::<T>(source).map_err(|e| {
            json_at(
                Diagnostic::error(DiagnosticCode::Schema, file, e.to_string()),
                &e,
            )
        })?;
        Ok((parsed, json_key_offset(source, "id")))
    } else {
        let spans = TomlSpans::parse(source);
        let parsed = toml::from_str::<T>(source).map_err(|e| {
            let (code, message) = if spans.is_none() {
                (
                    DiagnosticCode::Syntax,
                    format!("not valid TOML: {}", e.message()),
                )
            } else {
                (DiagnosticCode::Schema, e.message().to_owned())
            };
            let d = Diagnostic::error(code, file, message);
            match e.span() {
                Some(span) => d.at_offset(source, span.start),
                None => d,
            }
        })?;
        let id_at = spans
            .as_ref()
            .and_then(|s| s.span(&[Key::Field("id")]))
            .map(|r| r.start);
        Ok((parsed, id_at))
    }
}

/// Validates the contribution file `file` (text `source`) of a `kind` contribution declared
/// with `id`.
pub(crate) fn validate_file(
    kind: ContributionKind,
    id: &ContributionId,
    file: &Path,
    source: &str,
) -> Result<FileInfo, Diagnostic> {
    let json = file
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let ((head, subkind), id_at) = match kind {
        ContributionKind::Effect => {
            let (f, at) = parse_as::<EffectFile>(file, source, json)?;
            (f.split(), at)
        }
        ContributionKind::Pack => {
            let (f, at) = parse_as::<PackFile>(file, source, json)?;
            (f.split(), at)
        }
        ContributionKind::ClipAnimation => {
            let (f, at) = parse_as::<ClipAnimationFile>(file, source, json)?;
            (f.split(), at)
        }
        _ => {
            let (f, at) = parse_as::<HeadFile>(file, source, json)?;
            (f.split(), at)
        }
    };
    if let Some(own) = &head.id
        && own != id
    {
        let d = Diagnostic::error(
            DiagnosticCode::IdMismatch,
            file,
            format!(
                "the file says `id = \"{own}\"` but its manifest entry is `{id}`; make them the same"
            ),
        )
        .with_key("id");
        return Err(match id_at {
            Some(offset) => d.at_offset(source, offset),
            None => d,
        });
    }
    Ok(FileInfo {
        name: head.name,
        description: head.description,
        tags: head.tags.unwrap_or_default(),
        subkind,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn id(s: &str) -> ContributionId {
        ContributionId::parse(s).unwrap()
    }

    #[test]
    fn tables_and_names_round_trip() {
        for kind in ContributionKind::ALL {
            assert_eq!(ContributionKind::from_table(kind.table()), Some(kind));
            let json = serde_json::to_value(kind).unwrap();
            assert_eq!(json, kind.name());
            assert!(
                kind.extensions()
                    .iter()
                    .any(|e| kind.file_name().ends_with(e))
            );
        }
    }

    #[test]
    fn heads_are_checked_with_positions() {
        let file = Path::new("blur/effect.toml");
        let info = validate_file(
            ContributionKind::Effect,
            &id("cutweave.fx.blur"),
            file,
            "id = \"cutweave.fx.blur\"\nname = \"Blur\"\nkind = \"transition\"\n[params]\nx = 1\n",
        )
        .unwrap();
        assert_eq!(info.name.as_deref(), Some("Blur"));
        assert_eq!(info.subkind.as_deref(), Some("transition"));

        let err = validate_file(
            ContributionKind::Effect,
            &id("cutweave.fx.blur"),
            file,
            "name = \"Blur\"\nkind = \"wipe\"\n",
        )
        .unwrap_err();
        assert_eq!((err.code, err.line), (DiagnosticCode::Schema, Some(2)));
        assert!(err.message.contains("wipe"), "{}", err.message);

        let err = validate_file(
            ContributionKind::Effect,
            &id("cutweave.fx.blur"),
            file,
            "\n\nid = \"cutweave.fx.other\"\n",
        )
        .unwrap_err();
        assert_eq!((err.code, err.line), (DiagnosticCode::IdMismatch, Some(3)));

        let err = validate_file(
            ContributionKind::Filter,
            &id("cutweave.flt.warm"),
            Path::new("warm/filter.toml"),
            "name = \"Warm\nlut = 1\n",
        )
        .unwrap_err();
        assert_eq!((err.code, err.line), (DiagnosticCode::Syntax, Some(1)));
    }

    #[test]
    fn json_files_report_lines_too() {
        let file = Path::new("p/text-preset.json");
        let ok = validate_file(
            ContributionKind::TextPreset,
            &id("cutweave.txp.clean-bold"),
            file,
            "{\"id\": \"cutweave.txp.clean-bold\", \"name\": \"Clean Bold\", \"style\": {}}",
        )
        .unwrap();
        assert_eq!(ok.name.as_deref(), Some("Clean Bold"));
        let err = validate_file(
            ContributionKind::TextPreset,
            &id("cutweave.txp.clean-bold"),
            file,
            "{\n  \"name\": \"Clean Bold\",\n  \"tags\": \"bold\"\n}",
        )
        .unwrap_err();
        assert_eq!((err.code, err.line), (DiagnosticCode::Schema, Some(3)));
        let err = validate_file(
            ContributionKind::TextPreset,
            &id("cutweave.txp.clean-bold"),
            file,
            "{\n  \"name\": \"Clean Bold\",\n  \"id\": \"cutweave.txp.other\"\n}",
        )
        .unwrap_err();
        assert_eq!((err.code, err.line), (DiagnosticCode::IdMismatch, Some(3)));
        let err = validate_file(
            ContributionKind::TextPreset,
            &id("cutweave.txp.clean-bold"),
            file,
            "{\n  \"name\": \"Clean Bold\",,\n}",
        )
        .unwrap_err();
        assert_eq!((err.code, err.line), (DiagnosticCode::Syntax, Some(2)));
    }
}
