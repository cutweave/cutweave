// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-3B.01 engine wiring: the plugin roots load at start, `plugin.list` and `plugin.describe`
//! answer from the registry (also over MCP, as catalog queries, with no listed tool), a project
//! that pins a missing plugin opens with a placeholder and a `plugin.missing` event, and the
//! hot-reload hook sends `plugin.changed`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::items_after_statements,
    missing_docs
)]

mod engine_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use cutweave_api::Credential;
use cutweave_api::mcp::McpOptions;
use cutweave_api::rpc::RpcConfig;
use cutweave_commands::CmdError;
use cutweave_engine::project_io::ProjectStore;
use cutweave_engine::{Call, Engine, EngineEvent, PluginEvent, api_mounts};
use cutweave_model::{PluginPin, Project};
use cutweave_plugins::{MissingReason, PluginRoot};
use engine_support::{TempDir, headless, must, oneshot, wait_for};
use serde_json::{Value, json};

const SEC: Duration = Duration::from_secs(1);

/// The plugin crate's fixture folders.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../cutweave-plugins/tests/fixtures")
        .canonicalize()
        .unwrap()
}

fn fixture_roots() -> Vec<PluginRoot> {
    vec![
        PluginRoot::bundled(fixtures().join("bundled")),
        PluginRoot::user(fixtures().join("user")),
    ]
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

fn plugin<'a>(list: &'a Value, id: &str) -> &'a Value {
    list["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == id && p["status"] != "shadowed")
        .unwrap_or_else(|| panic!("{id} not in {list}"))
}

#[test]
fn plugin_list_and_describe_answer_from_the_registry() {
    let t = TempDir::new("plugins-list");
    let mut config = oneshot(t.path());
    config.plugin_roots = fixture_roots();
    let engine = Engine::start(config).unwrap();
    let conn = engine
        .handle()
        .connect(&Credential::Agent("t".into()))
        .unwrap();

    let list = must(&conn, "plugin.list", json!({}));
    assert_eq!(list["host_api"], "0.1.0");
    let fx = plugin(&list, "cutweave.fx-core");
    assert_eq!(
        (&fx["status"], &fx["source"], &fx["version"]),
        (&json!("loaded"), &json!("bundled"), &json!("1.0.0"))
    );
    let refs: Vec<&str> = fx["contributions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["ref"].as_str().unwrap())
        .collect();
    assert_eq!(
        refs,
        [
            "cutweave.fx.gaussian-blur@1",
            "cutweave.fx.cross-dissolve@1"
        ]
    );
    assert_eq!(plugin(&list, "cutweave.broken")["status"], "failed");
    assert_eq!(plugin(&list, "cutweave.partial")["problems"], 2);

    // `kind` keeps only that kind; `query` matches ids, names and tags.
    let filters = must(&conn, "plugin.list", json!({ "kind": "filter" }));
    assert_eq!(filters["plugins"].as_array().unwrap().len(), 1);
    assert_eq!(
        filters["plugins"][0]["contributions"][0]["id"],
        "cutweave.flt.warm"
    );
    let dissolve = must(&conn, "plugin.list", json!({ "query": "DISSOLVE" }));
    assert_eq!(dissolve["plugins"].as_array().unwrap().len(), 1);
    let only = &dissolve["plugins"][0]["contributions"];
    assert_eq!(only.as_array().unwrap().len(), 1);
    assert_eq!(only[0]["subkind"], "transition");

    // A contribution, by reference.
    let blur = must(
        &conn,
        "plugin.describe",
        json!({ "id": "cutweave.fx.gaussian-blur@1" }),
    );
    assert_eq!(blur["plugin"]["id"], "cutweave.fx-core");
    assert_eq!(blur["plugin"]["license"], "GPL-3.0-or-later");
    assert_eq!(blur["contribution"]["layer"], "L1");
    assert_eq!(blur["contribution"]["name"], "Gaussian blur");
    // A failed plugin, by the id its manifest gives: its problems with file and line.
    let broken = must(&conn, "plugin.describe", json!({ "id": "cutweave.broken" }));
    assert_eq!(broken["plugin"]["status"], "failed");
    let problem = &broken["plugin"]["diagnostics"][0];
    assert_eq!(
        (&problem["code"], &problem["line"]),
        (&json!("schema"), &json!(5))
    );
    assert!(
        problem["file"]
            .as_str()
            .unwrap()
            .ends_with("cutweave-plugin.toml")
    );
    for unknown in ["com.example.nothing", "cutweave.fx.gaussian-blur@7"] {
        let err = conn
            .call(Call::new("plugin.describe", json!({ "id": unknown })))
            .unwrap_err();
        assert!(matches!(err, CmdError::NotFound { .. }), "{unknown}: {err}");
        assert_eq!(err.code(), "not_found");
    }
}

/// Acceptance: a project that references a missing plugin opens, with a placeholder in
/// `plugin.list` and a `plugin.missing` event; the pins survive a save.
#[test]
fn a_project_pinning_a_missing_plugin_opens_with_a_placeholder_and_plugin_missing() {
    let t = TempDir::new("plugins-missing");
    let folder = t.path().join("Pinned");
    let mut doc = Project::new("Pinned");
    doc.plugins.insert(
        "cutweave.fx-core".into(),
        PluginPin::new("1.0.0", Some("Core effects".into())),
    );
    doc.plugins.insert(
        "com.example.absent".into(),
        PluginPin::new("2.1.0", Some("Absent pack".into())),
    );
    doc.plugins
        .insert("com.example.glitch".into(), PluginPin::new("2.0.0", None));
    let document = {
        let store = ProjectStore::create(&folder, &doc).unwrap();
        let path = store.document_path().to_path_buf();
        store.close().unwrap();
        path
    };

    let mut config = oneshot(t.path());
    config.plugin_roots = fixture_roots();
    let engine = Engine::start(config).unwrap();
    let mut events = engine.handle().subscribe();
    let conn = engine
        .handle()
        .connect(&Credential::Agent("t".into()))
        .unwrap();
    must(
        &conn,
        "project.open",
        json!({ "path": folder.to_string_lossy() }),
    );
    let mut missing = Vec::new();
    for _ in 0..2 {
        let event = wait_for(&mut events, 5 * SEC, |e| e.name() == "plugin.missing");
        let EngineEvent::Plugin(PluginEvent::Missing(m)) = event else {
            panic!("not a plugin event")
        };
        missing.push((m.plugin, m.version, m.reason, m.installed));
    }
    assert_eq!(
        missing,
        [
            (
                "com.example.absent".into(),
                "2.1.0".into(),
                MissingReason::NotInstalled,
                None
            ),
            (
                "com.example.glitch".into(),
                "2.0.0".into(),
                MissingReason::IncompatibleVersion,
                Some("1.2.0".into())
            ),
        ]
    );

    // The project is open and usable; the placeholder is listed and describable.
    let info = must(&conn, "project.info", json!({}));
    assert_eq!(info["name"], "Pinned", "{info}");
    let list = must(&conn, "plugin.list", json!({}));
    let absent = plugin(&list, "com.example.absent");
    assert_eq!(
        (
            &absent["status"],
            &absent["missing"],
            &absent["version"],
            &absent["name"]
        ),
        (
            &json!("missing"),
            &json!("not_installed"),
            &json!("2.1.0"),
            &json!("Absent pack")
        )
    );
    assert_eq!(absent["source"], Value::Null);
    let described = must(
        &conn,
        "plugin.describe",
        json!({ "id": "com.example.absent" }),
    );
    assert_eq!(described["plugin"]["status"], "missing");
    let glitch = must(
        &conn,
        "plugin.describe",
        json!({ "id": "com.example.glitch" }),
    );
    assert_eq!(
        (
            &glitch["plugin"]["status"],
            &glitch["plugin"]["missing"],
            &glitch["plugin"]["pinned"]
        ),
        (
            &json!("loaded"),
            &json!("incompatible_version"),
            &json!("2.0.0")
        )
    );

    // The pins are part of the document and survive a save.
    must(&conn, "project.save", json!({}));
    let saved: Value = serde_json::from_str(&fs::read_to_string(&document).unwrap()).unwrap();
    assert_eq!(saved["plugins"]["com.example.absent"]["version"], "2.1.0");
    assert_eq!(saved["plugins"]["cutweave.fx-core"]["name"], "Core effects");
}

#[test]
fn reload_plugins_sends_plugin_changed_and_queries_see_it() {
    let t = TempDir::new("plugins-reload");
    let root = t.path().join("user-plugins");
    fs::create_dir_all(&root).unwrap();
    let mut config = oneshot(t.path());
    config.plugin_roots = vec![PluginRoot::user(&root)];
    let engine = Engine::start(config).unwrap();
    let mut events = engine.handle().subscribe();
    let conn = engine
        .handle()
        .connect(&Credential::Agent("t".into()))
        .unwrap();
    let list = must(&conn, "plugin.list", json!({}));
    assert_eq!(list["plugins"], json!([]));

    copy_dir(&fixtures().join("bundled/fx-core"), &root.join("fx-core"));
    let change = engine.handle().reload_plugins(&root.join("fx-core"));
    assert_eq!(change.added, ["cutweave.fx-core"]);
    let event = wait_for(&mut events, 5 * SEC, |e| e.name() == "plugin.changed");
    assert_eq!(
        event.payload(),
        json!({ "added": ["cutweave.fx-core"], "updated": [], "removed": [] })
    );
    let list = must(&conn, "plugin.list", json!({}));
    assert_eq!(plugin(&list, "cutweave.fx-core")["status"], "loaded");
    assert_eq!(
        engine
            .handle()
            .plugins()
            .contribution("cutweave.fx.cross-dissolve")
            .unwrap()
            .subkind
            .as_deref(),
        Some("transition")
    );
    // Nothing changed: no event.
    assert!(
        engine
            .handle()
            .reload_plugins(&root.join("fx-core"))
            .is_empty()
    );
}

/// Acceptance: `plugin_list` is reachable over MCP as a catalog query (`cutweave_query`), and
/// no plugin tool is listed (the `tools/list` snapshots stay as they are).
#[test]
fn plugin_list_is_reachable_over_mcp_as_a_catalog_query() {
    use rmcp::ServiceExt as _;
    use rmcp::model::CallToolRequestParams;
    use rmcp::transport::StreamableHttpClientTransport;
    use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;

    let t = TempDir::new("plugins-mcp");
    let mut config = headless(t.path());
    config.plugin_roots = fixture_roots();
    config.api.mounts = Some(api_mounts(RpcConfig::default(), McpOptions::default()));
    let engine = Engine::start(config).unwrap();
    let port = engine.port().unwrap();
    let token = engine
        .credentials()
        .unwrap()
        .agent_tokens()
        .iter()
        .find(|a| a.label == "mcp")
        .unwrap()
        .token
        .expose()
        .to_owned();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(format!("http://127.0.0.1:{port}/mcp"))
                .auth_header(token),
        );
        let client = ().serve(transport).await.expect("initialize");
        let tools = client.list_tools(None).await.unwrap().tools;
        assert!(
            tools.iter().all(|t| !t.name.starts_with("plugin_")),
            "a plugin tool is listed"
        );
        let args = |v: Value| v.as_object().unwrap().clone();
        let call =
            |name: &'static str, a: Value| CallToolRequestParams::new(name).with_arguments(args(a));
        let listed = client
            .call_tool(call(
                "cutweave_query",
                json!({ "name": "plugin.list", "args": { "kind": "effect" } }),
            ))
            .await
            .unwrap();
        assert_ne!(listed.is_error, Some(true), "{listed:?}");
        let out = listed.structured_content.unwrap();
        let ids: Vec<&str> = out["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"]["text"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"cutweave.fx-core"), "{out}");
        let described = client
            .call_tool(call(
                "cutweave_describe_command",
                json!({ "name": "plugin.list" }),
            ))
            .await
            .unwrap();
        assert_ne!(described.is_error, Some(true), "{described:?}");
        let found = client
            .call_tool(call(
                "cutweave_search_commands",
                json!({ "query": "which transitions are installed" }),
            ))
            .await
            .unwrap();
        let text = serde_json::to_string(&found).unwrap();
        assert!(text.contains("plugin.list"), "{text}");
        let _ = client.cancel().await;
    });
}
