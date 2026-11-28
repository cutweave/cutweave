// SPDX-License-Identifier: GPL-3.0-or-later
//! The validated strings of a manifest: [`PluginId`], [`ContributionId`], [`PluginVersion`],
//! [`VersionRequirement`], [`License`] and [`RelPath`]. Each deserializes only from a valid
//! string, so a bad value in `cutweave-plugin.toml` fails with the TOML parser's span (file and
//! line) and a message that says what a good one looks like; each serializes back to that
//! string and has a JSON Schema with the same rule.

use std::{
    borrow::Cow,
    fmt,
    path::{Path, PathBuf},
};

use cutweave_model::{MAX_PLUGIN_ID_LEN, PLUGIN_ID_PATTERN, is_plugin_id};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Defines a string newtype: `Display`, `Serialize` as the string, `Deserialize` through
/// `parse`, `specta` as `string` and the given JSON Schema.
macro_rules! string_type {
    ($ty:ident, $inner:ty, $schema:expr) => {
        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<$ty, D::Error> {
                let text = Cow::<str>::deserialize(d)?;
                $ty::parse(&text).map_err(serde::de::Error::custom)
            }
        }

        impl JsonSchema for $ty {
            fn schema_name() -> Cow<'static, str> {
                stringify!($ty).into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                $schema
            }
        }

        impl specta::Type for $ty {
            fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
                <$inner as specta::Type>::definition(types)
            }
        }

        impl std::str::FromStr for $ty {
            type Err = String;

            fn from_str(s: &str) -> Result<$ty, String> {
                $ty::parse(s)
            }
        }
    };
}

/// A plugin id: two or more lowercase dot-separated parts, reverse-DNS style
/// (`cutweave.fx-core`, `com.example.glitch-pack`). First-party plugins use `cutweave.*`. It is
/// also the plugin's namespace in `custom` data (arch §4.3).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PluginId(String);

impl PluginId {
    /// Parses a plugin id.
    pub fn parse(s: &str) -> Result<PluginId, String> {
        if is_plugin_id(s) {
            Ok(PluginId(s.to_owned()))
        } else {
            Err(format!(
                "`{s}` is not a valid plugin id: use two or more lowercase dot-separated parts \
                 of letters, digits, `-` and `_`, reverse-DNS style (e.g. `com.example.glitch-pack`)"
            ))
        }
    }

    /// The id.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

string_type!(
    PluginId,
    String,
    json_schema!({
        "description": "Plugin id: two or more lowercase dot-separated parts, reverse-DNS style (`com.example.glitch-pack`).",
        "type": "string",
        "pattern": PLUGIN_ID_PATTERN,
        "maxLength": MAX_PLUGIN_ID_LEN
    })
);

/// A contribution id, unique among every installed plugin's contributions
/// (`cutweave.fx.gaussian-blur`, `cutweave.cap.bold-pop`). Same grammar as [`PluginId`]; it
/// need not start with the plugin's id.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContributionId(String);

impl ContributionId {
    /// Parses a contribution id.
    pub fn parse(s: &str) -> Result<ContributionId, String> {
        if is_plugin_id(s) {
            Ok(ContributionId(s.to_owned()))
        } else {
            Err(format!(
                "`{s}` is not a valid contribution id: use two or more lowercase dot-separated \
                 parts of letters, digits, `-` and `_` (e.g. `cutweave.fx.gaussian-blur`)"
            ))
        }
    }

    /// The id.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

string_type!(
    ContributionId,
    String,
    json_schema!({
        "description": "Contribution id: two or more lowercase dot-separated parts (`cutweave.fx.gaussian-blur`), unique among all installed plugins.",
        "type": "string",
        "pattern": PLUGIN_ID_PATTERN,
        "maxLength": MAX_PLUGIN_ID_LEN
    })
);

/// JSON Schema pattern of a semantic version (semver.org 2.0.0).
const SEMVER_PATTERN: &str = r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$";

/// A plugin version: a semantic version (`1.2.0`, `0.3.0-beta.1`). Ordered by semver
/// precedence (`1.10.0` after `1.9.0`), the field order of the derive.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PluginVersion {
    version: semver::Version,
    text: String,
}

impl PluginVersion {
    /// Parses a semantic version.
    pub fn parse(s: &str) -> Result<PluginVersion, String> {
        semver::Version::parse(s)
            .map(|version| PluginVersion {
                text: s.to_owned(),
                version,
            })
            .map_err(|e| {
                format!(
                    "`{s}` is not a semantic version ({e}): use MAJOR.MINOR.PATCH, e.g. `1.0.0`"
                )
            })
    }

    /// The version as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The parsed version.
    #[must_use]
    pub fn semver(&self) -> &semver::Version {
        &self.version
    }

    /// Whether this version satisfies a pin of `pinned` (`^pinned`: the same major version,
    /// or minor for `0.x`, and not older).
    #[must_use]
    pub fn satisfies_pin(&self, pinned: &semver::Version) -> bool {
        let caret = semver::Comparator {
            op: semver::Op::Caret,
            major: pinned.major,
            minor: Some(pinned.minor),
            patch: Some(pinned.patch),
            pre: pinned.pre.clone(),
        };
        caret.matches(&self.version)
    }
}

string_type!(
    PluginVersion,
    String,
    json_schema!({
        "description": "Semantic version (semver.org 2.0.0), e.g. `1.2.0`.",
        "type": "string",
        "pattern": SEMVER_PATTERN
    })
);

/// A version requirement (`^0.1`, `>=0.1, <0.3`): the host plugin API versions a plugin works
/// with (`host_api`), in Cargo's syntax.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VersionRequirement {
    text: String,
    req: semver::VersionReq,
}

impl VersionRequirement {
    /// Parses a requirement.
    pub fn parse(s: &str) -> Result<VersionRequirement, String> {
        semver::VersionReq::parse(s)
            .map(|req| VersionRequirement {
                text: s.to_owned(),
                req,
            })
            .map_err(|e| {
                format!(
                    "`{s}` is not a version requirement ({e}): write e.g. `^0.1` or `>=0.1, <0.3`"
                )
            })
    }

    /// The requirement as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether `version` meets it.
    #[must_use]
    pub fn matches(&self, version: &semver::Version) -> bool {
        self.req.matches(version)
    }
}

string_type!(
    VersionRequirement,
    String,
    json_schema!({
        "description": "Version requirement in Cargo's syntax (`^0.1`, `>=0.1, <0.3`), matched against this Cutweave's plugin host API version.",
        "type": "string",
        "minLength": 1
    })
);

/// An SPDX licence expression (`GPL-3.0-or-later`, `MIT OR Apache-2.0`,
/// `GPL-3.0-or-later WITH LicenseRef-cutweave-plugin-exception`). Checked for form only:
/// identifiers joined by `AND`, `OR` and `WITH`, with parentheses.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct License(String);

impl License {
    /// Parses an SPDX expression.
    pub fn parse(s: &str) -> Result<License, String> {
        if spdx_expression_ok(s) {
            Ok(License(s.to_owned()))
        } else {
            Err(format!(
                "`{s}` is not an SPDX licence expression: use identifiers from spdx.org/licenses \
                 joined by AND, OR or WITH, e.g. `GPL-3.0-or-later` or `MIT OR Apache-2.0`"
            ))
        }
    }

    /// The expression.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

string_type!(
    License,
    String,
    json_schema!({
        "description": "SPDX licence expression, e.g. `GPL-3.0-or-later` or `MIT OR Apache-2.0`.",
        "type": "string",
        "minLength": 1,
        "maxLength": 256
    })
);

/// Whether `s` has the form of an SPDX expression: `term (("AND" | "OR") term)*` with
/// `term = "(" expr ")" | id ("WITH" id)?` and ids of letters, digits, `.`, `-` and `+`.
fn spdx_expression_ok(s: &str) -> bool {
    fn tokens(s: &str) -> Vec<&str> {
        let mut out = Vec::new();
        for word in s.split_whitespace() {
            let mut rest = word;
            while !rest.is_empty() {
                if let Some(r) = rest.strip_prefix('(') {
                    out.push("(");
                    rest = r;
                } else if let Some(i) = rest.find(['(', ')']) {
                    if i == 0 {
                        out.push(")");
                        rest = &rest[1..];
                    } else {
                        out.push(&rest[..i]);
                        rest = &rest[i..];
                    }
                } else {
                    out.push(rest);
                    rest = "";
                }
            }
        }
        out
    }
    fn is_id(t: &str) -> bool {
        !matches!(t, "AND" | "OR" | "WITH" | "(" | ")")
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b':'))
    }
    fn expr(t: &[&str], mut i: usize, depth: u32) -> Option<usize> {
        if depth > 16 {
            return None;
        }
        i = term(t, i, depth)?;
        while matches!(t.get(i), Some(&"AND" | &"OR")) {
            i = term(t, i + 1, depth)?;
        }
        Some(i)
    }
    fn term(t: &[&str], i: usize, depth: u32) -> Option<usize> {
        match t.get(i) {
            Some(&"(") => {
                let j = expr(t, i + 1, depth + 1)?;
                (t.get(j) == Some(&")")).then_some(j + 1)
            }
            Some(id) if is_id(id) => {
                if t.get(i + 1) == Some(&"WITH") {
                    t.get(i + 2).filter(|e| is_id(e)).map(|_| i + 3)
                } else {
                    Some(i + 1)
                }
            }
            _ => None,
        }
    }
    if s.len() > 256 {
        return false;
    }
    let t = tokens(s);
    !t.is_empty() && expr(&t, 0, 0) == Some(t.len())
}

/// Longest contribution path, in bytes.
pub const MAX_REL_PATH_LEN: usize = 255;

/// A path inside the plugin folder, written with `/` (`effects/blur/effect.toml`): relative,
/// without `.` or `..` parts, `\`, `:` or control characters.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RelPath(String);

impl RelPath {
    /// Parses a relative path.
    pub fn parse(s: &str) -> Result<RelPath, String> {
        let problem = if s.is_empty() {
            Some("is empty")
        } else if s.len() > MAX_REL_PATH_LEN {
            Some("is longer than 255 bytes")
        } else if s.starts_with('/') {
            Some("is absolute")
        } else if s.contains('\\') {
            Some("uses `\\`; separate folders with `/`")
        } else if s.contains(':') || s.chars().any(char::is_control) {
            Some("contains `:` or a control character")
        } else if s.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
            Some("has an empty, `.` or `..` part")
        } else {
            None
        };
        match problem {
            None => Ok(RelPath(s.to_owned())),
            Some(why) => Err(format!(
                "`{s}` {why}: name a file inside the plugin folder, relative to it, e.g. \
                 `effects/blur/effect.toml`"
            )),
        }
    }

    /// The path as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path under `dir`.
    #[must_use]
    pub fn under(&self, dir: &Path) -> PathBuf {
        self.0
            .split('/')
            .fold(dir.to_path_buf(), |p, part| p.join(part))
    }

    /// The file extension (after the last `.` of the last part), if any.
    #[must_use]
    pub fn extension(&self) -> Option<&str> {
        let name = self.0.rsplit('/').next().unwrap_or(&self.0);
        name.rsplit_once('.')
            .map(|(_, ext)| ext)
            .filter(|e| !e.is_empty())
    }
}

string_type!(
    RelPath,
    String,
    json_schema!({
        "description": "A file inside the plugin folder, relative to it, with `/` between folders (`effects/blur/effect.toml`); no `.` or `..` parts.",
        "type": "string",
        "minLength": 1,
        "maxLength": MAX_REL_PATH_LEN,
        "pattern": r"^[^/\\:]+(/[^/\\:]+)*$"
    })
);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn spdx_expressions() {
        for ok in [
            "MIT",
            "GPL-3.0-or-later",
            "MIT OR Apache-2.0",
            "(MIT OR Apache-2.0) AND CC0-1.0",
            "GPL-3.0-or-later WITH LicenseRef-cutweave-plugin-exception",
            "Apache-2.0+",
            "LicenseRef-Proprietary",
        ] {
            assert!(License::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "MIT OR",
            "MIT and Apache-2.0",
            "(MIT",
            "MIT)",
            "GPL v3",
            "MIT WITH",
        ] {
            assert!(License::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn relative_paths_stay_inside() {
        let p = RelPath::parse("effects/blur/effect.toml").unwrap();
        assert_eq!(p.extension(), Some("toml"));
        assert_eq!(
            p.under(Path::new("root")),
            Path::new("root")
                .join("effects")
                .join("blur")
                .join("effect.toml")
        );
        for bad in [
            "",
            "/abs.toml",
            "../up.toml",
            "a/../b.toml",
            "./a.toml",
            "a//b.toml",
            "a\\b.toml",
            "C:/x.toml",
            "a/",
        ] {
            assert!(RelPath::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(RelPath::parse("noext").unwrap().extension(), None);
    }

    #[test]
    fn versions_and_pins() {
        let v = PluginVersion::parse("1.4.2").unwrap();
        assert!(v.satisfies_pin(&semver::Version::new(1, 2, 0)));
        assert!(!v.satisfies_pin(&semver::Version::new(1, 5, 0)));
        assert!(!v.satisfies_pin(&semver::Version::new(2, 0, 0)));
        let zero = PluginVersion::parse("0.3.1").unwrap();
        assert!(zero.satisfies_pin(&semver::Version::new(0, 3, 0)));
        assert!(!zero.satisfies_pin(&semver::Version::new(0, 2, 0)));
        assert!(PluginVersion::parse("1.0").is_err());
        assert!(PluginVersion::parse("1.10.0").unwrap() > PluginVersion::parse("1.9.0").unwrap());
        let req = VersionRequirement::parse("^0.1").unwrap();
        assert!(req.matches(&semver::Version::new(0, 1, 7)));
        assert!(!req.matches(&semver::Version::new(0, 2, 0)));
        assert!(VersionRequirement::parse("one").is_err());
    }

    #[test]
    fn ids_serialize_as_strings() {
        let id: PluginId = serde_json::from_str("\"cutweave.fx-core\"").unwrap();
        assert_eq!(id.as_str(), "cutweave.fx-core");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"cutweave.fx-core\"");
        assert!(serde_json::from_str::<PluginId>("\"fx\"").is_err());
        assert!(serde_json::from_str::<ContributionId>("\"Bad.Id\"").is_err());
    }
}
