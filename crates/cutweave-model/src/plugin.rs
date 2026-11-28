// SPDX-License-Identifier: GPL-3.0-or-later
//! What a project document says about plugins (WP-3B.01, arch §15): [`PluginRef`], the
//! reference by which an effect, transition, composition, caption style or preset names a
//! plugin contribution (`"cutweave.fx.gaussian-blur@1"`), and [`PluginPin`], the plugin
//! versions a project was made with (`Project::plugins`).
//!
//! The plugin manager itself (manifests, discovery, the contribution registry) is
//! `cutweave-plugins`; these types live here because the document holds them and this crate
//! must stay wasm32-clean and independent of the engine crates.

use std::{borrow::Cow, fmt, str::FromStr};

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Extra;

/// JSON Schema pattern of a plugin id or a contribution id: two or more lowercase
/// dot-separated segments of letters, digits, `-` and `_`, e.g. `cutweave.fx-core` or
/// `cutweave.fx.gaussian-blur` (the grammar of [`NAMESPACE_PATTERN`](crate::NAMESPACE_PATTERN),
/// so a plugin's id is also its `custom` namespace).
pub const PLUGIN_ID_PATTERN: &str = r"^[a-z0-9][a-z0-9_-]*(\.[a-z0-9][a-z0-9_-]*)+$";

/// JSON Schema pattern of a [`PluginRef`]: a contribution id, optionally followed by `@` and
/// the contribution's version (a positive integer).
pub const PLUGIN_REF_PATTERN: &str =
    r"^[a-z0-9][a-z0-9_-]*(\.[a-z0-9][a-z0-9_-]*)+(@[1-9][0-9]{0,8})?$";

/// Longest plugin or contribution id, in bytes (ids are ASCII).
pub const MAX_PLUGIN_ID_LEN: usize = 128;

/// Why a string is not a plugin id, a contribution id or a [`PluginRef`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum PluginRefError {
    /// The id part breaks the grammar.
    #[error(
        "`{0}` is not a valid id: use two or more lowercase dot-separated parts of letters, \
         digits, `-` and `_`, e.g. `cutweave.fx.gaussian-blur` (at most 128 characters)"
    )]
    Id(String),
    /// The part after `@` is not a positive integer.
    #[error(
        "`{0}` has a bad version after `@`: use a positive whole number, e.g. `cutweave.fx.gaussian-blur@1`"
    )]
    Version(String),
}

/// Whether `s` is a valid plugin or contribution id ([`PLUGIN_ID_PATTERN`], at most
/// [`MAX_PLUGIN_ID_LEN`] bytes).
#[must_use]
pub fn is_plugin_id(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_PLUGIN_ID_LEN {
        return false;
    }
    let mut parts = 0;
    for part in s.split('.') {
        let mut bytes = part.bytes();
        let Some(first) = bytes.next() else {
            return false;
        };
        if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
            return false;
        }
        if !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
            return false;
        }
        parts += 1;
    }
    parts >= 2
}

/// A reference to a plugin contribution: its id and, optionally, the version of its interface
/// (`"cutweave.fx.gaussian-blur@1"`). On the wire it is that string.
///
/// The version is the contribution's own (`version` of its `[[contributes.*]]` entry), not the
/// plugin's: a plugin bumps it when a change would break projects that use the contribution (a
/// parameter renamed or removed). A reference without a version means "whatever version is
/// installed"; documents store references with one, so a project made with version 1 shows a
/// placeholder instead of silently using an incompatible version 2.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, specta::Type)]
#[specta(type = String)]
pub struct PluginRef {
    id: String,
    version: Option<u32>,
}

impl PluginRef {
    /// A reference to `id` at `version` (`None`: any version).
    pub fn new(id: impl Into<String>, version: Option<u32>) -> Result<PluginRef, PluginRefError> {
        let id = id.into();
        if !is_plugin_id(&id) {
            return Err(PluginRefError::Id(id));
        }
        if version == Some(0) {
            return Err(PluginRefError::Version(format!("{id}@0")));
        }
        Ok(PluginRef { id, version })
    }

    /// Parses `"id"` or `"id@N"`.
    pub fn parse(s: &str) -> Result<PluginRef, PluginRefError> {
        match s.split_once('@') {
            None => PluginRef::new(s, None),
            Some((id, version)) => {
                let ok = !version.is_empty()
                    && version.len() <= 9
                    && version.bytes().all(|b| b.is_ascii_digit())
                    && !version.starts_with('0');
                if !is_plugin_id(id) {
                    return Err(PluginRefError::Id(id.to_owned()));
                }
                let version = ok
                    .then(|| version.parse::<u32>().ok())
                    .flatten()
                    .ok_or_else(|| PluginRefError::Version(s.to_owned()))?;
                PluginRef::new(id, Some(version))
            }
        }
    }

    /// The contribution id.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The contribution version, if the reference names one.
    #[must_use]
    pub const fn version(&self) -> Option<u32> {
        self.version
    }

    /// The same contribution at `version`.
    #[must_use]
    pub fn at_version(&self, version: u32) -> PluginRef {
        PluginRef {
            id: self.id.clone(),
            version: (version > 0).then_some(version),
        }
    }
}

impl fmt::Display for PluginRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.version {
            Some(v) => write!(f, "{}@{v}", self.id),
            None => f.write_str(&self.id),
        }
    }
}

impl FromStr for PluginRef {
    type Err = PluginRefError;

    fn from_str(s: &str) -> Result<PluginRef, PluginRefError> {
        PluginRef::parse(s)
    }
}

impl Serialize for PluginRef {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PluginRef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<PluginRef, D::Error> {
        let text = Cow::<str>::deserialize(d)?;
        PluginRef::parse(&text).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for PluginRef {
    fn schema_name() -> Cow<'static, str> {
        "PluginRef".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "description": "A plugin contribution: its id and, after `@`, its version (e.g. `cutweave.fx.gaussian-blur@1`); without `@` any installed version.",
            "type": "string",
            "pattern": PLUGIN_REF_PATTERN,
            "maxLength": MAX_PLUGIN_ID_LEN + 10
        })
    }
}

/// A plugin a project was made with (`Project::plugins`, keyed by plugin id): the version that
/// was installed when a command first used one of its contributions (arch §15, "pinned
/// versions recorded in the project").
///
/// Opening a project whose pinned plugin is not installed, or only in an incompatible version
/// (not `^version`), still opens it: the plugin shows as a placeholder (`plugin.list`, status
/// `missing`) and the engine sends `plugin.missing`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema, specta::Type)]
pub struct PluginPin {
    /// The plugin version (semver, e.g. `1.2.0`). Any version compatible with it (`^1.2.0`)
    /// satisfies the pin.
    pub version: String,
    /// The plugin's name when it was pinned, so a placeholder can say what is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Fields unknown to this version (Phase 6 adds where the plugin came from).
    #[serde(flatten)]
    #[schemars(skip)]
    pub extra: Extra,
}

impl PluginPin {
    /// A pin of `version`.
    #[must_use]
    pub fn new(version: impl Into<String>, name: Option<String>) -> PluginPin {
        PluginPin {
            version: version.into(),
            name,
            extra: Extra::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn ids_follow_the_namespace_grammar() {
        for ok in [
            "cutweave.fx",
            "cutweave.fx.gaussian-blur",
            "com.example.glitch_pack",
            "a.0",
        ] {
            assert!(is_plugin_id(ok), "{ok}");
        }
        for bad in [
            "",
            "cutweave",
            "Cutweave.fx",
            ".fx",
            "cutweave..fx",
            "cutweave.fx.",
            "cutweave.-fx",
            "cutweave.fx blur",
            "cutweave.fx/blur",
        ] {
            assert!(!is_plugin_id(bad), "{bad}");
        }
        assert!(!is_plugin_id(&format!(
            "a.{}",
            "b".repeat(MAX_PLUGIN_ID_LEN)
        )));
    }

    #[test]
    fn refs_parse_print_and_round_trip_as_strings() {
        let r = PluginRef::parse("cutweave.fx.gaussian-blur@1").unwrap();
        assert_eq!(
            (r.id(), r.version()),
            ("cutweave.fx.gaussian-blur", Some(1))
        );
        assert_eq!(r.to_string(), "cutweave.fx.gaussian-blur@1");
        let any = PluginRef::parse("cutweave.fx.gaussian-blur").unwrap();
        assert_eq!(any.version(), None);
        assert_eq!(any.at_version(2).to_string(), "cutweave.fx.gaussian-blur@2");
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(json, "\"cutweave.fx.gaussian-blur@1\"");
        assert_eq!(serde_json::from_str::<PluginRef>(&json).unwrap(), r);
        for bad in [
            "cutweave.fx@",
            "cutweave.fx@0",
            "cutweave.fx@01",
            "cutweave.fx@x",
            "fx@1",
        ] {
            assert!(PluginRef::parse(bad).is_err(), "{bad}");
            assert!(serde_json::from_str::<PluginRef>(&format!("\"{bad}\"")).is_err());
        }
        assert!(matches!(
            PluginRef::parse("Bad.id@1"),
            Err(PluginRefError::Id(_))
        ));
        assert!(matches!(
            PluginRef::parse("cutweave.fx@1.0"),
            Err(PluginRefError::Version(_))
        ));
    }

    #[test]
    fn projects_keep_their_pins_and_leave_out_an_empty_record() {
        let mut doc = crate::Project::new("Pins");
        let text = crate::to_document_string(&doc).unwrap();
        assert!(!text.contains("\"plugins\""), "{text}");
        doc.plugins.insert(
            "cutweave.fx-core".into(),
            PluginPin::new("1.0.0", Some("Core effects".into())),
        );
        let text = crate::to_document_string(&doc).unwrap();
        let crate::OpenOutcome::Editable { project, report } = crate::open_str(&text).unwrap()
        else {
            panic!("not editable")
        };
        assert!(
            !report.migrated(),
            "no migration at the current version: {report:?}"
        );
        assert_eq!(project, doc);
        assert_eq!(project.meta.schema_version, crate::CURRENT_SCHEMA_VERSION);
    }

    #[test]
    fn pins_keep_unknown_fields() {
        let json = r#"{"version":"1.2.0","name":"Core effects","source":"index"}"#;
        let pin: PluginPin = serde_json::from_str(json).unwrap();
        assert_eq!(pin.version, "1.2.0");
        assert_eq!(pin.name.as_deref(), Some("Core effects"));
        assert_eq!(serde_json::to_string(&pin).unwrap(), json);
        let bare = PluginPin::new("0.1.0", None);
        assert_eq!(
            serde_json::to_string(&bare).unwrap(),
            r#"{"version":"0.1.0"}"#
        );
    }
}
