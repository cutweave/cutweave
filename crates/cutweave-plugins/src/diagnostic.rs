// SPDX-License-Identifier: GPL-3.0-or-later
//! [`Diagnostic`]: a problem found while loading a plugin, with the file it is in and, where
//! the file says it, the line and column (1-based).

use std::{fmt, path::Path};

use cutweave_commands::wire;

/// How bad a problem is.
#[wire]
#[derive(Copy, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The plugin (a manifest error) or the contribution (an error in its entry or file) is
    /// not loaded.
    Error,
    /// Loaded anyway (a plugin that contributes nothing, an older copy of a plugin that is
    /// installed twice).
    Warning,
}

impl Severity {
    /// Lowercase name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// What kind of problem it is (machine-readable; the message says it for people).
#[wire]
#[derive(Copy, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DiagnosticCode {
    /// A file or folder could not be read.
    Io,
    /// A file is larger than this version reads.
    TooLarge,
    /// Not valid TOML or JSON (or not UTF-8).
    Syntax,
    /// Valid syntax that breaks the schema: a missing or unknown key, a wrong type, a bad id,
    /// version, licence or path.
    Schema,
    /// The manifest's `schema` is newer than this version of Cutweave reads.
    UnsupportedSchema,
    /// The plugin needs a host API this version of Cutweave does not provide (`host_api`).
    HostApi,
    /// Another plugin already contributes this id, or the manifest repeats it.
    DuplicateContribution,
    /// The plugin is installed twice (bundled and the user's folder); this copy is not used.
    Shadowed,
    /// A contribution path leaves the plugin folder, names a folder, or has the wrong
    /// extension for its kind.
    Path,
    /// A contribution path names a file that does not exist.
    MissingFile,
    /// A contribution file's `id` is not the id its manifest entry gives.
    IdMismatch,
    /// The plugin contributes nothing.
    Empty,
}

impl DiagnosticCode {
    /// The wire name (`syntax`, `host_api`, …).
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            DiagnosticCode::Io => "io",
            DiagnosticCode::TooLarge => "too_large",
            DiagnosticCode::Syntax => "syntax",
            DiagnosticCode::Schema => "schema",
            DiagnosticCode::UnsupportedSchema => "unsupported_schema",
            DiagnosticCode::HostApi => "host_api",
            DiagnosticCode::DuplicateContribution => "duplicate_contribution",
            DiagnosticCode::Shadowed => "shadowed",
            DiagnosticCode::Path => "path",
            DiagnosticCode::MissingFile => "missing_file",
            DiagnosticCode::IdMismatch => "id_mismatch",
            DiagnosticCode::Empty => "empty",
        }
    }
}

/// A problem in a plugin. Its [`Display`](fmt::Display) form is the compiler-style
/// `file:line:column: error[code]: message`.
#[wire]
#[derive(Eq, Hash)]
#[non_exhaustive]
pub struct Diagnostic {
    /// Error or warning.
    pub severity: Severity,
    /// What kind of problem.
    pub code: DiagnosticCode,
    /// The file the problem is in (the manifest, or a contribution's own file).
    pub file: String,
    /// The line (1-based), when the problem is at a place in the file.
    #[serde(default)]
    pub line: Option<u32>,
    /// The column (1-based, in characters), with `line`.
    #[serde(default)]
    pub column: Option<u32>,
    /// The key the problem is about, as a path (`contributes.effects[1].path`), when known.
    #[serde(default)]
    pub key: Option<String>,
    /// What is wrong and how to fix it.
    pub message: String,
}

impl Diagnostic {
    /// An error in `file` with no position.
    #[must_use]
    pub fn error(code: DiagnosticCode, file: &Path, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            code,
            file: file.display().to_string(),
            line: None,
            column: None,
            key: None,
            message: message.into(),
        }
    }

    /// A warning in `file` with no position.
    #[must_use]
    pub fn warning(code: DiagnosticCode, file: &Path, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error(code, file, message)
        }
    }

    /// The same problem at byte `offset` of `source` (the file's text).
    #[must_use]
    pub fn at_offset(mut self, source: &str, offset: usize) -> Diagnostic {
        let (line, column) = line_column(source, offset);
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    /// The same problem at `line`:`column` (1-based).
    #[must_use]
    pub fn at(mut self, line: u32, column: u32) -> Diagnostic {
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    /// The same problem, about `key`.
    #[must_use]
    pub fn with_key(mut self, key: impl Into<String>) -> Diagnostic {
        self.key = Some(key.into());
        self
    }

    /// Whether it stops the plugin or contribution from loading.
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
            if let Some(column) = self.column {
                write!(f, ":{column}")?;
            }
        }
        write!(
            f,
            ": {}[{}]: {}",
            self.severity.name(),
            self.code.name(),
            self.message
        )
    }
}

/// The 1-based line and column (in characters) of byte `offset` in `source`. An offset past
/// the end is the end; one inside a character counts as that character.
#[must_use]
pub(crate) fn line_column(source: &str, offset: usize) -> (u32, u32) {
    let mut end = offset.min(source.len());
    while !source.is_char_boundary(end) {
        end -= 1;
    }
    let before = &source[..end];
    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    let column = before[start..].chars().count() + 1;
    (
        u32::try_from(line).unwrap_or(u32::MAX),
        u32::try_from(column).unwrap_or(u32::MAX),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_become_lines_and_columns() {
        let src = "a = 1\nb = \"é\"\nc";
        assert_eq!(line_column(src, 0), (1, 1));
        assert_eq!(line_column(src, 4), (1, 5));
        assert_eq!(line_column(src, 6), (2, 1));
        // After the two-byte `é`: column counts characters.
        assert_eq!(line_column(src, 13), (2, 7));
        assert_eq!(line_column(src, 12), (2, 6)); // inside `é`
        assert_eq!(line_column(src, 999), (3, 2));
    }

    #[test]
    fn displays_like_a_compiler() {
        let d = Diagnostic::error(
            DiagnosticCode::Schema,
            Path::new("p/cutweave-plugin.toml"),
            "bad",
        )
        .at(3, 7);
        assert_eq!(
            d.to_string(),
            "p/cutweave-plugin.toml:3:7: error[schema]: bad"
        );
        let w = Diagnostic::warning(DiagnosticCode::Empty, Path::new("m.toml"), "nothing");
        assert_eq!(w.to_string(), "m.toml: warning[empty]: nothing");
    }
}
