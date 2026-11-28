// SPDX-License-Identifier: GPL-3.0-or-later
//! The bundled font set (WP-3A.02): `fetch-fonts` and `check-fonts`.
//!
//! Fonts are fetched, never committed (product owner decision 2026-11-28). What is committed is
//! `assets/fonts/manifest.toml` (one fixed URL and SHA-256 per file) and
//! `assets/fonts/LICENSES.json` (one SPDX `OFL-1.1` entry per family). Files land in the
//! git-ignored `assets/fonts/<file>`. Downloads go through `curl`, like the test-media corpus.
//!
//! `check-fonts` is run by `license-headers --check` (so by `just check`, `check-affected` and
//! `cargo xtask ci`). It fails when a family has no OFL-1.1 entry, when an entry is incomplete or
//! unused, when a URL is not from an allowed source, when a hash is not pinned, when the
//! bundled payload is over the budget, and when a font file sits in `assets/fonts/` that the
//! manifest does not list. Fetched files are hash-checked too (missing ones are not an error).

use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::corpus::{curl_download, sha256_file};

/// Where the manifest and the licence table live, below the workspace root.
pub const DIR: &str = "assets/fonts";

/// URL prefixes fonts may be fetched from (the owner's allowlist).
const SOURCES: &[&str] = &[
    "https://raw.githubusercontent.com/google/fonts/",
    "https://raw.githubusercontent.com/notofonts/",
    "https://github.com/google/fonts/",
    "https://github.com/notofonts/",
];

/// The only licence a font here may carry.
pub const SPDX: &str = "OFL-1.1";

const FONT_EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "otc", "woff", "woff2"];

/// The manifest file.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// Largest total size of the `bundled` files, in bytes.
    pub payload_budget_bytes: u64,
    /// The files.
    #[serde(default)]
    pub font: Vec<FontFile>,
}

/// One font file.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)] // descriptive fields (style, weights, category) are the manifest's contract
#[serde(deny_unknown_fields)]
pub struct FontFile {
    pub family: String,
    /// Path below `assets/fonts/`.
    pub file: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub style: String,
    pub weights: String,
    pub category: String,
    /// `bundled` ships in the installer; `pack` is a downloadable pack.
    pub tier: String,
}

/// One row of `LICENSES.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LicenseEntry {
    pub family: String,
    pub spdx: String,
    pub copyright: String,
    pub source_url: String,
}

/// Parses the manifest.
pub fn parse_manifest(text: &str) -> Result<Manifest, String> {
    toml::from_str(text).map_err(|e| format!("manifest.toml: {e}"))
}

/// Parses the licence table.
pub fn parse_licenses(text: &str) -> Result<Vec<LicenseEntry>, String> {
    serde_json::from_str(text).map_err(|e| format!("LICENSES.json: {e}"))
}

/// Every problem the manifest, the licence table and the files present have. Empty: fine.
/// `present` is the font files found under `assets/fonts/`, relative to it with `/`.
pub fn problems(
    manifest: &Manifest,
    licenses: &[LicenseEntry],
    present: &BTreeSet<String>,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut files = BTreeSet::new();
    let mut bundled = 0_u64;
    for f in &manifest.font {
        if !files.insert(f.file.as_str()) {
            out.push(format!("{}: listed twice", f.file));
        }
        if f.family.trim().is_empty() {
            out.push(format!("{}: empty family", f.file));
        }
        if !SOURCES.iter().any(|s| f.url.starts_with(s)) {
            out.push(format!(
                "{}: url is not from an allowed source ({})",
                f.file,
                SOURCES.join(", ")
            ));
        }
        if f.sha256.len() != 64 || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            out.push(format!("{}: sha256 is not pinned", f.file));
        }
        if f.size == 0 {
            out.push(format!("{}: size is not pinned", f.file));
        }
        if f.file.contains("..") || f.file.starts_with('/') || f.file.contains('\\') {
            out.push(format!("{}: file must be a relative path with `/`", f.file));
        }
        match f.tier.as_str() {
            "bundled" => bundled += f.size,
            "pack" => {}
            other => out.push(format!("{}: unknown tier `{other}`", f.file)),
        }
    }
    if bundled > manifest.payload_budget_bytes {
        out.push(format!(
            "bundled payload is {bundled} bytes, over the budget of {}",
            manifest.payload_budget_bytes
        ));
    }
    let families: BTreeSet<&str> = manifest.font.iter().map(|f| f.family.as_str()).collect();
    for family in &families {
        match licenses.iter().find(|l| l.family == *family) {
            None => out.push(format!("{family}: no entry in LICENSES.json")),
            Some(l) => {
                if l.spdx != SPDX {
                    out.push(format!("{family}: licence is `{}`, not {SPDX}", l.spdx));
                }
                if l.copyright.trim().is_empty() {
                    out.push(format!("{family}: empty copyright line"));
                }
                if !l.source_url.starts_with("https://") {
                    out.push(format!("{family}: source_url must be an https URL"));
                }
            }
        }
    }
    let mut seen = BTreeSet::new();
    for l in licenses {
        if !seen.insert(l.family.as_str()) {
            out.push(format!("{}: two entries in LICENSES.json", l.family));
        }
        if !families.contains(l.family.as_str()) {
            out.push(format!(
                "{}: licence entry for a family the manifest does not list",
                l.family
            ));
        }
    }
    for file in present {
        if !files.contains(file.as_str()) {
            out.push(format!(
                "{file}: font file not listed in manifest.toml (no licence entry)"
            ));
        }
    }
    out
}

fn fonts_dir(root: &Path) -> PathBuf {
    root.join(DIR)
}

fn load(root: &Path) -> Result<(Manifest, Vec<LicenseEntry>), String> {
    let dir = fonts_dir(root);
    let read =
        |name: &str| fs::read_to_string(dir.join(name)).map_err(|e| format!("{DIR}/{name}: {e}"));
    Ok((
        parse_manifest(&read("manifest.toml")?)?,
        parse_licenses(&read("LICENSES.json")?)?,
    ))
}

/// The font files below `dir`, relative with `/`.
fn present_fonts(dir: &Path) -> BTreeSet<String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| FONT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
                && let Ok(rel) = path.strip_prefix(base)
            {
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out);
    out
}

/// `cargo xtask check-fonts`.
pub fn check(root: &Path) -> bool {
    let (manifest, licenses) = match load(root) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("check-fonts: {e}");
            return false;
        }
    };
    let dir = fonts_dir(root);
    let present = present_fonts(&dir);
    let mut found = problems(&manifest, &licenses, &present);
    // Fetched files must match their pinned hash; files not fetched yet are not an error.
    for f in &manifest.font {
        let path = dir.join(&f.file);
        if path.is_file() {
            match sha256_file(&path) {
                Ok(h) if h == f.sha256 => {}
                Ok(h) => found.push(format!(
                    "{}: sha256 is {h}, the manifest says {}",
                    f.file, f.sha256
                )),
                Err(e) => found.push(format!("{}: {e}", f.file)),
            }
        }
    }
    for p in &found {
        eprintln!("check-fonts: {p}");
    }
    if found.is_empty() {
        let bundled: u64 = manifest
            .font
            .iter()
            .filter(|f| f.tier == "bundled")
            .map(|f| f.size)
            .sum();
        println!(
            "check-fonts: ok ({} files, {} families, bundled payload {bundled} of {} bytes)",
            manifest.font.len(),
            licenses.len(),
            manifest.payload_budget_bytes
        );
    }
    found.is_empty()
}

/// `cargo xtask fetch-fonts [--packs]`: downloads what is missing or wrong into `assets/fonts/`.
pub fn fetch(root: &Path, args: &[String]) -> bool {
    let mut packs = false;
    for a in args {
        match a.as_str() {
            "--packs" => packs = true,
            other => {
                eprintln!("fetch-fonts: unknown flag `{other}` (use --packs)");
                return false;
            }
        }
    }
    let (manifest, _) = match load(root) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("fetch-fonts: {e}");
            return false;
        }
    };
    let dir = fonts_dir(root);
    let mut ok = true;
    for f in &manifest.font {
        if f.tier == "pack" && !packs {
            println!("skip {} (pack; use --packs)", f.file);
            continue;
        }
        let dest = dir.join(&f.file);
        if sha256_file(&dest).is_ok_and(|h| h == f.sha256) {
            println!("ok   {}", f.file);
            continue;
        }
        if let Some(parent) = dest.parent()
            && let Err(e) = fs::create_dir_all(parent)
        {
            eprintln!("fetch-fonts: {}: {e}", f.file);
            ok = false;
            continue;
        }
        let part = dest.with_extension("part");
        let _ = fs::remove_file(&part);
        let result = curl_download(&f.url, &part).and_then(|()| match sha256_file(&part) {
            Ok(h) if h == f.sha256 => fs::rename(&part, &dest).map_err(|e| e.to_string()),
            Ok(h) => Err(format!("sha256 is {h}, expected {}", f.sha256)),
            Err(e) => Err(e.to_string()),
        });
        match result {
            Ok(()) => println!("got  {} ({} bytes)", f.file, f.size),
            Err(e) => {
                let _ = fs::remove_file(&part);
                eprintln!("fetch-fonts: {}: {e}", f.file);
                ok = false;
            }
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(family: &str, name: &str, tier: &str, size: u64) -> FontFile {
        FontFile {
            family: family.into(),
            file: name.into(),
            url: format!("https://raw.githubusercontent.com/google/fonts/abc/ofl/x/{name}"),
            sha256: "a".repeat(64),
            size,
            style: "normal".into(),
            weights: "400".into(),
            category: "sans-serif".into(),
            tier: tier.into(),
        }
    }

    fn entry(family: &str) -> LicenseEntry {
        LicenseEntry {
            family: family.into(),
            spdx: SPDX.into(),
            copyright: "Copyright 2020 The X Project Authors".into(),
            source_url: "https://github.com/google/fonts/tree/abc/ofl/x".into(),
        }
    }

    fn manifest(fonts: Vec<FontFile>) -> Manifest {
        Manifest {
            payload_budget_bytes: 1000,
            font: fonts,
        }
    }

    #[test]
    fn a_complete_set_is_clean() {
        let m = manifest(vec![
            file("A", "a/A.ttf", "bundled", 100),
            file("B", "b/B.ttf", "pack", 5000),
        ]);
        let present = BTreeSet::from(["a/A.ttf".to_owned()]);
        assert_eq!(
            problems(&m, &[entry("A"), entry("B")], &present),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_family_without_an_entry_fails() {
        let m = manifest(vec![
            file("A", "a/A.ttf", "bundled", 100),
            file("B", "b/B.ttf", "bundled", 100),
        ]);
        let p = problems(&m, &[entry("A")], &BTreeSet::new());
        assert_eq!(p, ["B: no entry in LICENSES.json"]);
    }

    #[test]
    fn a_wrong_or_incomplete_entry_fails() {
        let m = manifest(vec![file("A", "a/A.ttf", "bundled", 100)]);
        let mut e = entry("A");
        e.spdx = "Apache-2.0".into();
        e.copyright = " ".into();
        let p = problems(&m, &[e], &BTreeSet::new());
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].contains("not OFL-1.1"));
    }

    #[test]
    fn an_unlisted_font_file_and_an_unused_entry_fail() {
        let m = manifest(vec![file("A", "a/A.ttf", "bundled", 100)]);
        let present = BTreeSet::from(["z/Z.ttf".to_owned()]);
        let p = problems(&m, &[entry("A"), entry("Q")], &present);
        assert_eq!(p.len(), 2, "{p:?}");
    }

    #[test]
    fn the_payload_budget_counts_only_bundled_files() {
        let m = manifest(vec![
            file("A", "a/A.ttf", "bundled", 600),
            file("B", "b/B.ttf", "bundled", 600),
        ]);
        let p = problems(&m, &[entry("A"), entry("B")], &BTreeSet::new());
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("over the budget"));
    }

    #[test]
    fn a_url_from_elsewhere_and_an_unpinned_hash_fail() {
        let mut f = file("A", "a/A.ttf", "bundled", 100);
        f.url = "https://example.com/A.ttf".into();
        f.sha256 = "PENDING".into();
        let p = problems(&manifest(vec![f]), &[entry("A")], &BTreeSet::new());
        assert_eq!(p.len(), 2, "{p:?}");
    }

    #[test]
    fn the_committed_manifest_passes() {
        let root = crate::workspace_root();
        let (m, l) = load(&root).expect("manifest and licences parse");
        let p = problems(&m, &l, &BTreeSet::new());
        assert!(p.is_empty(), "{p:?}");
        let bundled: u64 = m
            .font
            .iter()
            .filter(|f| f.tier == "bundled")
            .map(|f| f.size)
            .sum();
        assert!(
            bundled <= 25 * 1000 * 1000,
            "installer font payload is {bundled} bytes"
        );
    }
}
