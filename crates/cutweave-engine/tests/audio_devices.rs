// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2E.08: Settings > Audio's engine side, on a full engine playing on the null output.
//!
//! - `audio.list_devices` lists the outputs as well as the inputs (the one virtual output on the
//!   null host), and an agent may call it; `audio.set_devices` needs the UI credential (an agent
//!   gets `forbidden`) and changes nothing for an agent that tries.
//! - `audio.set_devices` answers what is in force, keeps what it was not told to change, rejects
//!   a buffer or a latency that is not one, and moves nothing for the project: it is not undoable,
//!   not journaled and the document stays clean.
//! - The output switch itself (monotonic clock, A/V offset, the fall-back and its event) is
//!   measured on a mock host in `cutweave-audio`'s `output::tests`, because the null host has one
//!   device to choose.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod engine_support;
mod full_support;

use cutweave_api::{Credential, Token};
use cutweave_engine::{Connection, Engine, EngineMode, FullSubsystems};
use engine_support::TempDir;
use full_support::{call, engine_config, full_config};
use serde_json::{Value, json};

struct Rig {
    _dir: TempDir,
    engine: Engine,
    ui: Connection,
    agent: Connection,
}

fn rig(tag: &str) -> Rig {
    let dir = TempDir::new(tag);
    // The audio mode here is the engine's own: the null output, the wall clock for a clock.
    let config = full_config(dir.path(), cutweave_engine::AudioMode::FromEngine);
    let mut config = engine_config(
        dir.path(),
        EngineMode::Gui,
        Box::new(FullSubsystems::new(config)),
    );
    config.ui_token = Some(Token::parse(&"u".repeat(48)).unwrap());
    let engine = Engine::start(config).unwrap();
    let ui = engine.handle().connect(&Credential::Ui).unwrap();
    let agent = engine
        .handle()
        .connect(&Credential::Agent("cli".into()))
        .unwrap();
    Rig {
        _dir: dir,
        engine,
        ui,
        agent,
    }
}

impl Rig {
    fn shutdown(self) {
        self.engine.shutdown();
    }
}

fn names(list: &Value, key: &str) -> Vec<String> {
    list[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Acceptance 2: an agent token calling `audio.set_devices` gets `forbidden`;
/// `audio.list_devices` answers agents, with the outputs in it.
#[test]
fn an_agent_may_list_the_devices_but_not_choose_them() {
    let r = rig("audio-devices-agent");

    let err = call(
        &r.agent,
        "audio.set_devices",
        json!({ "output": "", "buffer": 512 }),
    )
    .unwrap_err();
    assert_eq!(err.code(), "forbidden", "{err:?}");

    let list = call(&r.agent, "audio.list_devices", json!({})).unwrap();
    assert_eq!(names(&list, "outputs"), ["Null output"], "{list}");
    assert_eq!(list["outputs"][0]["id"], "null");
    assert_eq!(list["outputs"][0]["default"], true);
    assert_eq!(list["output_in_use"], "Null output", "{list}");
    assert!(list["devices"].is_array(), "the inputs are still listed");

    // The refusal changed nothing: what the UI reads back is the engine's own state.
    let now = call(&r.ui, "audio.set_devices", json!({})).unwrap();
    assert_eq!(now["buffer"], 0, "{now}");
    r.shutdown();
}

/// What the UI sends after each handshake is applied, kept between calls, and checked.
#[test]
fn the_ui_chooses_the_devices_and_the_engine_reports_what_is_in_force() {
    let r = rig("audio-devices-ui");

    let first = call(
        &r.ui,
        "audio.set_devices",
        json!({ "output": "", "input": "", "buffer": 512, "latency_ms": 12.5 }),
    )
    .unwrap();
    assert_eq!(first["output"], "Null output", "{first}");
    assert_eq!(first["input"], "");
    assert_eq!(first["buffer"], 512);
    assert_eq!(first["latency_ms"], 12.5);

    // Choosing the one device it lists, by id, leaves the null output where it is; a field left
    // out keeps its value.
    let again = call(&r.ui, "audio.set_devices", json!({ "output": "null" })).unwrap();
    assert_eq!(again["output"], "Null output", "{again}");
    assert_eq!(again["buffer"], 512);
    assert_eq!(again["latency_ms"], 12.5);

    // And back to Auto.
    let auto = call(&r.ui, "audio.set_devices", json!({ "buffer": 0 })).unwrap();
    assert_eq!(auto["buffer"], 0);
    assert_eq!(auto["output"], "Null output");
    r.shutdown();
}

#[test]
fn a_buffer_or_a_latency_that_is_not_one_is_refused() {
    let r = rig("audio-devices-invalid");
    for params in [
        json!({ "buffer": 300 }),
        json!({ "buffer": 2048 }),
        json!({ "latency_ms": -1.0 }),
        json!({ "latency_ms": 1001.0 }),
    ] {
        let err = call(&r.ui, "audio.set_devices", params.clone()).unwrap_err();
        assert_eq!(err.code(), "invalid", "{params}: {err:?}");
    }
    let now = call(&r.ui, "audio.set_devices", json!({})).unwrap();
    assert_eq!(now["buffer"], 0, "a refused call changes nothing: {now}");
    r.shutdown();
}

/// A UI-only device command is not an edit: not undoable, so no step appears in the history.
#[test]
fn choosing_devices_does_not_touch_the_project() {
    let r = rig("audio-devices-clean");
    call(&r.ui, "project.new", json!({ "name": "Clean" })).unwrap();
    let before = call(&r.ui, "edit.history", json!({ "limit": 0 })).unwrap();
    call(&r.ui, "audio.set_devices", json!({ "buffer": 1024 })).unwrap();
    let after = call(&r.ui, "edit.history", json!({ "limit": 0 })).unwrap();
    assert_eq!(before["latest"], after["latest"], "an undo step appeared");
    r.shutdown();
}
