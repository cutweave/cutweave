// SPDX-License-Identifier: GPL-3.0-or-later
//! TS/TSX → JS with oxc, in-process (arch §12, ADR-0012). Every use of oxc is in this module: its
//! 0.x API changes weekly (Spike S4b finding 8), so an upgrade touches one file and its tests.
//!
//! [`compile`] takes a composition's [`Sources`] (an entry file and the local files it imports)
//! and, for each module reachable from the entry:
//!
//! 1. parses it (syntax errors are `CW0001`);
//! 2. checks it (oxc's early errors, `CW0002`) and applies the sandbox policy: only
//!    `@cutweave/compose`, its `jsx-runtime` and the composition's own files can be imported
//!    (`CW0101`), no `import()` (`CW0102`), no `eval` or `Function` (`CW0103`), no global the
//!    sandbox lacks (`CW0104`), and the entry has a default export (`CW0105`);
//! 3. strips TypeScript and lowers JSX with the automatic runtime (import source
//!    `@cutweave/compose`, production mode), with no downlevelling: QuickJS-ng runs ES2023+;
//! 4. rewrites each local import to the imported file's name (its module name in QuickJS) and
//!    prints ASCII-only JS with a source map, so runtime positions map back to the TS source.
//!
//! oxc does no type checking: type errors need `tsc` outside the engine.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use oxc::allocator::Allocator;
use oxc::ast::ast::{
    Expression, IdentifierReference, Program, Statement, StaticMemberExpression, TSClassImplements,
    TSImportEqualsDeclaration, TSInterfaceDeclaration, TSModuleReference, TSType,
    TSTypeAliasDeclaration, TSTypeAnnotation, TSTypeParameterDeclaration,
    TSTypeParameterInstantiation,
};
use oxc::ast_visit::{Visit, walk};
use oxc::codegen::{Codegen, CodegenOptions, CommentOptions};
use oxc::diagnostics::{OxcDiagnostic, Severity as OxcSeverity};
use oxc::parser::Parser;
use oxc::semantic::{Scoping, SemanticBuilder};
use oxc::span::{SourceType, Span};
use oxc::transformer::{JsxOptions, JsxRuntime, TransformOptions, Transformer};

#[cfg(test)]
use crate::diagnostic::to_u32;
use crate::diagnostic::{Code, Diagnostic, LineIndex, codes};

/// The authoring module.
pub const COMPOSE_MODULE: &str = "@cutweave/compose";
/// The JSX runtime the automatic transform imports.
pub const JSX_RUNTIME_MODULE: &str = "@cutweave/compose/jsx-runtime";

/// Most files in one composition.
pub const MAX_FILES: usize = 256;
/// Largest source file, in bytes.
pub const MAX_FILE_BYTES: usize = 1 << 20;
/// Largest composition, all files together, in bytes.
pub const MAX_TOTAL_BYTES: usize = 4 << 20;

/// Globals a composition cannot use, with the reason the error gives. Referencing one is
/// `CW0104`; reaching one at run time (past this check) throws, `CW0310`.
pub(crate) const SANDBOX_GLOBALS: &[(&str, &str)] = &[
    ("fetch", "compositions have no network"),
    ("XMLHttpRequest", "compositions have no network"),
    ("WebSocket", "compositions have no network"),
    ("EventSource", "compositions have no network"),
    (
        "process",
        "compositions have no process, files or environment",
    ),
    ("Deno", "compositions have no process, files or environment"),
    ("Bun", "compositions have no process, files or environment"),
    ("window", "compositions have no DOM"),
    ("document", "compositions have no DOM"),
    ("navigator", "compositions have no DOM"),
    ("localStorage", "compositions keep no state"),
    ("sessionStorage", "compositions keep no state"),
    ("indexedDB", "compositions keep no state"),
    ("caches", "compositions keep no state"),
    ("setTimeout", "frames are synchronous: there are no timers"),
    ("setInterval", "frames are synchronous: there are no timers"),
    (
        "setImmediate",
        "frames are synchronous: there are no timers",
    ),
    (
        "clearTimeout",
        "frames are synchronous: there are no timers",
    ),
    (
        "clearInterval",
        "frames are synchronous: there are no timers",
    ),
    (
        "clearImmediate",
        "frames are synchronous: there are no timers",
    ),
    (
        "queueMicrotask",
        "frames are synchronous: there are no timers",
    ),
    (
        "requestAnimationFrame",
        "frames are synchronous: there are no timers",
    ),
    (
        "cancelAnimationFrame",
        "frames are synchronous: there are no timers",
    ),
    ("importScripts", "compositions cannot load code"),
    ("Worker", "compositions have no threads"),
    ("SharedArrayBuffer", "compositions have no threads"),
    ("Atomics", "compositions have no threads"),
    ("WeakRef", "garbage collection must not change a frame"),
    (
        "FinalizationRegistry",
        "garbage collection must not change a frame",
    ),
    ("Proxy", "scene nodes are plain data"),
    (
        "Date",
        "compositions have no clock: use ctx.time or ctx.frame",
    ),
    (
        "performance",
        "compositions have no clock: use ctx.time or ctx.frame",
    ),
];

/// A composition's source: an entry file and the local files it imports.
///
/// File names are relative paths with `/` separators: parts of letters, digits, `_`, `-` and
/// `.` (not starting with `.`), ending in `.ts`, `.tsx`, `.js` or `.jsx` (`index.tsx`,
/// `lib/easing.ts`). Imports between them are relative (`./lib/easing`, with or without the
/// extension; a folder resolves to its `index`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources {
    entry: String,
    files: BTreeMap<String, String>,
}

impl Sources {
    /// One file, which is also the entry.
    #[must_use]
    pub fn single(name: impl Into<String>, text: impl Into<String>) -> Sources {
        let name = name.into();
        Sources {
            files: BTreeMap::from([(name.clone(), text.into())]),
            entry: name,
        }
    }

    /// Several files; `entry` names the one whose default export is the composition.
    #[must_use]
    pub fn new(
        entry: impl Into<String>,
        files: impl IntoIterator<Item = (String, String)>,
    ) -> Sources {
        Sources {
            entry: entry.into(),
            files: files.into_iter().collect(),
        }
    }

    /// The entry file's name.
    #[must_use]
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// The files, by name.
    #[must_use]
    pub fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    /// A BLAKE3 hash of the entry name and every file's name and text.
    #[must_use]
    pub fn hash(&self) -> [u8; 32] {
        let mut h = blake3::Hasher::new();
        h.update(b"cutweave-compose sources v1\0");
        h.update(&(self.entry.len() as u64).to_le_bytes());
        h.update(self.entry.as_bytes());
        for (name, text) in &self.files {
            h.update(&(name.len() as u64).to_le_bytes());
            h.update(name.as_bytes());
            h.update(&(text.len() as u64).to_le_bytes());
            h.update(text.as_bytes());
        }
        *h.finalize().as_bytes()
    }
}

/// Generated JS → source positions of one module, from oxc's source map.
#[derive(Clone, Debug, Default)]
pub(crate) struct SourceMap {
    /// Per generated line (0-based): `(generated col, source line, source col)`, 0-based,
    /// sorted by generated column.
    lines: Vec<Vec<(u32, u32, u32)>>,
}

impl SourceMap {
    /// The 1-based source line and column of a 1-based generated line and column.
    pub(crate) fn original(&self, line: u32, col: u32) -> Option<(u32, u32)> {
        let tokens = self.lines.get(line.checked_sub(1)? as usize)?;
        let col0 = col.saturating_sub(1);
        let i = tokens.partition_point(|t| t.0 <= col0);
        let t = if i == 0 {
            tokens.first()?
        } else {
            &tokens[i - 1]
        };
        Some((t.1 + 1, t.2 + 1))
    }
}

/// One transpiled module.
#[derive(Clone, Debug)]
pub(crate) struct Module {
    /// The module's name in QuickJS: the file name (or a `@cutweave/compose` name).
    pub(crate) name: String,
    /// The JS (ASCII only).
    pub(crate) js: String,
    /// Where each part of `js` came from.
    pub(crate) map: SourceMap,
    /// The modules it imports by name, other than `@cutweave/compose`'s public ones.
    pub(crate) deps: Vec<String>,
}

/// `modules` ordered so each comes after the modules it imports. QuickJS resolves a module's
/// imports when it is declared, so they must exist first; an import cycle has no such order.
///
/// # Errors
/// The cycle, as module names from the first to itself again.
pub(crate) fn dependency_order(modules: Vec<Module>) -> Result<Vec<Module>, Vec<String>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        New,
        Open,
        Done,
    }
    fn visit(
        i: usize,
        modules: &[Module],
        index: &BTreeMap<&str, usize>,
        marks: &mut [Mark],
        path: &mut Vec<usize>,
        order: &mut Vec<usize>,
    ) -> Result<(), Vec<String>> {
        match marks[i] {
            Mark::Done => return Ok(()),
            Mark::Open => {
                let start = path.iter().position(|&p| p == i).unwrap_or(0);
                let mut cycle: Vec<String> = path[start..]
                    .iter()
                    .map(|&p| modules[p].name.clone())
                    .collect();
                cycle.push(modules[i].name.clone());
                return Err(cycle);
            }
            Mark::New => {}
        }
        marks[i] = Mark::Open;
        path.push(i);
        for dep in &modules[i].deps {
            if let Some(&j) = index.get(dep.as_str()) {
                visit(j, modules, index, marks, path, order)?;
            }
        }
        path.pop();
        marks[i] = Mark::Done;
        order.push(i);
        Ok(())
    }
    let index: BTreeMap<&str, usize> = modules
        .iter()
        .enumerate()
        .map(|(i, m)| (m.name.as_str(), i))
        .collect();
    let mut marks = vec![Mark::New; modules.len()];
    let mut order = Vec::with_capacity(modules.len());
    for i in 0..modules.len() {
        visit(i, &modules, &index, &mut marks, &mut Vec::new(), &mut order)?;
    }
    let mut slots: Vec<Option<Module>> = modules.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
}

/// A compiled composition: its modules, ready to load into a runtime.
#[derive(Clone, Debug)]
pub struct Compiled {
    pub(crate) entry: String,
    pub(crate) modules: Arc<Vec<Module>>,
    warnings: Vec<Diagnostic>,
    hash: [u8; 32],
}

impl Compiled {
    /// Warnings found while compiling (none stop the composition from loading).
    #[must_use]
    pub fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }

    /// The hash of the sources this was compiled from ([`Sources::hash`]).
    #[must_use]
    pub fn source_hash(&self) -> [u8; 32] {
        self.hash
    }

    /// The generated JS of a module (for debugging and tests).
    #[must_use]
    pub fn js(&self, file: &str) -> Option<&str> {
        self.modules
            .iter()
            .find(|m| m.name == file)
            .map(|m| m.js.as_str())
    }

    /// Maps a 1-based position in a module's generated JS to its source.
    pub(crate) fn original(&self, file: &str, line: u32, col: u32) -> Option<(u32, u32)> {
        self.modules
            .iter()
            .find(|m| m.name == file)?
            .map
            .original(line, col)
    }

    /// Whether `name` is one of this composition's files.
    pub(crate) fn has_file(&self, name: &str) -> bool {
        self.modules.iter().any(|m| m.name == name)
    }
}

/// A composition that does not compile: every error found (and the warnings).
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub struct CompileError {
    /// The diagnostics, errors first, each sorted by file and position.
    pub diagnostics: Vec<Diagnostic>,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut errors = self.diagnostics.iter().filter(|d| d.is_error());
        match errors.next() {
            Some(first) => {
                write!(f, "{first}")?;
                let more = errors.count();
                if more > 0 {
                    write!(f, " (and {more} more)")?;
                }
                Ok(())
            }
            None => f.write_str("the composition does not compile"),
        }
    }
}

/// Whether `name` is a valid file name for [`Sources`].
#[must_use]
pub fn is_valid_file_name(name: &str) -> bool {
    let ext_ok = [".ts", ".tsx", ".js", ".jsx"]
        .iter()
        .any(|ext| name.len() > ext.len() && name.ends_with(ext));
    ext_ok
        && name.len() <= 256
        && name.split('/').all(|part| {
            let mut bytes = part.bytes();
            bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
}

/// Resolves a relative import from `importer` among `files`: the exact name, then with each
/// extension, then the folder's `index`.
fn resolve_relative(
    importer: &str,
    spec: &str,
    files: &BTreeMap<String, String>,
) -> Option<String> {
    let mut parts: Vec<&str> = importer.split('/').collect();
    parts.pop();
    for part in spec.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    let base = parts.join("/");
    let candidates = [
        base.clone(),
        format!("{base}.ts"),
        format!("{base}.tsx"),
        format!("{base}.js"),
        format!("{base}.jsx"),
        format!("{base}/index.ts"),
        format!("{base}/index.tsx"),
        format!("{base}/index.js"),
        format!("{base}/index.jsx"),
    ];
    candidates.into_iter().find(|c| files.contains_key(c))
}

/// How a module's imports are handled.
enum Imports<'f> {
    /// A composition's module: the sandbox policy applies; local imports resolve among `files`.
    Composition {
        files: &'f BTreeMap<String, String>,
        is_entry: bool,
    },
    /// A module of the trusted runtime: imports map through `map` (specifier → module name).
    Trusted {
        map: &'f dyn Fn(&str) -> Option<String>,
    },
}

/// What transpiling one module gave.
struct Output {
    module: Module,
    /// The local files it imports (composition modules only).
    imports: Vec<String>,
    warnings: Vec<Diagnostic>,
}

fn convert(d: &OxcDiagnostic, code: Code, file: &str, idx: &LineIndex<'_>) -> Diagnostic {
    let mut out = if d.severity == OxcSeverity::Error {
        Diagnostic::error(code, d.message.to_string())
    } else {
        Diagnostic::warning(code, d.message.to_string())
    };
    let label = d
        .labels
        .iter()
        .find(|l| l.primary())
        .or_else(|| d.labels.first());
    if let Some(l) = label {
        let (line, col) = idx.position(l.offset());
        out = out.at(file, line, col);
        if let Some(text) = l.label() {
            out.help = Some(text.to_string());
        }
    } else {
        out.file = Some(file.to_string());
    }
    if let Some(help) = &d.help {
        out.help = Some(help.to_string());
    }
    out
}

fn located(d: Diagnostic, file: &str, idx: &LineIndex<'_>, span: Span) -> Diagnostic {
    let (line, col) = idx.position(span.start);
    d.at(file, line, col)
}

/// Finds references to globals the sandbox forbids. Type positions are skipped: `let d: Date`
/// names a type, not the global.
struct Policy<'s> {
    scoping: &'s Scoping,
    /// `(code, message, help, span)`.
    found: Vec<(Code, String, Option<String>, Span)>,
}

impl Policy<'_> {
    fn is_global(&self, id: &IdentifierReference<'_>) -> bool {
        id.reference_id
            .get()
            .is_none_or(|r| self.scoping.get_reference(r).symbol_id().is_none())
    }

    fn forbidden(name: &str) -> Option<(Code, String, Option<String>)> {
        match name {
            "eval" | "Function" => Some((
                codes::CODE_GENERATION,
                format!("`{name}` is not available in compositions"),
                Some("code generation from strings is disabled in the sandbox".into()),
            )),
            "require" => Some((
                codes::IMPORT,
                "require() is not available in compositions".into(),
                Some(format!("use `import {{ ... }} from \"{COMPOSE_MODULE}\"`")),
            )),
            _ => SANDBOX_GLOBALS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(n, why)| {
                    (
                        codes::SANDBOX_GLOBAL,
                        format!("`{n}` is not available in compositions: {why}"),
                        None,
                    )
                }),
        }
    }
}

impl<'a> Visit<'a> for Policy<'_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'a>) {
        if let Some((code, message, help)) = Self::forbidden(it.name.as_str())
            && self.is_global(it)
        {
            self.found.push((code, message, help, it.span));
        }
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        if let Expression::Identifier(object) = &it.object
            && self.is_global(object)
        {
            let property = it.property.name.as_str();
            if object.name == "Math" && property == "random" {
                self.found.push((
                    codes::SANDBOX_GLOBAL,
                    "`Math.random` is not available in compositions: use ctx.random(seed)".into(),
                    Some("ctx.random gives the same number on every frame and machine".into()),
                    it.span,
                ));
            } else if object.name == "globalThis"
                && let Some((code, message, help)) = Self::forbidden(property)
            {
                self.found.push((code, message, help, it.span));
            }
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_ts_import_equals_declaration(&mut self, it: &TSImportEqualsDeclaration<'a>) {
        if let TSModuleReference::ExternalModuleReference(_) = &it.module_reference {
            self.found.push((
                codes::IMPORT,
                "`import ... = require(...)` is not available in compositions".into(),
                Some(format!("use `import {{ ... }} from \"{COMPOSE_MODULE}\"`")),
                it.span,
            ));
        }
    }

    // Types are erased: names in them are not references to globals.
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}
    fn visit_ts_type_alias_declaration(&mut self, _: &TSTypeAliasDeclaration<'a>) {}
    fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'a>) {}
    fn visit_ts_class_implements(&mut self, _: &TSClassImplements<'a>) {}
}

/// Points every import and re-export of `program` at the module name `rename` gives.
fn rewrite_imports<'a>(
    program: &mut Program<'a>,
    allocator: &'a Allocator,
    rename: &dyn Fn(&str) -> Option<String>,
) {
    for statement in &mut program.body {
        let source = match statement {
            Statement::ImportDeclaration(d) => &mut d.source,
            Statement::ExportAllDeclaration(d) => &mut d.source,
            Statement::ExportFromDeclaration(d) => &mut d.source,
            _ => continue,
        };
        if let Some(name) = source.value.as_str().and_then(rename) {
            source.value = allocator.alloc_str(&name).into();
            source.raw = None;
        }
    }
}

/// Transpiles one module.
#[allow(clippy::too_many_lines)] // One pipeline, read top to bottom.
fn transpile_module(
    name: &str,
    source: &str,
    imports: &Imports<'_>,
) -> Result<Output, Vec<Diagnostic>> {
    let idx = LineIndex::new(source);
    let path = Path::new(name);
    let source_type = SourceType::from_path(path)
        .unwrap_or_else(|_| SourceType::tsx())
        .with_module(true);
    let allocator = Allocator::default();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut push = |d: Diagnostic, errors: &mut Vec<Diagnostic>| {
        if d.is_error() {
            errors.push(d);
        } else {
            warnings.push(d);
        }
    };

    // 1. Parse.
    let parsed = Parser::new(&allocator, source, source_type).parse();
    for d in parsed.diagnostics.iter() {
        push(convert(d, codes::SYNTAX, name, &idx), &mut errors);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut program = parsed.program;
    let record = parsed.module_record;

    // 2. Imports and exports.
    let mut local_imports = Vec::new();
    let mut renames: BTreeMap<String, String> = BTreeMap::new();
    match imports {
        Imports::Composition { files, is_entry } => {
            for (spec, requests) in &record.requested_modules {
                let spec = spec.as_str();
                let Some(request) = requests.iter().find(|r| !r.is_type) else {
                    continue;
                };
                if spec == COMPOSE_MODULE || spec == JSX_RUNTIME_MODULE {
                    continue;
                }
                if spec.starts_with("./") || spec.starts_with("../") {
                    if let Some(target) = resolve_relative(name, spec, files) {
                        renames.insert(spec.to_string(), target.clone());
                        local_imports.push(target);
                    } else {
                        errors.push(located(
                            Diagnostic::error(
                                codes::IMPORT,
                                format!("module \"{spec}\" is not among the composition's files"),
                            ),
                            name,
                            &idx,
                            request.span,
                        ));
                    }
                    continue;
                }
                errors.push(located(
                    Diagnostic::error(
                        codes::IMPORT,
                        format!("module \"{spec}\" is not available in compositions"),
                    )
                    .with_help(format!(
                        "compositions are self-contained: import \"{COMPOSE_MODULE}\" and the composition's own files"
                    )),
                    name,
                    &idx,
                    request.span,
                ));
            }
            for d in &record.dynamic_imports {
                errors.push(located(
                    Diagnostic::error(
                        codes::DYNAMIC_IMPORT,
                        "import() is not available in compositions",
                    )
                    .with_help("use a static import of the composition's own files"),
                    name,
                    &idx,
                    d.span,
                ));
            }
            let has_default = record
                .local_export_entries
                .iter()
                .chain(record.indirect_export_entries.iter())
                .any(|e| e.export_name.is_default());
            if *is_entry && !has_default {
                errors.push(
                    Diagnostic::error(
                        codes::NO_DEFAULT_EXPORT,
                        "the entry module has no default export",
                    )
                    .with_help("end it with `export default defineComposition({ ... })`")
                    .at(name, 1, 1),
                );
            }
        }
        Imports::Trusted { map } => {
            for (spec, requests) in &record.requested_modules {
                if requests.iter().all(|r| r.is_type) {
                    continue;
                }
                let spec = spec.as_str();
                match map(spec) {
                    Some(target) => {
                        renames.insert(spec.to_string(), target);
                    }
                    None => errors.push(Diagnostic::error(
                        codes::IMPORT,
                        format!("{name}: no module for \"{spec}\""),
                    )),
                }
            }
        }
    }

    // 3. Early errors, then the policy on global references.
    let semantic = SemanticBuilder::new()
        .with_check_syntax_error(true)
        .build(&program);
    for d in semantic.diagnostics.iter() {
        push(convert(d, codes::SEMANTIC, name, &idx), &mut errors);
    }
    let semantic = semantic.semantic;
    if let Imports::Composition { .. } = imports {
        let mut policy = Policy {
            scoping: semantic.scoping(),
            found: Vec::new(),
        };
        policy.visit_program(&program);
        for (code, message, help, span) in policy.found {
            let mut d = Diagnostic::error(code, message);
            d.help = help;
            errors.push(located(d, name, &idx, span));
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let scoping = semantic.into_scoping();

    // 4. Strip TypeScript, lower JSX (automatic runtime, production mode).
    let options = TransformOptions {
        jsx: JsxOptions {
            runtime: JsxRuntime::Automatic,
            import_source: Some(COMPOSE_MODULE.to_string()),
            development: false,
            pure: false,
            display_name_plugin: false,
            ..JsxOptions::enable()
        },
        ..TransformOptions::default()
    };
    let transformed =
        Transformer::new(&allocator, path, &options).build_with_scoping(scoping, &mut program);
    for d in transformed.diagnostics.iter() {
        push(convert(d, codes::TRANSFORM, name, &idx), &mut errors);
    }
    if !errors.is_empty() {
        return Err(errors);
    }

    // 5. Local imports point at module names; print ASCII-only JS without comments, with a
    // source map (QuickJS reports byte columns, which equal UTF-16 columns only for ASCII).
    rewrite_imports(&mut program, &allocator, &|spec| renames.get(spec).cloned());
    let out = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(path.to_path_buf()),
            ascii_only: true,
            // Comments are not needed at run time, and may hold non-ASCII text.
            comments: CommentOptions::disabled(),
            ..CodegenOptions::default()
        })
        .build(&program);
    let mut map = SourceMap::default();
    if let Some(sm) = &out.map {
        for token in sm.get_tokens() {
            let line = token.get_dst_line() as usize;
            if map.lines.len() <= line {
                map.lines.resize_with(line + 1, Vec::new);
            }
            map.lines[line].push((
                token.get_dst_col(),
                token.get_src_line(),
                token.get_src_col(),
            ));
        }
        for line in &mut map.lines {
            line.sort_by_key(|t| t.0);
        }
    }
    local_imports.sort();
    local_imports.dedup();
    let mut deps: Vec<String> = renames.into_values().collect();
    deps.sort();
    deps.dedup();
    Ok(Output {
        module: Module {
            name: name.to_string(),
            js: out.code,
            map,
            deps,
        },
        imports: local_imports,
        warnings,
    })
}

/// Transpiles a module of the trusted runtime (`@cutweave/compose` and the host harness): no
/// sandbox policy; imports resolve through `map`.
pub(crate) fn transpile_trusted(
    name: &str,
    file_name: &str,
    source: &str,
    map: &dyn Fn(&str) -> Option<String>,
) -> Result<Module, String> {
    let out = transpile_module(file_name, source, &Imports::Trusted { map }).map_err(|errors| {
        errors
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    Ok(Module {
        name: name.to_string(),
        ..out.module
    })
}

fn check_sources(sources: &Sources) -> Vec<Diagnostic> {
    let mut errors = Vec::new();
    if !sources.files.contains_key(&sources.entry) {
        errors.push(Diagnostic::error(
            codes::SOURCES,
            format!(
                "the entry file \"{}\" is not among the files",
                sources.entry
            ),
        ));
    }
    if sources.files.len() > MAX_FILES {
        errors.push(Diagnostic::error(
            codes::SOURCES,
            format!(
                "{} files; a composition has at most {MAX_FILES}",
                sources.files.len()
            ),
        ));
    }
    let mut total = 0usize;
    for (name, text) in &sources.files {
        total += text.len();
        if !is_valid_file_name(name) {
            errors.push(
                Diagnostic::error(
                    codes::SOURCES,
                    format!("\"{name}\" is not a valid composition file name"),
                )
                .with_help(
                    "use a relative path with `/`, parts of letters, digits, `_`, `-` and `.`, \
                     ending in .ts, .tsx, .js or .jsx",
                ),
            );
        }
        if text.len() > MAX_FILE_BYTES {
            errors.push(
                Diagnostic::error(
                    codes::SOURCES,
                    format!("{} bytes; a file has at most {MAX_FILE_BYTES}", text.len()),
                )
                .at(name.as_str(), 1, 1),
            );
        }
    }
    if total > MAX_TOTAL_BYTES {
        errors.push(Diagnostic::error(
            codes::SOURCES,
            format!("{total} bytes of source; a composition has at most {MAX_TOTAL_BYTES}"),
        ));
    }
    errors
}

/// Compiles a composition: every module reachable from the entry, or every error found.
///
/// # Errors
/// A [`CompileError`] with the diagnostics when a module does not parse, breaks the sandbox
/// policy or does not transform, or when the sources themselves are malformed.
pub fn compile(sources: &Sources) -> Result<Compiled, CompileError> {
    let mut errors = check_sources(sources);
    if !errors.is_empty() {
        return Err(CompileError {
            diagnostics: errors,
        });
    }
    let mut warnings = Vec::new();
    let mut modules = Vec::new();
    let mut seen = BTreeSet::from([sources.entry.clone()]);
    let mut queue = VecDeque::from([sources.entry.clone()]);
    while let Some(name) = queue.pop_front() {
        let Some(text) = sources.files.get(&name) else {
            continue;
        };
        let imports = Imports::Composition {
            files: &sources.files,
            is_entry: name == sources.entry,
        };
        match transpile_module(&name, text, &imports) {
            Ok(out) => {
                warnings.extend(out.warnings);
                for target in out.imports {
                    if seen.insert(target.clone()) {
                        queue.push_back(target);
                    }
                }
                modules.push(out.module);
            }
            Err(e) => errors.extend(e),
        }
    }
    let by_position = |d: &Diagnostic| (d.file.clone(), d.line, d.col);
    if !errors.is_empty() {
        errors.sort_by_key(by_position);
        warnings.sort_by_key(by_position);
        errors.extend(warnings);
        return Err(CompileError {
            diagnostics: errors,
        });
    }
    warnings.sort_by_key(by_position);
    let modules = dependency_order(modules).map_err(|cycle| CompileError {
        diagnostics: vec![
            Diagnostic::error(codes::IMPORT, format!("import cycle: {}", cycle.join(" -> ")))
                .with_help("compositions cannot import in a circle: move the shared code into a module both import")
                .at(cycle[0].clone(), 1, 1),
        ],
    })?;
    Ok(Compiled {
        entry: sources.entry.clone(),
        modules: Arc::new(modules),
        warnings,
        hash: sources.hash(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errors(src: &str) -> Vec<(Code, u32, u32)> {
        let e = compile(&Sources::single("c.tsx", src)).expect_err("does not compile");
        e.diagnostics
            .iter()
            .filter(|d| d.is_error())
            .map(|d| (d.code, d.line.unwrap_or(0), d.col.unwrap_or(0)))
            .collect()
    }

    const OK: &str = r#"import { defineComposition, p, Rect, Group } from "@cutweave/compose";
type Props = { w: number };
export default defineComposition({
  id: "t.ok",
  props: p.object({ w: p.number().default(10) }),
  duration: 1,
  render: ({ props }: { props: Props }) => (<Group><Rect w={props.w} h={5} /></Group>),
});
"#;

    #[test]
    fn tsx_becomes_jsx_runtime_calls() {
        let c = compile(&Sources::single("ok.tsx", OK)).expect("compiles");
        let js = c.js("ok.tsx").expect("module");
        assert!(js.contains("\"@cutweave/compose/jsx-runtime\""), "{js}");
        assert!(!js.contains("type Props"), "types stripped: {js}");
        assert!(!js.contains("<Rect"), "JSX lowered: {js}");
        assert!(!js.contains("jsx-dev-runtime"), "production mode: {js}");
        assert!(js.is_ascii());
        assert!(c.warnings().is_empty(), "{:?}", c.warnings());
    }

    #[test]
    fn a_syntax_error_names_its_line_and_column() {
        assert_eq!(
            errors("export default 1;\nconst x = (;\n"),
            [(codes::SYNTAX, 2, 12)]
        );
    }

    #[test]
    fn foreign_and_dynamic_imports_are_rejected_type_imports_are_not() {
        let src = "import fs from \"fs\";\nimport type { X } from \"anything\";\n\
                   export default () => import(\"./x\");\n";
        let mut got = errors(src);
        got.sort();
        assert_eq!(
            got,
            [(codes::IMPORT, 1, 16), (codes::DYNAMIC_IMPORT, 3, 22)]
        );
    }

    #[test]
    fn code_generation_and_require_are_rejected_unless_shadowed() {
        let src = "const a = eval(\"1\");\nconst b = require(\"fs\");\nconst c = new Function(\"x\");\n\
                   function f() { const require = (s: string) => s; return require(\"ok\"); }\n\
                   export default [a, b, c, f];\n";
        let mut got: Vec<_> = errors(src).into_iter().map(|(c, l, _)| (c, l)).collect();
        got.sort();
        assert_eq!(
            got,
            [
                (codes::IMPORT, 2),
                (codes::CODE_GENERATION, 1),
                (codes::CODE_GENERATION, 3)
            ]
        );
    }

    #[test]
    fn sandbox_globals_are_rejected_in_values_not_in_types() {
        let src = "let d: Date | undefined;\ntype P = typeof process;\n\
                   export default () => [fetch, Date.now(), Math.random(), globalThis.setTimeout, performance];\n";
        let got: Vec<_> = errors(src)
            .into_iter()
            .map(|(c, l, col)| (c, l, col))
            .collect();
        assert_eq!(
            got,
            [
                (codes::SANDBOX_GLOBAL, 3, 23),
                (codes::SANDBOX_GLOBAL, 3, 30),
                (codes::SANDBOX_GLOBAL, 3, 42),
                (codes::SANDBOX_GLOBAL, 3, 57),
                (codes::SANDBOX_GLOBAL, 3, 80),
            ]
        );
    }

    #[test]
    fn the_entry_needs_a_default_export() {
        assert_eq!(
            errors("export const x = 1;"),
            [(codes::NO_DEFAULT_EXPORT, 1, 1)]
        );
    }

    #[test]
    fn local_modules_resolve_and_are_renamed() {
        let sources = Sources::new(
            "index.tsx",
            [
                (
                    "index.tsx".to_string(),
                    "import { k } from \"./lib/k\";\nimport { j } from \"./lib\";\nexport default k + j;\n"
                        .to_string(),
                ),
                ("lib/k.ts".to_string(), "export const k: number = 1;\n".to_string()),
                ("lib/index.ts".to_string(), "export { k as j } from \"./k.ts\";\n".to_string()),
                ("unused.ts".to_string(), "this is not even valid".to_string()),
            ],
        );
        let c = compile(&sources).expect("compiles");
        let index = c.js("index.tsx").expect("entry");
        assert!(index.contains("\"lib/k.ts\""), "{index}");
        assert!(index.contains("\"lib/index.ts\""), "{index}");
        assert!(c.js("lib/index.ts").expect("lib").contains("\"lib/k.ts\""));
        assert!(
            c.js("unused.ts").is_none(),
            "unreachable files are not compiled"
        );
    }

    #[test]
    fn a_missing_local_module_and_an_escape_are_errors() {
        let sources = Sources::new(
            "a/index.ts",
            [(
                "a/index.ts".to_string(),
                "import { x } from \"./nope\";\nimport { y } from \"../../etc/passwd\";\nexport default x + y;\n"
                    .to_string(),
            )],
        );
        let e = compile(&sources).expect_err("unresolved");
        let got: Vec<_> = e.diagnostics.iter().map(|d| (d.code, d.line)).collect();
        assert_eq!(got, [(codes::IMPORT, Some(1)), (codes::IMPORT, Some(2))]);
    }

    #[test]
    fn modules_come_after_their_imports_and_cycles_are_errors() {
        let file = |name: &str, text: &str| (name.to_string(), text.to_string());
        let c = compile(&Sources::new(
            "a.ts",
            [
                file(
                    "a.ts",
                    "import { b } from \"./b\";
import { c } from \"./c\";
export default b + c;
",
                ),
                file(
                    "b.ts",
                    "import { c } from \"./c\";
export const b = c;
",
                ),
                file(
                    "c.ts",
                    "export const c = 1;
",
                ),
            ],
        ))
        .expect("compiles");
        let names: Vec<_> = c.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["c.ts", "b.ts", "a.ts"]);
        let e = compile(&Sources::new(
            "a.ts",
            [
                file(
                    "a.ts",
                    "import { b } from \"./b\";
export default b;
export const a = 1;
",
                ),
                file(
                    "b.ts",
                    "import { a } from \"./a\";
export const b = a;
",
                ),
            ],
        ))
        .expect_err("a cycle");
        assert_eq!(e.diagnostics[0].code, codes::IMPORT);
        assert_eq!(
            e.diagnostics[0].message,
            "import cycle: a.ts -> b.ts -> a.ts"
        );
    }

    #[test]
    fn file_names_follow_the_grammar() {
        for good in ["index.tsx", "lib/a-b_c.ts", "x.js", "a/b/c.jsx", "v1.2.ts"] {
            assert!(is_valid_file_name(good), "{good}");
        }
        for bad in [
            "../x.ts",
            "/abs.ts",
            "a//b.ts",
            ".hidden.ts",
            "x.json",
            "a\\b.ts",
            "@cutweave/compose.ts",
            "x.ts/",
            ".ts",
            "c:/x.ts",
        ] {
            assert!(!is_valid_file_name(bad), "{bad}");
        }
        let e = compile(&Sources::single("../x.ts", "export default 1")).expect_err("bad name");
        assert_eq!(e.diagnostics[0].code, codes::SOURCES);
        let e = compile(&Sources::new("missing.ts", [])).expect_err("no entry");
        assert_eq!(e.diagnostics[0].code, codes::SOURCES);
    }

    #[test]
    fn the_source_map_leads_back_to_the_tsx() {
        let src = "type T = number;\nexport default function f(x: T) {\n  throw new Error(\"boom\");\n}\n";
        let c = compile(&Sources::single("m.ts", src)).expect("compiles");
        let js = c.js("m.ts").expect("module");
        let (line, col) = js
            .lines()
            .enumerate()
            .find_map(|(i, l)| l.find("throw").map(|c| (to_u32(i + 1), to_u32(c + 1))))
            .expect("throw in output");
        assert_eq!(c.original("m.ts", line, col), Some((3, 3)));
    }

    #[test]
    fn the_hash_covers_names_and_texts() {
        let a = Sources::single("a.ts", "export default 1");
        assert_eq!(a.hash(), Sources::single("a.ts", "export default 1").hash());
        assert_ne!(a.hash(), Sources::single("b.ts", "export default 1").hash());
        assert_ne!(a.hash(), Sources::single("a.ts", "export default 2").hash());
    }
}
