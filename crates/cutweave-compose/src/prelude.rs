// SPDX-License-Identifier: GPL-3.0-or-later
//! The trusted modules every runtime loads before a composition: the `@cutweave/compose` package
//! (WP-3B.02, `packages/compose-runtime/src`, MIT OR Apache-2.0), transpiled from its TypeScript
//! source once per process, and the host harness (`harness.js`), which hardens the realm and is
//! how the Rust host calls `describe` and `renderFrame`.
//!
//! The package's own files import each other relatively (`./props.ts`); they become modules named
//! `@cutweave/compose/src/<file>`, except the three entry points, which keep their public names.

use std::sync::OnceLock;

use crate::transpile::{self, COMPOSE_MODULE, JSX_RUNTIME_MODULE, Module};

/// The host entry of `@cutweave/compose`.
pub(crate) const HOST_MODULE: &str = "@cutweave/compose/host";
/// The harness: hardening plus the functions the Rust host calls.
pub(crate) const HARNESS_MODULE: &str = "cutweave:harness";

macro_rules! package_file {
    ($file:literal) => {
        (
            $file,
            include_str!(concat!("../../../packages/compose-runtime/src/", $file)),
        )
    };
}

/// The package's runtime files (type-only files such as `scene-defs.ts` are erased by the
/// imports that name them).
const PACKAGE: &[(&str, &str)] = &[
    package_file!("index.ts"),
    package_file!("jsx-runtime.ts"),
    package_file!("host.ts"),
    package_file!("composition.ts"),
    package_file!("context.ts"),
    package_file!("math.ts"),
    package_file!("nodes.ts"),
    package_file!("props.ts"),
    package_file!("random.ts"),
];

const HARNESS: &str = include_str!("harness.js");

/// The module name of a package file.
fn module_name(file: &str) -> String {
    match file {
        "index.ts" => COMPOSE_MODULE.to_string(),
        "jsx-runtime.ts" => JSX_RUNTIME_MODULE.to_string(),
        "host.ts" => HOST_MODULE.to_string(),
        other => format!("{COMPOSE_MODULE}/src/{other}"),
    }
}

/// The module a package file's import names.
fn package_import(spec: &str) -> Option<String> {
    let file = spec.strip_prefix("./")?;
    PACKAGE
        .iter()
        .any(|(f, _)| *f == file)
        .then(|| module_name(file))
}

/// The module the harness's import names.
fn harness_import(spec: &str) -> Option<String> {
    [COMPOSE_MODULE, HOST_MODULE]
        .contains(&spec)
        .then(|| spec.to_string())
}

fn build() -> Result<Vec<Module>, String> {
    let mut modules = Vec::with_capacity(PACKAGE.len() + 1);
    for (file, source) in PACKAGE {
        modules.push(transpile::transpile_trusted(
            &module_name(file),
            file,
            source,
            &package_import,
        )?);
    }
    modules.push(transpile::transpile_trusted(
        HARNESS_MODULE,
        "harness.js",
        HARNESS,
        &harness_import,
    )?);
    transpile::dependency_order(modules)
        .map_err(|cycle| format!("import cycle: {}", cycle.join(" -> ")))
}

/// The trusted modules, transpiled on first use.
///
/// # Errors
/// The transpiler's messages if the package does not transpile (a build defect, which the unit
/// test below catches before anything ships).
pub(crate) fn modules() -> Result<&'static [Module], &'static str> {
    static MODULES: OnceLock<Result<Vec<Module>, String>> = OnceLock::new();
    match MODULES.get_or_init(build) {
        Ok(m) => Ok(m),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_package_and_the_harness_transpile() {
        let modules = modules().expect("prelude transpiles");
        let names: Vec<_> = modules.iter().map(|m| m.name.as_str()).collect();
        // Every module comes after the modules it imports; the harness is last.
        for (i, m) in modules.iter().enumerate() {
            for dep in &m.deps {
                let at = names.iter().position(|n| n == dep).expect("a known module");
                assert!(at < i, "{} comes before its import {dep}", m.name);
            }
        }
        assert_eq!(names.last(), Some(&HARNESS_MODULE));
        for name in [COMPOSE_MODULE, JSX_RUNTIME_MODULE, HOST_MODULE] {
            assert!(names.contains(&name), "{name}");
        }
        for m in modules {
            assert!(m.js.is_ascii(), "{}", m.name);
            assert!(
                !m.js.contains("from \"./"),
                "{} keeps a relative import",
                m.name
            );
        }
    }
}
