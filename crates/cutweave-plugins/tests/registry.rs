// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-3B.01 acceptance tests on the fixture plugin folders (`tests/fixtures`): discovery and
//! load time, diagnostics with file and line, contribution errors, plugins installed twice,
//! `PluginRef` resolution and placeholders, project pins, the hot-reload hook and the schema
//! snapshots.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::items_after_statements,
    missing_docs
)]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use cutweave_plugins::{
    ContributionKind, ContributionRegistry, DiagnosticCode, MissingReason, PlaceholderReason,
    PluginPin, PluginRef, PluginRoot, PluginSource, PluginStatus, Resolution, Severity,
    SharedRegistry, kind_schemas, manifest_schema,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

fn fixture_roots() -> Vec<PluginRoot> {
    vec![
        PluginRoot::bundled(fixtures().join("bundled")),
        PluginRoot::user(fixtures().join("user")),
    ]
}

fn statuses(r: &ContributionRegistry) -> Vec<(String, PluginSource, PluginStatus)> {
    r.plugins()
        .map(|p| (p.label(), p.source(), p.status()))
        .collect()
}

fn ids(r: &ContributionRegistry, kind: Option<ContributionKind>) -> Vec<String> {
    r.contributions(kind).map(|c| c.id.to_string()).collect()
}

/// Acceptance: the fixture plugin folders load in under 50 ms (best of three loads, so the
/// first read of the files from disk does not count), with every plugin in the state it should
/// be in.
#[test]
fn the_fixture_plugin_folders_load_in_under_50_ms() {
    let mut best = Duration::MAX;
    let mut registry = ContributionRegistry::new();
    for _ in 0..3 {
        let started = Instant::now();
        registry = ContributionRegistry::load(fixture_roots());
        best = best.min(started.elapsed());
    }
    println!("fixture plugins loaded in {best:?}");
    assert!(best < Duration::from_millis(50), "took {best:?}");

    use PluginSource::{Bundled, User};
    use PluginStatus::{Failed, Loaded, Shadowed};
    assert_eq!(
        statuses(&registry),
        vec![
            ("cutweave.broken".into(), Bundled, Failed),
            ("cutweave.fx-core".into(), Bundled, Loaded),
            ("cutweave.looks-core".into(), Bundled, Loaded),
            ("cutweave.partial".into(), Bundled, Loaded),
            ("cutweave.fx-core".into(), User, Shadowed),
            ("com.example.glitch".into(), User, Loaded),
        ],
        "`not-a-plugin` has no manifest and is skipped"
    );
    assert_eq!(
        ids(&registry, None),
        [
            "com.example.glitch.rgb-split",
            "cutweave.anim.in.fade",
            "cutweave.cap.bold-pop",
            "cutweave.comp.lower-third",
            "cutweave.flt.warm",
            "cutweave.fx.cross-dissolve",
            "cutweave.fx.gaussian-blur",
            "cutweave.pack.basic-stickers",
            "cutweave.partial.ok",
            "cutweave.txp.clean-bold",
        ]
    );
    for kind in ContributionKind::ALL {
        assert!(
            registry.contributions(Some(kind)).next().is_some(),
            "no {kind:?} in the fixtures"
        );
    }

    let blur = registry.contribution("cutweave.fx.gaussian-blur").unwrap();
    assert_eq!(blur.plugin.as_str(), "cutweave.fx-core");
    assert_eq!(blur.plugin_version.as_str(), "1.0.0");
    assert_eq!(blur.name.as_deref(), Some("Gaussian blur"));
    assert_eq!(blur.tags, ["blur", "soft"], "the manifest's tags win");
    assert_eq!(blur.subkind.as_deref(), Some("effect"));
    assert_eq!(blur.reference.to_string(), "cutweave.fx.gaussian-blur@1");
    assert!(
        blur.file
            .ends_with(Path::new("gaussian-blur").join("effect.toml"))
    );
    let dissolve = registry.contribution("cutweave.fx.cross-dissolve").unwrap();
    assert_eq!(dissolve.subkind.as_deref(), Some("transition"));
    assert_eq!(dissolve.tags, ["dissolve", "fade"], "the file's tags");
    let fade = registry.contribution("cutweave.anim.in.fade").unwrap();
    assert_eq!(
        (
            fade.version.get(),
            fade.name.as_deref(),
            fade.subkind.as_deref()
        ),
        (2, Some("Fade in"), Some("in"))
    );
    let stickers = registry
        .contribution("cutweave.pack.basic-stickers")
        .unwrap();
    assert_eq!(stickers.subkind.as_deref(), Some("sticker"));
    let preset = registry.contribution("cutweave.txp.clean-bold").unwrap();
    assert_eq!(preset.kind, ContributionKind::TextPreset);
    assert_eq!(preset.name.as_deref(), Some("Clean Bold"));
}

/// Acceptance: a malformed manifest yields diagnostics with the file and the line.
#[test]
fn malformed_manifests_give_diagnostics_with_file_and_line() {
    let registry = ContributionRegistry::load([PluginRoot::bundled(fixtures().join("malformed"))]);
    let mut seen = BTreeMap::new();
    for p in registry.plugins() {
        let folder = p.dir().file_name().unwrap().to_string_lossy().into_owned();
        let errors: Vec<_> = p.diagnostics().filter(|d| d.is_error()).cloned().collect();
        assert!(!errors.is_empty(), "{folder}: no error");
        seen.insert(folder, errors);
    }
    // (folder, code, file under the folder, line, a word the message must have)
    let expected: &[(&str, DiagnosticCode, &str, u32, &str)] = &[
        (
            "bad-file",
            DiagnosticCode::Schema,
            "spin/clip-anim.toml",
            2,
            "sideways",
        ),
        (
            "bad-id",
            DiagnosticCode::Schema,
            "cutweave-plugin.toml",
            2,
            "plugin id",
        ),
        (
            "bad-version",
            DiagnosticCode::Schema,
            "cutweave-plugin.toml",
            4,
            "semantic version",
        ),
        (
            "duplicate-id",
            DiagnosticCode::DuplicateContribution,
            "cutweave-plugin.toml",
            13,
            "already",
        ),
        (
            "escaping-path",
            DiagnosticCode::Schema,
            "cutweave-plugin.toml",
            10,
            "inside the plugin folder",
        ),
        (
            "host-api",
            DiagnosticCode::HostApi,
            "cutweave-plugin.toml",
            6,
            "0.1.0",
        ),
        (
            "missing-file",
            DiagnosticCode::MissingFile,
            "cutweave-plugin.toml",
            10,
            "does not exist",
        ),
        (
            "syntax",
            DiagnosticCode::Syntax,
            "cutweave-plugin.toml",
            3,
            "TOML",
        ),
        (
            "unknown-key",
            DiagnosticCode::Schema,
            "cutweave-plugin.toml",
            5,
            "licence",
        ),
        (
            "wrong-extension",
            DiagnosticCode::Path,
            "cutweave-plugin.toml",
            10,
            ".json",
        ),
    ];
    assert_eq!(
        seen.keys().map(String::as_str).collect::<Vec<_>>(),
        expected.iter().map(|e| e.0).collect::<Vec<_>>()
    );
    for &(folder, code, file, line, word) in expected {
        let d = &seen[folder][0];
        let want_file = file
            .split('/')
            .fold(fixtures().join("malformed").join(folder), |p, part| {
                p.join(part)
            });
        assert_eq!(Path::new(&d.file), want_file.as_path(), "{folder}: {d}");
        assert_eq!((d.code, d.line), (code, Some(line)), "{folder}: {d}");
        assert!(d.column.is_some(), "{folder}: {d}");
        assert!(d.message.contains(word), "{folder}: `{word}` not in {d}");
        assert!(
            d.to_string()
                .starts_with(&format!("{}:{line}:", want_file.display())),
            "{d}"
        );
    }
    // A manifest error keeps the plugin out; a contribution file error only the contribution.
    let status = |folder: &str| {
        registry
            .plugins()
            .find(|p| p.dir().ends_with(folder))
            .unwrap()
            .status()
    };
    assert_eq!(status("syntax"), PluginStatus::Failed);
    assert_eq!(status("bad-file"), PluginStatus::Loaded);
    assert_eq!(registry.contributions(None).count(), 0);
}

#[test]
fn a_contribution_error_keeps_only_that_contribution_out() {
    let registry = ContributionRegistry::load(fixture_roots());
    let partial = registry.plugin("cutweave.partial").unwrap();
    assert_eq!(partial.status(), PluginStatus::Loaded);
    let ok: Vec<_> = partial.contributions().map(|c| c.id.to_string()).collect();
    assert_eq!(ok, ["cutweave.partial.ok"]);
    let found: Vec<_> = partial
        .diagnostics()
        .map(|d| (d.code, d.line, d.file.ends_with("effect.toml")))
        .collect();
    assert_eq!(
        found,
        [
            (DiagnosticCode::MissingFile, Some(14), false),
            (DiagnosticCode::IdMismatch, Some(2), true),
        ]
    );
    let broken = registry
        .plugins()
        .find(|p| p.label() == "cutweave.broken")
        .unwrap();
    assert_eq!(broken.status(), PluginStatus::Failed);
    assert!(broken.manifest().is_none());
    assert_eq!(broken.contributions().count(), 0);
}

#[test]
fn a_plugin_installed_twice_uses_the_newer_copy_and_ids_stay_unique() {
    let registry = ContributionRegistry::load(fixture_roots());
    let fx = registry.plugin("cutweave.fx-core").unwrap();
    assert_eq!(fx.version().unwrap().as_str(), "1.0.0");
    assert_eq!(fx.source(), PluginSource::Bundled);
    let old = registry
        .plugins()
        .find(|p| p.status() == PluginStatus::Shadowed)
        .unwrap();
    let warning = old.diagnostics().next().unwrap();
    assert_eq!(
        (warning.severity, warning.code),
        (Severity::Warning, DiagnosticCode::Shadowed)
    );
    assert_eq!(old.contributions().count(), 0);

    // The glitch plugin also contributes `cutweave.fx.gaussian-blur`: fx-core keeps it.
    let glitch = registry.plugin("com.example.glitch").unwrap();
    let ids: Vec<_> = glitch.contributions().map(|c| c.id.to_string()).collect();
    assert_eq!(ids, ["com.example.glitch.rgb-split"]);
    let dup = glitch.diagnostics().next().unwrap();
    assert_eq!(
        (dup.code, dup.line, dup.column),
        (DiagnosticCode::DuplicateContribution, Some(14), Some(6))
    );
    assert!(dup.message.contains("cutweave.fx-core"), "{dup}");
    assert_eq!(
        registry
            .contribution("cutweave.fx.gaussian-blur")
            .unwrap()
            .plugin
            .as_str(),
        "cutweave.fx-core"
    );
}

#[test]
fn references_resolve_or_give_a_placeholder() {
    let registry = ContributionRegistry::load(fixture_roots());
    let r = |s: &str| PluginRef::parse(s).unwrap();
    let found = registry.resolve(&r("cutweave.fx.gaussian-blur@1"));
    assert_eq!(
        found.found().unwrap().id.as_str(),
        "cutweave.fx.gaussian-blur"
    );
    assert!(
        registry
            .resolve(&r("cutweave.fx.gaussian-blur"))
            .found()
            .is_some()
    );
    assert!(
        registry
            .resolve_kind(
                ContributionKind::ClipAnimation,
                &r("cutweave.anim.in.fade@2")
            )
            .found()
            .is_some()
    );
    let placeholder = |res: Resolution<'_>| match res {
        Resolution::Placeholder(p) => p,
        Resolution::Found(c) => panic!("found {}", c.id),
    };
    let p = placeholder(registry.resolve(&r("cutweave.fx.gaussian-blur@2")));
    assert_eq!(
        p.reason,
        PlaceholderReason::VersionMismatch { installed: 1 }
    );
    assert_eq!(p.reference.to_string(), "cutweave.fx.gaussian-blur@2");
    let p = placeholder(registry.resolve(&r("cutweave.fx.not-there@1")));
    assert_eq!(p.reason, PlaceholderReason::NotInstalled);
    let p = placeholder(
        registry.resolve_kind(ContributionKind::Filter, &r("cutweave.fx.gaussian-blur@1")),
    );
    assert_eq!(
        p.reason,
        PlaceholderReason::WrongKind {
            found: ContributionKind::Effect
        }
    );
    assert_eq!(p.kind, Some(ContributionKind::Filter));
    // A contribution of a failed or shadowed plugin is not installed.
    let p = placeholder(registry.resolve(&r("cutweave.partial.gone@1")));
    assert_eq!(p.reason, PlaceholderReason::NotInstalled);
    // The placeholder's wire form, which the UI and agents see.
    let json = serde_json::to_value(placeholder(
        registry.resolve(&r("cutweave.fx.gaussian-blur@3")),
    ))
    .unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "ref": "cutweave.fx.gaussian-blur@3",
            "kind": null,
            "reason": { "code": "version_mismatch", "installed": 1 }
        })
    );
}

#[test]
fn project_pins_name_the_missing_plugins() {
    let registry = ContributionRegistry::load(fixture_roots());
    let pins: BTreeMap<String, PluginPin> = [
        ("cutweave.fx-core", "1.0.0"),
        ("cutweave.looks-core", "0.1.0"),
        ("com.example.glitch", "2.0.0"),
        ("com.example.absent", "1.0.0"),
        ("cutweave.broken", "1.0.0"),
        ("Not An Id", "1.0.0"),
        ("cutweave.partial", "one"),
    ]
    .into_iter()
    .map(|(id, v)| (id.to_owned(), PluginPin::new(v, Some(format!("{id} name")))))
    .collect();
    let missing: Vec<_> = registry
        .check_pins(&pins)
        .into_iter()
        .map(|m| (m.plugin, m.reason, m.installed))
        .collect();
    assert_eq!(
        missing,
        [
            ("Not An Id".into(), MissingReason::InvalidPin, None),
            (
                "com.example.absent".into(),
                MissingReason::NotInstalled,
                None
            ),
            (
                "com.example.glitch".into(),
                MissingReason::IncompatibleVersion,
                Some("1.2.0".into())
            ),
            ("cutweave.broken".into(), MissingReason::FailedToLoad, None),
            (
                "cutweave.looks-core".into(),
                MissingReason::IncompatibleVersion,
                Some("0.2.0".into())
            ),
            ("cutweave.partial".into(), MissingReason::InvalidPin, None),
        ],
        "fx-core 1.0.0 satisfies its pin; looks-core 0.2.0 does not satisfy ^0.1.0"
    );
    let blur = registry.contribution("cutweave.fx.gaussian-blur").unwrap();
    let (id, pin) = registry.pin_for(blur);
    assert_eq!(id, "cutweave.fx-core");
    assert_eq!(pin, PluginPin::new("1.0.0", Some("Core effects".into())));
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// Acceptance: the hot-reload hook `Registry::reload(path)` picks up an edited contribution
/// file, a new plugin folder, a broken manifest and a removed folder, and says what changed.
#[test]
fn reload_picks_up_edits_new_broken_and_removed_plugins() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("plugins");
    copy_dir(
        &fixtures().join("bundled").join("fx-core"),
        &root.join("fx-core"),
    );
    let mut registry = ContributionRegistry::load([PluginRoot::user(&root)]);
    assert_eq!(ids(&registry, None).len(), 2);

    // An edited contribution file: reload that file.
    let blur = root.join("fx-core/effects/gaussian-blur/effect.toml");
    fs::write(&blur, "name = \"Softer blur\"\n").unwrap();
    let change = registry.reload(&blur);
    assert_eq!(change.updated, ["cutweave.fx-core"]);
    assert!(change.added.is_empty() && change.removed.is_empty());
    assert_eq!(
        registry
            .contribution("cutweave.fx.gaussian-blur")
            .unwrap()
            .name
            .as_deref(),
        Some("Softer blur")
    );
    assert!(registry.reload(&blur).is_empty(), "nothing changed since");

    // A new plugin folder: reload the root.
    copy_dir(
        &fixtures().join("user").join("glitch"),
        &root.join("glitch"),
    );
    let change = registry.reload(&root);
    assert_eq!(change.added, ["com.example.glitch"]);
    assert!(
        registry
            .contribution("com.example.glitch.rgb-split")
            .is_some()
    );

    // A broken manifest: the plugin drops out and says why.
    let manifest = root.join("glitch").join("cutweave-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, text.replace("license =", "licence =")).unwrap();
    let change = registry.reload(&manifest);
    assert_eq!(change.removed, ["com.example.glitch"]);
    let failed = registry
        .plugins()
        .find(|p| p.status() == PluginStatus::Failed)
        .unwrap();
    assert_eq!(
        failed.label(),
        "com.example.glitch",
        "named by its manifest's id"
    );
    assert_eq!(failed.diagnostics().next().unwrap().line, Some(5));
    fs::write(&manifest, text).unwrap();
    assert_eq!(registry.reload(&manifest).added, ["com.example.glitch"]);

    // A removed folder: reload the folder's old path.
    let dir = root.join("fx-core");
    fs::remove_dir_all(&dir).unwrap();
    let change = registry.reload(&dir);
    assert_eq!(change.removed, ["cutweave.fx-core"]);
    assert!(
        registry
            .contribution("cutweave.fx.cross-dissolve")
            .is_none()
    );
    // The glitch plugin's `cutweave.fx.gaussian-blur` was a duplicate; now it is the one.
    assert_eq!(change.updated, ["com.example.glitch"]);
    assert_eq!(
        registry
            .contribution("cutweave.fx.gaussian-blur")
            .unwrap()
            .plugin
            .as_str(),
        "com.example.glitch"
    );
    assert_eq!(
        statuses(&registry),
        [(
            "com.example.glitch".into(),
            PluginSource::User,
            PluginStatus::Loaded
        )]
    );

    // Outside every root: nothing.
    assert!(registry.reload(tmp.path()).is_empty());
    // Every root at once.
    copy_dir(&fixtures().join("bundled").join("fx-core"), &dir);
    assert_eq!(registry.reload_all().added, ["cutweave.fx-core"]);
}

#[test]
fn shared_snapshots_stay_as_they_were_across_a_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let shared = SharedRegistry::new(ContributionRegistry::load([PluginRoot::user(&root)]));
    let before = shared.snapshot();
    assert_eq!(before.plugins().count(), 0);
    copy_dir(
        &fixtures().join("bundled").join("fx-core"),
        &root.join("fx-core"),
    );
    let change = shared.reload(&root.join("fx-core"));
    assert_eq!(change.added, ["cutweave.fx-core"]);
    assert_eq!(
        before.plugins().count(),
        0,
        "an old snapshot does not change"
    );
    assert_eq!(shared.snapshot().plugins().count(), 1);
}

#[test]
fn a_missing_root_is_empty_and_an_unreadable_one_is_a_problem() {
    let tmp = tempfile::tempdir().unwrap();
    let registry = ContributionRegistry::load([PluginRoot::user(tmp.path().join("nothing-yet"))]);
    assert_eq!(registry.plugins().count(), 0);
    assert_eq!(registry.diagnostics().count(), 0);
    let file = tmp.path().join("a-file");
    fs::write(&file, "x").unwrap();
    let registry = ContributionRegistry::load([PluginRoot::user(&file)]);
    let d = registry.diagnostics().next().unwrap();
    assert_eq!(d.code, DiagnosticCode::Io);
}

#[cfg(unix)]
#[test]
fn a_contribution_file_may_not_leave_the_plugin_folder_through_a_link() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("plugins");
    copy_dir(
        &fixtures().join("bundled").join("fx-core"),
        &root.join("fx-core"),
    );
    let outside = tmp.path().join("outside.toml");
    fs::write(&outside, "name = \"Outside\"\n").unwrap();
    let blur = root.join("fx-core/effects/gaussian-blur/effect.toml");
    fs::remove_file(&blur).unwrap();
    std::os::unix::fs::symlink(&outside, &blur).unwrap();
    let registry = ContributionRegistry::load([PluginRoot::user(&root)]);
    let d = registry.diagnostics().next().unwrap();
    assert_eq!((d.code, d.line), (DiagnosticCode::Path, Some(13)));
    assert!(registry.contribution("cutweave.fx.gaussian-blur").is_none());
}

/// The contract snapshots: the manifest's JSON Schema and each contribution kind's
/// (`schema/plugin-manifest.json` and `schema/plugin-contributions.json` are generated from
/// the same functions by `cargo xtask gen`).
#[test]
fn schema_snapshots() {
    insta::assert_json_snapshot!("plugin_manifest_schema", manifest_schema());
    insta::assert_json_snapshot!("plugin_contribution_schemas", kind_schemas());
}
