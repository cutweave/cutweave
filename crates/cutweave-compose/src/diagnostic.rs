// SPDX-License-Identifier: GPL-3.0-or-later
//! Structured diagnostics: what a caller (an agent through `composition.create`, the CLI's
//! `compose check`, the inspector) receives when a composition does not compile, load or render.
//!
//! Every diagnostic has a stable [`Code`], a message, and where it is known the source file with a
//! 1-based line and column. Columns count UTF-16 code units (the LSP and editor convention), on
//! the TS/TSX source the author wrote: runtime positions are mapped back through the source map.
//!
//! # The codes
//!
//! | Code | Phase | Meaning |
//! |---|---|---|
//! | `CW0001` | compile | Syntax error (oxc parser). |
//! | `CW0002` | compile | Semantic error, such as a redeclared binding (oxc semantic checks). |
//! | `CW0003` | compile | TypeScript or JSX transform error. |
//! | `CW0004` | compile | Bad source set: no entry file, a file name outside the grammar, too large. |
//! | `CW0101` | compile | Import of a module that is not available: anything but `@cutweave/compose`, its `jsx-runtime` and the composition's own files; also `require`. |
//! | `CW0102` | compile | Dynamic `import()`. |
//! | `CW0103` | compile | Code generation from strings: `eval`, `Function`. |
//! | `CW0104` | compile | A global the sandbox does not have: I/O (`fetch`, `process`, ...), timers, clocks (`Date`, `performance`), `Math.random`. |
//! | `CW0105` | compile | The entry module has no default export. |
//! | `CW0201` | props | Props do not match the props schema (`path` is a JSON Pointer). |
//! | `CW0301` | runtime | An exception in the composition. |
//! | `CW0302` | runtime | Time or CPU budget exceeded: the frame was interrupted. |
//! | `CW0303` | runtime | Out of memory: the runtime's heap limit was hit. |
//! | `CW0304` | runtime | Stack overflow (unbounded recursion). |
//! | `CW0305` | runtime | `render()` returned a promise: frames are synchronous. |
//! | `CW0306` | runtime | The default export is not a composition, or its definition is malformed. |
//! | `CW0307` | runtime | `render()` is not pure: a frame rendered twice gave different scenes. |
//! | `CW0308` | runtime | Warning: a frame took longer than the soft time limit. |
//! | `CW0309` | runtime | The runtime itself failed (an engine error, not the composition's). |
//! | `CW0310` | runtime | A sandbox global was reached at run time (`fetch`, `require`, `process`, `Date.now`, `eval`, `Function`, ...). |
//! | `CW0401` | scene | A node does not match the scene-graph schema (`path` names the node). |
//! | `CW0402` | scene | More nodes than the cap (5,000). |
//! | `CW0403` | scene | Nodes nested deeper than the cap (64). |

use std::fmt;

use serde::Serialize;

/// A stable diagnostic code (see the module documentation for the table).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Code(&'static str);

impl Code {
    /// The code as written, e.g. `"CW0101"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.0
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Serialize for Code {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0)
    }
}

/// The diagnostic codes.
pub mod codes {
    use super::Code;

    /// Syntax error.
    pub const SYNTAX: Code = Code("CW0001");
    /// Semantic error (early error).
    pub const SEMANTIC: Code = Code("CW0002");
    /// TypeScript or JSX transform error.
    pub const TRANSFORM: Code = Code("CW0003");
    /// Bad source set.
    pub const SOURCES: Code = Code("CW0004");
    /// Import of a module that is not available (also `require`).
    pub const IMPORT: Code = Code("CW0101");
    /// Dynamic `import()`.
    pub const DYNAMIC_IMPORT: Code = Code("CW0102");
    /// `eval` or `Function`.
    pub const CODE_GENERATION: Code = Code("CW0103");
    /// A global the sandbox does not have.
    pub const SANDBOX_GLOBAL: Code = Code("CW0104");
    /// No default export.
    pub const NO_DEFAULT_EXPORT: Code = Code("CW0105");
    /// Props do not match the schema.
    pub const PROPS: Code = Code("CW0201");
    /// An exception.
    pub const EXCEPTION: Code = Code("CW0301");
    /// Time or CPU budget exceeded.
    pub const TIMEOUT: Code = Code("CW0302");
    /// Out of memory.
    pub const OUT_OF_MEMORY: Code = Code("CW0303");
    /// Stack overflow.
    pub const STACK_OVERFLOW: Code = Code("CW0304");
    /// `render()` returned a promise.
    pub const ASYNC_RENDER: Code = Code("CW0305");
    /// Not a composition.
    pub const DEFINITION: Code = Code("CW0306");
    /// `render()` is not pure.
    pub const IMPURE: Code = Code("CW0307");
    /// A slow frame (warning).
    pub const SLOW_FRAME: Code = Code("CW0308");
    /// The runtime failed.
    pub const ENGINE: Code = Code("CW0309");
    /// A sandbox global reached at run time.
    pub const SANDBOX: Code = Code("CW0310");
    /// An invalid node.
    pub const SCENE_INVALID: Code = Code("CW0401");
    /// Too many nodes.
    pub const SCENE_TOO_LARGE: Code = Code("CW0402");
    /// Nesting too deep.
    pub const SCENE_TOO_DEEP: Code = Code("CW0403");

    /// Every code, in order (the documentation table lists the same).
    pub const ALL: &[Code] = &[
        SYNTAX,
        SEMANTIC,
        TRANSFORM,
        SOURCES,
        IMPORT,
        DYNAMIC_IMPORT,
        CODE_GENERATION,
        SANDBOX_GLOBAL,
        NO_DEFAULT_EXPORT,
        PROPS,
        EXCEPTION,
        TIMEOUT,
        OUT_OF_MEMORY,
        STACK_OVERFLOW,
        ASYNC_RENDER,
        DEFINITION,
        IMPURE,
        SLOW_FRAME,
        ENGINE,
        SANDBOX,
        SCENE_INVALID,
        SCENE_TOO_LARGE,
        SCENE_TOO_DEEP,
    ];
}

/// How bad a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// The composition cannot compile, load or render this frame.
    Error,
    /// Something to fix; the composition still works.
    Warning,
}

/// One structured diagnostic: `{file, line, col, code, message}` and some context.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diagnostic {
    /// Error or warning.
    pub severity: Severity,
    /// The stable code.
    pub code: Code,
    /// What went wrong, in one sentence.
    pub message: String,
    /// The source file (as named in the composition's [`Sources`](crate::Sources)), if known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// 1-based line in `file`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// 1-based column in `file`, in UTF-16 code units.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
    /// Where in the props (a JSON Pointer) or in the scene (a node path) the problem is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// How to fix it, when there is something to say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    /// The JS stack of a runtime error, with positions mapped back to the sources.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stack: Vec<String>,
}

impl Diagnostic {
    /// An error without a location.
    #[must_use]
    pub fn error(code: Code, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            code,
            message: message.into(),
            file: None,
            line: None,
            col: None,
            path: None,
            help: None,
            stack: Vec::new(),
        }
    }

    /// A warning without a location.
    #[must_use]
    pub fn warning(code: Code, message: impl Into<String>) -> Diagnostic {
        Diagnostic {
            severity: Severity::Warning,
            ..Diagnostic::error(code, message)
        }
    }

    /// The same diagnostic at `line`:`col` of `file`.
    #[must_use]
    pub fn at(mut self, file: impl Into<String>, line: u32, col: u32) -> Diagnostic {
        self.file = Some(file.into());
        self.line = Some(line);
        self.col = Some(col);
        self
    }

    /// The same diagnostic with a props or scene path.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Diagnostic {
        self.path = Some(path.into());
        self
    }

    /// The same diagnostic with advice.
    #[must_use]
    pub fn with_help(mut self, help: impl Into<String>) -> Diagnostic {
        self.help = Some(help.into());
        self
    }

    /// Whether this is an error.
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.severity == Severity::Error
    }
}

/// `file:line:col: error CW0101: message (at path)`: one line, for logs and the error overlay.
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line, self.col) {
            (Some(file), Some(line), Some(col)) => write!(f, "{file}:{line}:{col}: ")?,
            (Some(file), _, _) => write!(f, "{file}: ")?,
            _ => {}
        }
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(f, "{severity} {}: {}", self.code, self.message)?;
        if let Some(path) = &self.path {
            write!(f, " (at {path})")?;
        }
        Ok(())
    }
}

/// Maps byte offsets of a source text to 1-based lines and UTF-16 columns.
pub(crate) struct LineIndex<'s> {
    text: &'s str,
    /// Byte offset of the start of each line.
    starts: Vec<usize>,
}

impl<'s> LineIndex<'s> {
    pub(crate) fn new(text: &'s str) -> LineIndex<'s> {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        LineIndex { text, starts }
    }

    /// The 1-based line and UTF-16 column of byte `offset` (clamped to the text).
    pub(crate) fn position(&self, offset: u32) -> (u32, u32) {
        let offset = (offset as usize).min(self.text.len());
        let line = self.starts.partition_point(|&s| s <= offset) - 1;
        let start = self.starts[line];
        let mut end = offset;
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let col = self.text[start..end].encode_utf16().count();
        (to_u32(line + 1), to_u32(col + 1))
    }
}

/// A count or offset as `u32`, saturating (sources are capped far below 4 GiB).
pub(crate) fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_are_one_based_utf16() {
        let idx = LineIndex::new("ab\n\u{1F600}x\ny");
        assert_eq!(idx.position(0), (1, 1));
        assert_eq!(idx.position(3), (2, 1));
        // The emoji is 4 bytes and 2 UTF-16 units: `x` is column 3.
        assert_eq!(idx.position(7), (2, 3));
        assert_eq!(idx.position(9), (3, 1));
    }

    #[test]
    fn display_is_one_line() {
        let d = Diagnostic::error(codes::IMPORT, "module \"fs\" is not available")
            .at("index.tsx", 2, 5)
            .with_path("/x");
        assert_eq!(
            d.to_string(),
            "index.tsx:2:5: error CW0101: module \"fs\" is not available (at /x)"
        );
    }

    #[test]
    fn codes_are_unique_and_documented() {
        let doc = include_str!("diagnostic.rs");
        let mut seen = std::collections::BTreeSet::new();
        for code in codes::ALL {
            assert!(seen.insert(code.as_str()), "{code} twice");
            assert!(
                doc.contains(&format!("//! | `{code}` |")),
                "{code} is not in the documentation table"
            );
        }
    }
}
