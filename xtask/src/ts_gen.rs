// SPDX-License-Identifier: GPL-3.0-or-later
//! TypeScript output of `cargo xtask gen` (arch §5.3, WP-1N.02): `packages/protocol/src/generated/`.
//!
//! | File | Content |
//! |---|---|
//! | `types.ts` | every wire type (model, command inputs/outputs, bus types), exported by specta |
//! | `commands.ts` | `CommandMap`, `QueryMap`, `RpcMap` and `CmdErrorCode` |
//! | `events.ts` | `EventMap` (event name to payload type) |
//! | `schema-hash.ts` | the `SCHEMA_HASH` the engine reports in `rpc.hello` |
//!
//! Flicks are `number` (ADR-0015); IDs are branded strings (`type ItemId = string & { ... }`),
//! applied here to every `export type XxxId = string` because specta has no brand notion for
//! `#[specta(type = String)]` newtypes. Output is deterministic: specta sorts types by name and
//! the maps follow registry (name) order.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use cutweave_commands::{
    CmdError, CommandMeta, CommandPanicked, DocPatched, DocReset, EntryKind, GestureCancelled,
    HistoryChanged, Patch, Registry, Rev, TxActivity, TxEnded,
};
use cutweave_model::{
    Duration, EntityKind, FrameRate, GroupId, Invariant, ItemId, MediaId, Project, Rounding,
    SampleRate, SequenceId, Time, TimeInput, TrackId,
};
use serde_json::Value;
use specta::{Format as _, Type, Types, datatype::DataType};
use specta_typescript::{Typescript, primitives};

use crate::schema_gen::Files;

const DIR: &str = "packages/protocol/src/generated";
const MENU_DIR: &str = "apps/desktop/src/shared/generated";
/// The static layout of the application menus, shared with the editor's menu bar.
const MENU_LAYOUT: &str = include_str!("../../packages/editor/src/shell/menuLayout.json");
/// The editor's string catalog: the menu items' labels live there and nowhere else.
const EN_STRINGS: &str = include_str!("../../packages/editor/src/i18n/locales/en.json");
const HEADER: &str = "// @generated — do not edit; run cargo xtask gen\n";

/// Everything the TS side needs to name, beyond what the registry entries pull in.
fn register_support_types(types: &mut Types) {
    Time::definition(types);
    Duration::definition(types);
    TimeInput::definition(types);
    FrameRate::definition(types);
    SampleRate::definition(types);
    Rounding::definition(types);
    EntityKind::definition(types);
    MediaId::definition(types);
    SequenceId::definition(types);
    TrackId::definition(types);
    ItemId::definition(types);
    GroupId::definition(types);
    Project::definition(types);
    Invariant::definition(types);
    CmdError::definition(types);
    Patch::definition(types);
    Rev::definition(types);
}

/// The payload type of an event, by the type name in `schema/events.json`. Every catalogued
/// event must be a specta type: a new event whose payload is missing here fails `gen` (add the
/// type to this table) instead of silently becoming `unknown`.
fn event_payload(name: &str, types: &mut Types) -> Option<DataType> {
    Some(match name {
        "ProjectDirty" => cutweave_engine::autosave::ProjectDirty::definition(types),
        "ProjectSaved" => cutweave_engine::autosave::ProjectSaved::definition(types),
        "RecoveryPayload" => cutweave_engine::autosave::RecoveryPayload::definition(types),
        "AutosaveFailed" => cutweave_engine::autosave::AutosaveFailed::definition(types),
        "ProjectStatus" => cutweave_engine::ProjectStatus::definition(types),
        "ProjectClosed" => cutweave_engine::events::ProjectClosed::definition(types),
        "ProjectOpening" => cutweave_engine::events::ProjectOpening::definition(types),
        "ProjectOpenFailed" => cutweave_engine::events::ProjectOpenFailed::definition(types),
        "AgentConnection" => cutweave_engine::AgentConnection::definition(types),
        "JobInfo" => cutweave_jobs::JobInfo::definition(types),
        "MediaIndexed" => cutweave_ops::media::MediaIndexed::definition(types),
        "MediaAnalysisFailed" => cutweave_ops::media::MediaAnalysisFailed::definition(types),
        "MediaImportProgress" => cutweave_ops::media::MediaImportProgress::definition(types),
        "AudioRecording" => cutweave_ops::audio::AudioRecording::definition(types),
        "AudioOutputMoved" => cutweave_ops::audio::AudioOutputMoved::definition(types),
        "PlaybackMeters" => cutweave_engine::full::audio::PlaybackMeters::definition(types),
        "PluginChange" => cutweave_plugins::PluginChange::definition(types),
        "MissingPlugin" => cutweave_plugins::MissingPlugin::definition(types),
        "DocPatched" => DocPatched::definition(types),
        "DocReset" => DocReset::definition(types),
        "CommandPanicked" => CommandPanicked::definition(types),
        "HistoryChanged" => HistoryChanged::definition(types),
        "TxActivity" => TxActivity::definition(types),
        "TxEnded" => TxEnded::definition(types),
        "GestureCancelled" => GestureCancelled::definition(types),
        _ => return None,
    })
}

/// Rewrites `export type FooId = string;` to a branded string.
fn brand_ids(ts: &str) -> String {
    let mut out = String::with_capacity(ts.len() + 512);
    for line in ts.lines() {
        let branded = line
            .strip_prefix("export type ")
            .and_then(|rest| rest.strip_suffix(" = string;"))
            .filter(|name| name.ends_with("Id") && name.chars().all(|c| c.is_ascii_alphanumeric()));
        if let Some(name) = branded {
            let _ = writeln!(
                out,
                "export type {name} = string & {{ readonly __brand: \"{name}\" }};"
            );
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Names of every `export type` in `ts`.
fn exported_names(ts: &str) -> BTreeSet<String> {
    ts.lines()
        .filter_map(|l| l.strip_prefix("export type "))
        .filter_map(|rest| rest.split([' ', '<', '=']).next())
        .map(str::to_owned)
        .collect()
}

/// `import type { ... } from "./types.ts";` for the exported names that `body` mentions.
fn imports(body: &str, exported: &BTreeSet<String>) -> String {
    let code: Vec<&str> = body
        .lines()
        .filter(|l| !l.trim_start().starts_with("/**") && !l.trim_start().starts_with("//"))
        .collect();
    let code = code.join(
        "
",
    );
    let used: BTreeSet<&str> = code
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| exported.contains(*w))
        .collect();
    if used.is_empty() {
        return String::new();
    }
    let list: Vec<_> = used.into_iter().collect();
    format!(
        "import type {{ {} }} from \"./types.ts\";\n\n",
        list.join(", ")
    )
}

/// A JSON/TS string literal (command names contain dots, so keys are always quoted).
fn quote(name: &str) -> String {
    format!("{name:?}")
}

/// The menus the macOS menu mirrors, in the order the menu bar draws them (the layout's keys).
const NATIVE_MENUS: &[&str] = &["file", "edit", "timeline", "clip", "view", "help"];

/// The label of a menu item or menu: `menu.<key>` in the editor's string catalog.
fn menu_string(strings: &Value, key: &str) -> Result<String, String> {
    strings["menu"][key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            format!("menu item `{key}` has no `menu.{key}` text in packages/editor/src/i18n/locales/en.json")
        })
}

/// `menu = "Clip/Split"` as (`clip`, `split`): the menu id and the string-catalog key.
fn menu_slot(menu: &str) -> (String, String) {
    let (top, item) = menu.split_once('/').unwrap_or((menu, ""));
    let mut chars = item.chars();
    let key = chars
        .next()
        .map_or_default(|c| c.to_ascii_lowercase().to_string() + chars.as_str());
    (top.to_ascii_lowercase(), key)
}

/// The fixed head of `menu.ts`: its line type and the doc comment of the command allowlist.
const NATIVE_MENU_HEADER: &str = r"/**
 * A line of a native menu: a separator, a registry command with its text, or one of the editor's
 * own commands (by keymap id) that main gives a native role.
 */
export type NativeMenuLine =
  | { readonly separator: string; readonly dev?: true }
  | { readonly command: string; readonly label: string; readonly dev?: true }
  | { readonly app: string; readonly dev?: true };

export interface NativeMenu {
  readonly id: string;
  readonly label: string;
  readonly lines: readonly NativeMenuLine[];
}

/** Every registry command a menu lists: main's allowlist of what the native menu may send. */
";

/// The text of one layout line of the native menu `menu`, and the registry command it lists (if
/// any); `None` for a line the native bar has no use for. A line naming a command that the menu
/// does not declare is left out; a missing label in `en.json` is an error.
fn native_line(
    line: &Value,
    menu: &str,
    declared: &[(&'static str, (String, String))],
    registry_names: &BTreeSet<&str>,
    strings: &Value,
) -> Result<Option<(String, Option<&'static str>)>, String> {
    if let Some(sep) = line["separator"].as_str() {
        return Ok(Some((format!("separator: {}", quote(sep)), None)));
    }
    // The one workspace command the native bar lists (WP-2H.01b): a Mac user looks for
    // Save layout as... in View. Main gives it its text and sends the id.
    if line["workspace"].as_str() == Some("workspace.save_layout_as") {
        return Ok(Some((
            format!("app: {}", quote("workspace.save_layout_as")),
            None,
        )));
    }
    let Some(cmd) = line["command"].as_str() else {
        return Ok(None);
    };
    if let Some((name, (declared_menu, key))) = declared.iter().find(|(n, _)| *n == cmd) {
        if declared_menu != menu {
            return Ok(None);
        }
        let label = menu_string(strings, key)?;
        let text = format!("command: {}, label: {}", quote(name), quote(&label));
        return Ok(Some((text, Some(name))));
    }
    if registry_names.contains(cmd) {
        return Ok(None);
    }
    Ok(Some((format!("app: {}", quote(cmd)), None)))
}

/// `apps/desktop/src/shared/generated/menu.ts`: the structure of the application menus for the
/// macOS menu bar (WP-2H.04b). Main cannot read the editor's command catalog, so it gets the same
/// facts as TypeScript: for each menu, its lines in the layout's order, a command line for each
/// registry command that declares `menu`, and the editor's own commands by id (Quit, Select all)
/// for main to give a role to. Lines the native bar has no use for (Open recent, Panels, the
/// other workspace commands) are left out. A menu item whose text is missing from `en.json` fails the
/// run rather than shipping blank.
fn native_menus(registry: &Registry) -> Result<String, String> {
    let layout: Value =
        serde_json::from_str(MENU_LAYOUT).map_err(|e| format!("menuLayout.json: {e}"))?;
    let strings: Value = serde_json::from_str(EN_STRINGS).map_err(|e| format!("en.json: {e}"))?;
    // Registry command id -> (menu id, label key).
    let declared: Vec<(&'static str, (String, String))> = registry
        .list()
        .filter_map(|e| e.meta.menu.map(|m| (e.meta.name, menu_slot(m))))
        .collect();
    let registry_names: BTreeSet<&str> = registry.list().map(|e| e.meta.name).collect();

    let mut out = String::from(NATIVE_MENU_HEADER);
    let mut menus = String::new();
    let mut commands: BTreeSet<&str> = BTreeSet::new();
    for id in NATIVE_MENUS {
        let _ = writeln!(
            menus,
            "  {{
    id: {},
    label: {},
    lines: [",
            quote(id),
            quote(&menu_string(&strings, id)?)
        );
        let lines = layout["menus"][*id].as_array().cloned().unwrap_or_default();
        let mut listed: BTreeSet<&str> = BTreeSet::new();
        // Each line as text, with whether it is a separator, so none leads, trails or doubles.
        let mut rows: Vec<(String, bool)> = Vec::new();
        let push = |rows: &mut Vec<(String, bool)>, text: String, dev: bool| {
            let separator = text.starts_with("separator");
            if separator && rows.last().is_none_or(|(_, sep)| *sep) {
                return;
            }
            let dev = if dev { ", dev: true" } else { "" };
            rows.push((
                format!(
                    "      {{ {text}{dev} }},
"
                ),
                separator,
            ));
        };
        for line in &lines {
            let dev = line["dev"].as_bool() == Some(true);
            if let Some((text, used)) = native_line(line, id, &declared, &registry_names, &strings)?
            {
                if let Some(name) = used {
                    commands.insert(name);
                    listed.insert(name);
                }
                push(&mut rows, text, dev);
            }
        }
        // A command that declares this menu and has no layout line goes last, as in the editor.
        for (name, (menu, key)) in &declared {
            if menu == id && !listed.contains(name) {
                commands.insert(name);
                let label = menu_string(&strings, key)?;
                push(
                    &mut rows,
                    format!("command: {}, label: {}", quote(name), quote(&label)),
                    false,
                );
            }
        }
        if rows.last().is_some_and(|(_, sep)| *sep) {
            rows.pop();
        }
        for (row, _) in &rows {
            menus.push_str(row);
        }
        menus.push_str(
            "    ],
  },
",
        );
    }
    out.push_str(
        "export const NATIVE_MENU_COMMANDS = [
",
    );
    for name in &commands {
        let _ = writeln!(out, "  {},", quote(name));
    }
    out.push_str(
        "] as const;

/** The menus the macOS menu bar mirrors, File to Help. */
export const NATIVE_MENUS: readonly NativeMenu[] = [
",
    );
    out.push_str(&menus);
    out.push_str(
        "];
",
    );
    Ok(out)
}

/// Builds `packages/protocol/src/generated/*` in memory.
///
/// # Errors
/// A type specta cannot export.
pub fn generate(
    registry: &Registry,
    events: &Value,
    error_codes: &[String],
    schema_hash: &str,
) -> Result<Files, String> {
    let ts = Typescript::default();
    let mut types = Types::default();
    register_support_types(&mut types);

    // Commands, queries and engine commands in registry (name) order.
    let mut entries: Vec<(&CommandMeta, DataType, DataType)> = Vec::new();
    for entry in registry.list() {
        let (input, output) = entry.ts_types(&mut types);
        entries.push((&entry.meta, input, output));
    }
    let mut payloads: Vec<(String, DataType)> = Vec::new();
    for event in events["events"]
        .as_array()
        .ok_or("events.json has no events")?
    {
        let name = event["name"]
            .as_str()
            .ok_or("event without name")?
            .to_owned();
        let payload = event["payload"]
            .as_str()
            .ok_or("event without payload")?
            .to_owned();
        let dt = event_payload(&payload, &mut types).ok_or_else(|| {
            format!("event `{name}`: payload `{payload}` has no TS type; add it to `event_payload`")
        })?;
        payloads.push((name, dt));
    }

    // Types file (serde mapping applied to the graph, as the high-level exporter does).
    let types_ts = ts
        .clone()
        .header(HEADER)
        .export(&types, specta_serde::Format)
        .map_err(|e| format!("specta export: {e}"))?;
    let types_ts = brand_ids(&types_ts);
    let exported = exported_names(&types_ts);

    // Top-level datatypes get the same serde mapping, then render as references.
    let mapped = specta_serde::Format
        .map_types(&types)
        .map_err(|e| format!("specta format: {e}"))?;
    let render = |dt: &DataType| -> Result<String, String> {
        let dt = specta_serde::Format
            .map_type(&types, dt)
            .map_err(|e| format!("specta format: {e}"))?;
        primitives::reference(&ts, mapped.as_ref(), dt.as_ref())
            .map_err(|e| format!("specta reference: {e}"))
    };

    let mut commands = String::new();
    let mut queries = String::new();
    for (meta, input, output) in &entries {
        let target = if meta.kind == EntryKind::Query {
            &mut queries
        } else {
            &mut commands
        };
        let _ = writeln!(
            target,
            "  {}: {{ input: {}; output: {} }};",
            quote(meta.name),
            render(input)?,
            render(output)?
        );
    }
    let mut body = String::new();
    body.push_str("/** Commands and engine commands: name to input and output. */\n");
    let _ = writeln!(body, "export type CommandMap = {{\n{commands}}};\n");
    body.push_str("/** Read-only queries: name to input and output. */\n");
    let _ = writeln!(body, "export type QueryMap = {{\n{queries}}};\n");
    body.push_str(
        "/** Everything callable over RPC. */\nexport type RpcMap = CommandMap & QueryMap;\n\n",
    );
    body.push_str(
        "/** Machine-readable error codes (`CmdError.code`). */\nexport type CmdErrorCode =\n",
    );
    for code in error_codes {
        let _ = writeln!(body, "  | {}", quote(code));
    }
    body.push_str("  ;\n");
    let commands_ts = format!("{HEADER}{}{body}", imports(&body, &exported));

    let mut events_body = String::new();
    events_body.push_str(
        "/** Event name to payload (document events and engine events). */\nexport type EventMap = {\n",
    );
    for (name, dt) in &payloads {
        let _ = writeln!(events_body, "  {}: {};", quote(name), render(dt)?);
    }
    events_body.push_str("};\n");
    let events_ts = format!("{HEADER}{}{events_body}", imports(&events_body, &exported));

    let hash_ts = format!(
        "{HEADER}/** sha256 of `schema/commands.json`; compare with the engine's `rpc.hello`. */\nexport const SCHEMA_HASH = \"{schema_hash}\";\n"
    );

    let mut files = Files::new();
    files.insert(format!("{DIR}/types.ts"), types_ts.into_bytes());
    files.insert(format!("{DIR}/commands.ts"), commands_ts.into_bytes());
    files.insert(format!("{DIR}/events.ts"), events_ts.into_bytes());
    files.insert(format!("{DIR}/schema-hash.ts"), hash_ts.into_bytes());
    files.insert(
        format!("{MENU_DIR}/menu.ts"),
        format!("{HEADER}{}", native_menus(registry)?).into_bytes(),
    );
    Ok(files)
}
