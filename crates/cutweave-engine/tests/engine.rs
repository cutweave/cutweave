// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-1I.04 in-process engine tests: lifecycle and clean shutdown (threads, run-file, lock),
//! cold start, the session commands, credential-derived actors, the dispatch routes (`job.*`,
//! `media.import` policy, `view.*`, connections), recovery and autosave through the engine,
//! and deterministic ids.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::too_many_lines,
    clippy::many_single_char_names,
    missing_docs
)]

mod engine_support;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cutweave_api::{Credential, Token};
use cutweave_commands::{CmdError, ConflictReason, DocEvent, Rev, TxKind};
use cutweave_engine::autosave::{AutosaveConfig, ProjectEvent};
use cutweave_engine::project_io::{ProjectIoError, ProjectStore};
use cutweave_engine::{
    Call, Engine, EngineConfig, EngineEvent, EngineMode, SessionState, StartError, Subsystems,
};
use cutweave_jobs::{JobCtx, JobError};
use cutweave_ops::media::{
    AnalysisInput, AnalysisStage, AnalysisStages, FakeProbe, MediaEvent, MediaProbe,
};
use engine_support::{
    TempDir, drain, empty_project, engine_threads, engine_threads_left, headless, must,
    new_document, oneshot, settle_threads, thread_count, wait_for,
};
use serde_json::json;

const SEC: Duration = Duration::from_secs(1);

fn agent(name: &str) -> Credential {
    Credential::Agent(name.into())
}

fn ui_token() -> Token {
    Token::parse(&"u".repeat(64)).unwrap()
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// How long the engine's threads get to end after a shutdown: the OS may list a thread for a
/// moment after it returned. A leaked thread never ends, so this only bounds how
/// long a failure takes to show.
const THREADS_END: Duration = Duration::from_secs(30);

/// The lifecycle test's leak check (#370): every thread the engine names (`cutweave-…`, `cw-…`)
/// has ended within `wait`. Returns whether it could look: thread names cannot be read on
/// macOS (see [`engine_support::engine_threads`]).
fn assert_engine_threads_end(wait: Duration) -> bool {
    let Some(left) = engine_threads_left(wait) else {
        return false;
    };
    assert!(
        left.is_empty(),
        "threads the engine named outlived its shutdown: {left:?}"
    );
    true
}

/// Acceptance 1: a headless core engine opens a fixture project, runs a command and shuts down
/// with the run-file gone, the lock released and its threads gone.
///
/// What "its threads gone" means depends on what the platform can tell (#370):
///
/// - **Windows and Linux** read thread names, so no thread that carries one of the engine's
///   (`cutweave-…`, `cw-…`) may be left. A process-wide count includes threads the engine neither
///   starts nor joins, and a window wide enough to ignore those would hide a leak of one or two.
///   A leaked thread without such a name is not seen (the font scan in `cutweave-text` starts
///   one); [`a_named_thread_left_running_fails_the_leak_check`] shows that a named one is.
/// - **macOS** cannot read names, so it keeps the earlier check: after a warm-up engine, the
///   process's thread count returns to within 2 of its baseline.
///
/// Both look at the whole process, so they rely on nextest running each test in its own.
#[test]
fn headless_engine_opens_a_project_runs_a_command_and_shuts_down_cleanly() {
    let t = TempDir::new("lifecycle");
    let folder = empty_project(t.path(), "Lifecycle");
    assert_eq!(engine_threads().unwrap_or_default(), Vec::<String>::new());
    // Without names: warm up once, so lazily created process resources (OS thread pools, tracing
    // callsites) exist before the baseline is taken.
    let baseline = engine_threads().is_none().then(|| {
        Engine::start(headless(t.path())).unwrap().shutdown();
        thread_count()
    });

    let engine = Engine::start(headless(t.path())).unwrap();
    let run_file = engine.run_file_path().unwrap().to_path_buf();
    assert!(run_file.exists());
    let run_text = std::fs::read_to_string(&run_file).unwrap();
    assert!(run_text.contains("agent_tokens"));
    let handle = engine.handle();
    assert_eq!(handle.state(), SessionState::NoProject);
    let mut events = handle.subscribe();
    let conn = handle.connect(&agent("cli")).unwrap();

    let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
    assert_eq!(opened["project"]["state"], "open");
    assert_eq!(handle.state(), SessionState::Open);
    assert!(matches!(
        ProjectStore::open(&folder),
        Err(ProjectIoError::Locked { .. })
    ));
    // While it runs, the census sees the engine's threads, so an empty one later means they
    // ended rather than that none was ever seen. It is taken before the edits: on Windows it
    // takes seconds under load, longer than autosave's idle wait, which would then save the
    // rename that this test expects to find only in the journal.
    if let Some(running) = engine_threads() {
        assert!(
            running.iter().any(|n| n.starts_with("cutweave-")),
            "{running:?}"
        );
    }
    new_document(&conn, "Lifecycle");
    let reply = conn
        .call(Call::new("project.rename", json!({ "name": "Renamed" })))
        .unwrap();
    assert_eq!(reply.rev, Rev(2));
    // The actor of every change is the one the credential derives (ADR-0016, WP-1I.01).
    let patched = wait_for(
        &mut events,
        5 * SEC,
        |e| matches!(e.as_doc(), Some(DocEvent::Patched(p)) if p.rev == Rev(2)),
    );
    assert_eq!(patched.payload()["actor"], "agent:cli");
    assert_eq!(patched.name(), "doc.patched");

    drop(conn);
    engine.shutdown();
    assert!(!run_file.exists(), "the run-file outlived the engine");
    // The lock is released and nothing was saved implicitly: the edits wait in the journal.
    let reopened = ProjectStore::open(&folder).unwrap();
    assert_eq!(reopened.project.meta.name, "Lifecycle");
    assert_eq!(
        reopened.report.recovery.as_ref().map(|r| r.records),
        Some(2)
    );
    drop(reopened);
    if let Some(baseline) = baseline {
        let after = settle_threads(baseline, 2);
        println!("threads: baseline {baseline}, after shutdown {after}");
        assert!(
            after <= baseline + 2 && after + 2 >= baseline,
            "thread count {after} is not within 2 of the baseline {baseline}"
        );
    } else {
        assert!(assert_engine_threads_end(THREADS_END));
    }
    // The handle outlives the engine but refuses work.
    assert!(handle.connect(&agent("cli")).is_err());
}

/// #370: the leak check is not vacuous. A thread named like the engine's that is still running
/// fails it, and once that thread ends the same check passes.
#[test]
fn a_named_thread_left_running_fails_the_leak_check() {
    let (stop, stopped) = std::sync::mpsc::channel::<()>();
    let leaked = std::thread::Builder::new()
        .name("cw-leak-probe".into())
        .spawn(move || {
            let _ = stopped.recv();
        })
        .unwrap();
    let seen = engine_threads();
    let caught = std::panic::catch_unwind(|| assert_engine_threads_end(Duration::from_secs(1)));
    stop.send(()).unwrap();
    leaked.join().unwrap();
    let Some(seen) = seen else {
        println!("thread names cannot be read on this platform: the leak check does not run");
        return;
    };
    assert_eq!(seen, ["cw-leak-probe"]);
    assert!(
        caught.is_err(),
        "a named thread left running must fail the check"
    );
    assert!(
        assert_engine_threads_end(THREADS_END),
        "and pass once it ended"
    );
}

/// Acceptance 2: cold start to ready (server bound, run-file written) with an empty project.
#[test]
fn cold_start_to_ready_with_an_empty_project_is_under_a_second() {
    let t = TempDir::new("cold");
    // Best of up to four starts (`best_within`): the budget is the engine's, and a loaded
    // machine adds scheduling and antivirus delay that is not the engine's. Every start still
    // checks that the engine is open and bound.
    let mut n = 0;
    let (elapsed, tries) = engine_support::best_within(SEC, 4, || {
        n += 1;
        let folder = empty_project(t.path(), &format!("Cold{n}"));
        let mut config = headless(t.path());
        config.project = Some(folder);
        let started = Instant::now();
        let engine = Engine::start(config).unwrap();
        let elapsed = started.elapsed();
        assert!(engine.port().is_some());
        assert_eq!(engine.handle().state(), SessionState::Open);
        engine.shutdown();
        elapsed
    });
    println!(
        "cold start to ready (headless core, empty project, server bound, run-file written): {:.1} ms (best of {tries})",
        elapsed.as_secs_f64() * 1000.0
    );
    assert!(
        elapsed < SEC,
        "cold start took {elapsed:?} (best of {tries})"
    );
}

#[test]
fn save_as_names_an_untitled_document_after_its_folder() {
    let t = TempDir::new("saveasname");
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let h = engine.handle();
    let conn = h.connect(&agent("cli")).unwrap();
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Untitled");
    let saved = must(
        &conn,
        "project.save_as",
        json!({ "path": path_str(&t.path().join("Holiday")) }),
    );
    assert!(
        saved["path"]
            .as_str()
            .unwrap()
            .ends_with("Holiday.cutweave")
    );
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Holiday");
    assert_eq!(h.status().unwrap().name, "Holiday");
}

#[test]
fn an_untitled_document_is_saved_as_a_project_closed_and_reopened() {
    let t = TempDir::new("saveas");
    let engine = Engine::start(oneshot(t.path())).unwrap();
    assert_eq!(engine.port(), None);
    let h = engine.handle();
    let conn = h.connect(&agent("cli")).unwrap();
    let err = conn.call(Call::new("project.save", json!({}))).unwrap_err();
    assert_eq!(err.code(), "invalid", "{err}");
    new_document(&conn, "Film");
    must(&conn, "project.rename", json!({ "name": "Film draft" }));

    let mut events = h.subscribe();
    let folder = t.path().join("Film");
    let saved = must(
        &conn,
        "project.save_as",
        json!({ "path": path_str(&folder) }),
    );
    assert!(saved["path"].as_str().unwrap().ends_with("Film.cutweave"));
    assert_eq!(h.state(), SessionState::Open);
    let names: Vec<&str> = drain(&mut events).iter().map(EngineEvent::name).collect();
    assert!(names.contains(&"doc.reset"), "{names:?}");
    assert!(names.contains(&"project.opened"), "{names:?}");
    let info = must(&conn, "project.info", json!({}));
    assert_eq!(info["name"], "Film draft");
    assert_eq!(info["sequences"].as_array().unwrap().len(), 1);

    must(&conn, "project.rename", json!({ "name": "Film 2" }));
    assert!(h.status().unwrap().dirty);
    let saved = must(&conn, "project.save", json!({}));
    assert_eq!(saved["saved_rev"], h.status().unwrap().rev.0);
    assert!(!h.status().unwrap().dirty);

    // Save-as of a journaled project moves it (with its history) to the new folder.
    let copy = t.path().join("Film copy");
    must(&conn, "project.save_as", json!({ "path": path_str(&copy) }));
    let status = h.status().unwrap();
    assert!(status.path.unwrap().ends_with("Film copy.cutweave"));
    must(&conn, "edit.undo", json!({}));
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Film draft");
    must(&conn, "edit.redo", json!({}));

    let closed = must(&conn, "project.close", json!({}));
    assert!(
        closed["closed"]
            .as_str()
            .unwrap()
            .ends_with("Film copy.cutweave")
    );
    assert_eq!(closed["project"]["state"], "no_project");
    assert_eq!(h.state(), SessionState::NoProject);
    // Autosave is on by default, so closing saved the copy's last state.
    let opened = must(&conn, "project.open", json!({ "path": path_str(&copy) }));
    assert_eq!(opened["project"]["name"], "Film 2");
    assert_eq!(opened["project"]["dirty"], false);
    assert!(opened["project"]["recovery"].is_null());
    // The original folder kept its own last save.
    let original = ProjectStore::open(&folder).unwrap();
    assert_eq!(original.project.meta.name, "Film 2");
    drop(original);
    engine.shutdown();
}

#[test]
fn opening_a_locked_project_fails_and_keeps_the_current_document() {
    let t = TempDir::new("locked");
    let folder = empty_project(t.path(), "Busy");
    let holder = ProjectStore::open(&folder).unwrap();
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    new_document(&conn, "Mine");
    // Even when told to drop the unsaved document, a project that cannot be opened keeps it.
    let err = conn
        .call(Call::new(
            "project.open",
            json!({ "path": path_str(&folder), "discard_unsaved": true }),
        ))
        .unwrap_err();
    assert_eq!(err.code(), "invalid");
    assert!(err.to_string().contains("already open"), "{err}");
    assert_eq!(engine.handle().state(), SessionState::NoProject);
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Mine");
    // A relative path is refused before touching the disk.
    let err = conn
        .call(Call::new("project.open", json!({ "path": "relative/x" })))
        .unwrap_err();
    assert_eq!(err.code(), "invalid");
    drop(holder);

    // At start, a locked project is exit code 10.
    let holder = ProjectStore::open(&folder).unwrap();
    let mut config = EngineConfig::new(EngineMode::Oneshot);
    config.project = Some(folder.clone());
    let err = Engine::start(config).unwrap_err();
    assert!(matches!(err, StartError::ProjectLocked { .. }), "{err}");
    assert_eq!(err.exit_code(), 10);
    assert_eq!(err.code(), "project_locked");
    drop(holder);
    engine.shutdown();
}

/// #400, #401: a refused open, or a save-as onto a project, carries its `project.*` reason
/// (ADR-0052) for a client to act on; its message names no path, process, computer or time,
/// and the path (or the other computer's name) is in `quoted`.
#[test]
fn a_refused_open_says_why_in_a_reason_code_and_quotes_what_it_is_about() {
    use cutweave_engine::project_io::{LockInfo, host_name};

    let t = TempDir::new("open-reasons");
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    let refusal = |name: &str, path: &Path| {
        let err = conn
            .call(Call::new(name, json!({ "path": path_str(path) })))
            .unwrap_err();
        assert_eq!(err.code(), "invalid", "{err}");
        serde_json::to_value(&err).unwrap()
    };
    let quoted = |wire: &serde_json::Value| -> Vec<(String, String)> {
        wire["quoted"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|q| {
                (
                    q["what"].as_str().unwrap().to_owned(),
                    q["text"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let quotes_path = |wire: &serde_json::Value, p: &Path| {
        let [(what, text)] = quoted(wire).try_into().unwrap();
        assert_eq!(what, "path");
        assert_eq!(Path::new(&text), std::path::absolute(p).unwrap(), "{wire}");
    };

    // Open in another process of this computer.
    let busy = empty_project(t.path(), "Busy");
    let holder = ProjectStore::open(&busy).unwrap();
    let wire = refusal("project.open", &busy);
    assert_eq!(wire["reason"], "project.locked");
    assert_eq!(quoted(&wire), Vec::<(String, String)>::new(), "{wire}");
    let pid = holder.store.lock_info().unwrap().pid.to_string();
    let message = wire["message"].as_str().unwrap();
    assert!(
        !message.contains(&pid) && !message.contains("unix time"),
        "{message}"
    );
    drop(holder);

    // A lock another computer left: its own reason, its computer quoted and not in the text.
    let synced = empty_project(t.path(), "Synced");
    let elsewhere = format!("{}-OFFICE-PC", host_name());
    let record = LockInfo {
        pid: 4182,
        host: elsewhere.clone(),
        started: 1_767_225_600,
    };
    std::fs::write(
        synced.join(".cutweave/lock"),
        serde_json::to_string(&record).unwrap(),
    )
    .unwrap();
    let wire = refusal("project.open", &synced);
    assert_eq!(wire["reason"], "project.locked_elsewhere");
    assert_eq!(quoted(&wire), [("name".to_owned(), elsewhere.clone())]);
    let message = wire["message"].as_str().unwrap();
    for leaked in [elsewhere.as_str(), "4182", "1767225600", "take over"] {
        assert!(!message.contains(leaked), "{leaked} in {message}");
    }

    // Nothing to open, and two documents to choose from.
    let nothing = t.path().join("Nothing");
    std::fs::create_dir_all(&nothing).unwrap();
    let wire = refusal("project.open", &nothing);
    assert_eq!(wire["reason"], "project.not_found");
    quotes_path(&wire, &nothing);
    assert!(
        !wire["message"].as_str().unwrap().contains("Nothing"),
        "{wire}"
    );
    let missing = t.path().join("Gone");
    let wire = refusal("project.open", &missing);
    assert_eq!(wire["reason"], "project.not_found");
    quotes_path(&wire, &missing);
    let two = t.path().join("Two");
    std::fs::create_dir_all(&two).unwrap();
    for name in ["a.cutweave", "b.cutweave"] {
        std::fs::write(two.join(name), "{}").unwrap();
    }
    let wire = refusal("project.open", &two);
    assert_eq!(wire["reason"], "project.ambiguous");
    quotes_path(&wire, &two);

    // Saving as over a project that is already there.
    new_document(&conn, "Mine");
    let taken = empty_project(t.path(), "Taken");
    let wire = refusal("project.save_as", &taken);
    assert_eq!(wire["reason"], "project.exists");
    quotes_path(&wire, &taken.join("Taken.cutweave"));
    assert!(
        !wire["message"].as_str().unwrap().contains("Taken"),
        "{wire}"
    );
    engine.shutdown();
}

/// `<dir>/<name>`: a project whose document breaks an invariant (two top-level folders whose
/// names differ only in case) and one more of each kind in `extra` folders whose parents are
/// gone. Written unchecked, as a hand-made or generated document reaches the disk.
fn broken_project(dir: &Path, name: &str, extra: u128) -> std::path::PathBuf {
    use cutweave_model::{FolderId, MediaFolder, Project};
    let mut doc = Project::new(name);
    let (a, b) = (FolderId::from_u128(1), FolderId::from_u128(2));
    doc.folders
        .insert(a, MediaFolder::new(a, "Private Footage", None));
    doc.folders
        .insert(b, MediaFolder::new(b, "private footage", None));
    for n in 0..extra {
        let (id, gone) = (
            FolderId::from_u128(100 + n),
            FolderId::from_u128(10_000 + n),
        );
        doc.folders
            .insert(id, MediaFolder::new(id, format!("Orphan {n}"), Some(gone)));
    }
    let folder = dir.join(name);
    ProjectStore::create(&folder, &doc)
        .unwrap()
        .close()
        .unwrap();
    folder
}

/// ADR-0058, #391: a project whose document breaks an invariant opens read-only through the
/// engine, the same for every caller: the status names the rules and lists the violations, an
/// edit and a save are refused with that reason, the folder is not locked, and Save as writes a
/// copy that opens the same way.
#[test]
fn a_broken_document_opens_read_only_with_its_violations() {
    let t = TempDir::new("broken");
    let folder = broken_project(t.path(), "Broken", 0);
    let document = folder.join("Broken.cutweave");
    let original = std::fs::read(&document).unwrap();
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let handle = engine.handle();
    let conn = handle.connect(&agent("cli")).unwrap();

    let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
    let status = &opened["project"];
    assert_eq!(status["state"], "open");
    assert_eq!(status["dirty"], false);
    assert_eq!(status["saved_rev"], serde_json::Value::Null);
    let reason = status["read_only"].as_str().unwrap();
    assert!(reason.contains("1 place"), "{reason}");
    assert!(reason.contains("duplicate_folder_name"), "{reason}");
    assert!(!reason.to_lowercase().contains("footage"), "{reason}");
    assert_eq!(
        status["violations"],
        json!([{
            "invariant": "duplicate_folder_name",
            "parent": null,
            "first": folder_id(1),
            "second": folder_id(2),
            "name": "private footage",
        }])
    );
    // The engine's own status says the same, and `project.opened` carried it.
    assert_eq!(
        serde_json::to_value(handle.status().unwrap()).unwrap(),
        *status
    );
    // Not locked: another reader opens it, read-only for the same reason.
    let other = ProjectStore::open(&folder).unwrap();
    assert!(other.report.read_only.is_some());
    drop(other);

    let err = conn
        .call(Call::new("project.rename", json!({ "name": "Renamed" })))
        .unwrap_err();
    assert_eq!(err.code(), "unsupported");
    assert!(err.to_string().contains("read-only"), "{err}");
    assert!(err.to_string().contains("duplicate_folder_name"), "{err}");
    let err = conn.call(Call::new("project.save", json!({}))).unwrap_err();
    assert_eq!(err.code(), "unsupported");
    assert_eq!(std::fs::read(&document).unwrap(), original, "never written");

    // Save as keeps a copy; the copy is the same document, so it opens read-only too.
    let copy = t.path().join("Copy");
    must(&conn, "project.save_as", json!({ "path": path_str(&copy) }));
    let status = serde_json::to_value(handle.status().unwrap()).unwrap();
    assert!(
        status["path"].as_str().unwrap().contains("Copy"),
        "{status}"
    );
    assert!(status["read_only"].is_string(), "{status}");
    assert_eq!(status["violations"].as_array().map(Vec::len), Some(1));
    drop(conn);
    engine.shutdown();
}

/// The status lists at most `MAX_REPORTED_VIOLATIONS`; its reason counts them all.
#[test]
fn a_status_lists_at_most_a_hundred_violations_and_counts_them_all() {
    let t = TempDir::new("broken-many");
    let folder = broken_project(t.path(), "Many", 150);
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
    let status = &opened["project"];
    // 100, as `ProjectStatus::violations` tells clients.
    assert_eq!(cutweave_engine::MAX_REPORTED_VIOLATIONS, 100);
    assert_eq!(status["violations"].as_array().map(Vec::len), Some(100));
    let reason = status["read_only"].as_str().unwrap();
    assert!(reason.contains("151 places"), "{reason}");
    assert!(
        reason.contains("duplicate_folder_name, dangling_reference"),
        "{reason}"
    );
    drop(conn);
    engine.shutdown();
}

/// The wire text of folder id `n`.
fn folder_id(n: u128) -> String {
    cutweave_model::FolderId::from_u128(n).to_string()
}

/// The session events among `events` (and `doc.reset`), by name, and the `project.opening` /
/// `project.open_failed` payloads. Document events of earlier edits may still arrive (the doc
/// actor's events are forwarded on their own thread), so they are left out.
fn open_events(events: &[EngineEvent]) -> (Vec<&'static str>, Vec<serde_json::Value>) {
    let names = events
        .iter()
        .map(EngineEvent::name)
        .filter(|n| {
            matches!(
                *n,
                "project.opening"
                    | "project.opened"
                    | "project.open_failed"
                    | "project.closed"
                    | "doc.reset"
            )
        })
        .collect();
    let payloads = events
        .iter()
        .filter(|e| matches!(e.name(), "project.opening" | "project.open_failed"))
        .map(EngineEvent::to_json)
        .collect();
    (names, payloads)
}

/// ADR-0029: an agent's open never drops an untitled document's work unless it says so; the
/// refusal changes nothing and is announced, and an open is framed by `project.opening`.
#[test]
fn an_open_or_close_refuses_to_drop_an_untitled_documents_work_unless_asked() {
    let t = TempDir::new("unsaved-untitled");
    let target = empty_project(t.path(), "Target");
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let h = engine.handle();
    let conn = h.connect(&agent("cli")).unwrap();

    // A fresh untitled document has nothing to lose: it opens and closes freely.
    assert!(!h.status().unwrap().dirty);
    must(&conn, "project.open", json!({ "path": path_str(&target) }));
    must(&conn, "project.close", json!({}));

    new_document(&conn, "Mine");
    assert!(h.status().unwrap().dirty);
    let mut events = h.subscribe();
    for args in [
        json!({ "path": path_str(&target) }),
        json!({ "path": path_str(&target), "discard_unsaved": false }),
    ] {
        let err = conn.call(Call::new("project.open", args)).unwrap_err();
        assert!(
            matches!(
                err,
                CmdError::Conflict {
                    reason: ConflictReason::UnsavedChanges,
                    ..
                }
            ),
            "{err}"
        );
        // The project's name is not in the message any more (#347).
        assert!(
            err.to_string().contains("the project has unsaved changes"),
            "{err}"
        );
        assert!(err.to_string().contains("discard_unsaved: true"), "{err}");
    }
    // Nothing changed, and the refusal was announced (not as an open that started).
    assert_eq!(h.state(), SessionState::NoProject);
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Mine");
    let (names, payloads) = open_events(&drain(&mut events));
    assert_eq!(names, ["project.open_failed", "project.open_failed"]);
    assert_eq!(payloads[0]["path"], path_str(&target));
    assert_eq!(payloads[0]["actor"], "agent:cli");
    assert_eq!(payloads[0]["code"], "conflict");
    assert_eq!(payloads[0]["reason"], "unsaved_changes");

    // Closing by default, or "saving" a document that has no file, is refused the same way.
    for args in [json!({}), json!({ "save": true })] {
        let err = conn.call(Call::new("project.close", args)).unwrap_err();
        assert!(err.to_string().contains("project.save_as"), "{err}");
        assert!(err.to_string().contains("save: false"), "{err}");
    }
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Mine");

    // Told to, it opens: project.opening first, then the swap and project.opened.
    let opened = must(
        &conn,
        "project.open",
        json!({ "path": path_str(&target), "discard_unsaved": true }),
    );
    assert_eq!(opened["project"]["name"], "Target");
    let (names, payloads) = open_events(&drain(&mut events));
    assert_eq!(names.first(), Some(&"project.opening"), "{names:?}");
    assert!(names.contains(&"doc.reset"), "{names:?}");
    assert_eq!(names.last(), Some(&"project.opened"), "{names:?}");
    assert!(!names.contains(&"project.open_failed"), "{names:?}");
    assert_eq!(
        payloads[0],
        json!({ "event": "project.opening", "path": path_str(&target), "actor": "agent:cli" })
    );

    // A failed open ends with project.open_failed.
    let missing = t.path().join("Missing");
    let err = conn
        .call(Call::new(
            "project.open",
            json!({ "path": path_str(&missing) }),
        ))
        .unwrap_err();
    let (names, payloads) = open_events(&drain(&mut events));
    assert_eq!(names, ["project.opening", "project.open_failed"]);
    assert_eq!(payloads[1]["code"], err.code());
    assert!(payloads[1]["reason"].is_null());
    assert_eq!(h.status().unwrap().name, "Target");
    engine.shutdown();
}

/// ADR-0029: a project's unsaved changes are saved first when autosave is on, and refused when
/// autosave is off (they would only be in the journal); `save: false` and `discard_unsaved`
/// drop them to the journal as asked.
#[test]
fn an_open_saves_a_projects_changes_with_autosave_on_and_refuses_with_it_off() {
    let t = TempDir::new("unsaved-project");
    let a = empty_project(t.path(), "A");
    let b = empty_project(t.path(), "B");
    let mut config = oneshot(t.path());
    // Slow autosave: the edits below stay unsaved until a close saves them.
    config.autosave = Some(AutosaveConfig {
        idle: Duration::from_secs(600),
        poll: Duration::from_millis(20),
        ..AutosaveConfig::default()
    });
    config.mode = EngineMode::Gui;
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let ui = h.connect(&Credential::Ui).unwrap();
    let cli = h.connect(&agent("cli")).unwrap();

    // Autosave on (the default): the open saves A, then opens B.
    must(&ui, "project.open", json!({ "path": path_str(&a) }));
    must(&ui, "project.rename", json!({ "name": "A edited" }));
    assert!(h.status().unwrap().dirty);
    must(&cli, "project.open", json!({ "path": path_str(&b) }));
    assert!(
        std::fs::read_to_string(a.join("A.cutweave"))
            .unwrap()
            .contains("A edited")
    );

    // Autosave off: refused, for the app's own connection too (one rule for every caller).
    must(
        &ui,
        "project.set_autosave",
        json!({ "enabled": false, "interval_s": 60, "keep_backups": 5 }),
    );
    must(&ui, "project.rename", json!({ "name": "B edited" }));
    for conn in [&cli, &ui] {
        let err = conn
            .call(Call::new("project.open", json!({ "path": path_str(&a) })))
            .unwrap_err();
        assert!(
            err.to_string().contains("the project has unsaved changes"),
            "{err}"
        );
        assert!(err.to_string().contains("project.save"), "{err}");
    }
    let err = cli.call(Call::new("project.close", json!({}))).unwrap_err();
    assert_eq!(err.code(), "conflict");
    assert_eq!(h.status().unwrap().name, "B edited");
    // `save: true` saves them, so it closes.
    must(&cli, "project.close", json!({ "save": true }));
    assert!(
        std::fs::read_to_string(b.join("B.cutweave"))
            .unwrap()
            .contains("B edited")
    );

    // Saved by hand, it opens; told to drop them, it opens without saving.
    must(&cli, "project.open", json!({ "path": path_str(&b) }));
    must(&ui, "project.rename", json!({ "name": "B again" }));
    must(&ui, "project.save", json!({}));
    must(&cli, "project.open", json!({ "path": path_str(&a) }));
    must(&ui, "project.rename", json!({ "name": "A dropped" }));
    must(
        &cli,
        "project.open",
        json!({ "path": path_str(&b), "discard_unsaved": true }),
    );
    assert_eq!(h.status().unwrap().name, "B again");
    assert!(
        !std::fs::read_to_string(a.join("A.cutweave"))
            .unwrap()
            .contains("A dropped")
    );
    engine.shutdown();
}

#[test]
fn ui_credentials_exist_only_in_gui_mode() {
    let mut config = EngineConfig::new(EngineMode::Headless);
    config.ui_token = Some(ui_token());
    let err = Engine::start(config).unwrap_err();
    assert_eq!(err.exit_code(), 13);
    let err = Engine::start(EngineConfig::new(EngineMode::Gui)).unwrap_err();
    assert_eq!(err.exit_code(), 13);
    let mut config = EngineConfig::new(EngineMode::Oneshot);
    config.port = Some(0);
    assert_eq!(Engine::start(config).unwrap_err().exit_code(), 2);

    let engine = Engine::start(EngineConfig::new(EngineMode::Headless)).unwrap();
    assert!(engine.handle().connect(&Credential::Ui).is_err());
    let system = engine.handle().connect(&Credential::Internal).unwrap();
    assert_eq!(system.ctx().actor().to_string(), "system");
    engine.shutdown();
}

#[test]
fn a_closed_connection_rolls_back_its_open_transaction() {
    let engine = Engine::start(EngineConfig::new(EngineMode::Oneshot)).unwrap();
    let h = engine.handle();
    let ui = h.connect(&agent("one")).unwrap();
    new_document(&ui, "Before");
    let other = h.connect(&agent("two")).unwrap();
    assert_ne!(ui.ctx().conn(), other.ctx().conn());
    let mut events = h.subscribe();
    let tx = must(
        &other,
        "edit.begin_tx",
        json!({ "kind": "gesture", "label": "Rename" }),
    );
    let tx_id = serde_json::from_value(tx["tx"].clone()).unwrap();
    other
        .call(Call::new("project.rename", json!({ "name": "During" })).in_tx(tx_id))
        .unwrap();
    assert_eq!(h.snapshot().unwrap().doc.meta.name, "During");
    drop(other);
    let closed = wait_for(&mut events, 5 * SEC, |e| e.name() == "tx.closed");
    assert_eq!(closed.payload()["outcome"], "rolled_back");
    assert_eq!(h.snapshot().unwrap().doc.meta.name, "Before");
    let _ = TxKind::Gesture;
    engine.shutdown();
}

#[test]
fn job_commands_run_against_the_job_manager() {
    let engine = Engine::start(EngineConfig::new(EngineMode::Oneshot)).unwrap();
    let h = engine.handle();
    let conn = h.connect(&agent("cli")).unwrap();
    let list = must(&conn, "job.list", json!({}));
    assert_eq!(list["active"], 0);
    let missing = format!("job_{:032x}", 7);
    let err = conn
        .call(Call::new("job.status", json!({ "id": missing })))
        .unwrap_err();
    assert_eq!(err.code(), "not_found");
    // From async code, `job.wait` runs off the async workers.
    let waited = h.runtime().block_on(conn.call_async(Call::new(
        "job.wait",
        json!({ "job_id": missing, "timeout_ms": 10 }),
    )));
    assert_eq!(waited.unwrap_err().code(), "not_found");
    // Engine commands cannot run inside a document transaction.
    let tx = must(&conn, "edit.begin_tx", json!({ "label": "Batch" }));
    let tx_id = serde_json::from_value(tx["tx"].clone()).unwrap();
    let err = conn
        .call(Call::new("job.list", json!({})).in_tx(tx_id))
        .unwrap_err();
    assert_eq!(err.code(), "unsupported");
    engine.shutdown();
}

// ----- the path policy -------------------------------------------------------------------------

/// Makes `link` a directory link to `target`: a symlink, or on Windows a junction when
/// symlinks need a privilege. Returns whether it worked.
fn dir_link(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link).is_ok()
            || std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(link)
                .arg(target)
                .output()
                .is_ok_and(|o| o.status.success())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

/// `name` with `{"path": path}` fails with `Invalid` at `/path`.
fn refused(conn: &cutweave_engine::Connection, name: &str, path: &Path) {
    let err = conn
        .call(Call::new(name, json!({ "path": path_str(path) })))
        .unwrap_err();
    assert!(
        matches!(&err, CmdError::Invalid { path, .. } if path == "/path"),
        "{name} {}: {err}",
        path.display()
    );
}

#[test]
fn agents_open_and_save_only_inside_allowed_roots_while_the_ui_is_unrestricted() {
    let t = TempDir::new("paths");
    let approved = t.path().join("approved");
    let outside = t.path().join("outside");
    std::fs::create_dir_all(&approved).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let inside_project = empty_project(&approved, "Inside");
    let outside_project = empty_project(&outside, "Outside");
    let mut config = EngineConfig::new(EngineMode::Gui);
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    config.allowed_roots = vec![approved.clone()];
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let mcp = h.connect(&agent("mcp")).unwrap();
    let user = h.connect(&Credential::Ui).unwrap();

    // Outside the roots, by name, by `..` or through a link inside a root: refused.
    refused(&mcp, "project.open", &outside_project);
    new_document(&mcp, "Agent draft");
    refused(&mcp, "project.save_as", &outside.join("Saved"));
    refused(
        &mcp,
        "project.save_as",
        &approved.join("..").join("outside").join("Dots"),
    );
    let link = approved.join("link");
    assert!(dir_link(&outside, &link), "could not create a link");
    refused(&mcp, "project.save_as", &link.join("Linked"));
    refused(&mcp, "project.open", &link.join("Outside"));
    assert!(!outside.join("Saved").exists() && !outside.join("Linked").exists());
    assert_eq!(h.state(), SessionState::NoProject);

    // Inside: fine.
    let saved = approved.join("Saved");
    must(&mcp, "project.save_as", json!({ "path": path_str(&saved) }));
    must(
        &mcp,
        "project.open",
        json!({ "path": path_str(&inside_project) }),
    );

    // The UI credential uses whatever the user picked; the folder of the project it opened
    // is then usable for agents too.
    must(
        &user,
        "project.open",
        json!({ "path": path_str(&outside_project) }),
    );
    let copy = outside_project.join("Copy");
    must(&mcp, "project.save_as", json!({ "path": path_str(&copy) }));
    must(
        &user,
        "project.save_as",
        json!({ "path": path_str(&t.path().join("Anywhere")) }),
    );
    refused(&mcp, "project.open", &outside_project);
    engine.shutdown();
}

/// WP-1J.05: `project.set_allowed_roots` replaces the approved roots (the `--allow-root` ones
/// too), stores them resolved, applies at once to an open agent connection, and is the UI
/// credential's alone; `project.info` reports the roots in effect.
#[test]
fn the_app_sets_the_allowed_roots_live_and_resolved() {
    let t = TempDir::new("setroots");
    let launch_root = t.path().join("launch");
    let footage = t.path().join("footage");
    std::fs::create_dir_all(&launch_root).unwrap();
    std::fs::create_dir_all(footage.join("day1")).unwrap();
    let in_launch = empty_project(&launch_root, "Launch");
    let in_footage = empty_project(&footage, "Footage");
    let mut config = EngineConfig::new(EngineMode::Gui);
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    config.allowed_roots = vec![launch_root.clone()];
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let user = h.connect(&Credential::Ui).unwrap();
    let cli = h.connect(&agent("cli")).unwrap();
    let roots_of = |conn: &cutweave_engine::Connection| {
        must(conn, "project.info", json!({}))["allowed_roots"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(roots_of(&cli), vec![path_str(&launch_root)]);
    must(
        &cli,
        "project.open",
        json!({ "path": path_str(&in_launch) }),
    );
    must(&cli, "project.close", json!({ "save": false }));

    // Bad lists change nothing: relative, `..`, missing, a file, too many.
    let file = footage.join("note.txt");
    std::fs::write(&file, b"x").unwrap();
    for (roots, pointer) in [
        (json!(["relative"]), "/roots/0"),
        (
            json!([
                path_str(&footage),
                path_str(&footage.join("day1").join(".."))
            ]),
            "/roots/1",
        ),
        (json!([path_str(&t.path().join("missing"))]), "/roots/0"),
        (json!([path_str(&file)]), "/roots/0"),
        (
            json!(vec![
                path_str(&footage);
                cutweave_engine::MAX_ALLOWED_ROOTS + 1
            ]),
            "/roots",
        ),
    ] {
        let err = user
            .call(Call::new(
                "project.set_allowed_roots",
                json!({ "roots": roots }),
            ))
            .unwrap_err();
        assert!(
            matches!(&err, CmdError::Invalid { path, .. } if path == pointer),
            "{err}"
        );
    }
    assert_eq!(roots_of(&cli), vec![path_str(&launch_root)]);

    // A link to the footage folder is stored resolved, and replaces the launch root.
    let link = t.path().join("footage-link");
    let root = if dir_link(&footage, &link) {
        link.clone()
    } else {
        footage.clone()
    };
    let out = must(
        &user,
        "project.set_allowed_roots",
        json!({ "roots": [path_str(&root)] }),
    );
    let stored = out["roots"][0].as_str().unwrap().to_owned();
    assert!(
        std::path::Path::new(&stored).ends_with("footage"),
        "resolved: {stored}"
    );
    assert!(!stored.starts_with(r"\\?\"), "{stored}");
    assert_eq!(roots_of(&cli), vec![stored.clone()]);
    // The same open connection: the old root is gone, the new one works at once.
    refused(&cli, "project.open", &in_launch);
    must(
        &cli,
        "project.open",
        json!({ "path": path_str(&in_footage) }),
    );
    // The open project's folder is listed too.
    assert!(roots_of(&cli).contains(&stored));
    // Removing it stops the same connection at once (the open project stays usable).
    must(&user, "project.set_allowed_roots", json!({ "roots": [] }));
    let err = cli
        .call(Call::new(
            "project.save_as",
            json!({ "path": path_str(&footage.join("day1").join("Copy")) }),
        ))
        .unwrap_err();
    assert!(
        err.to_string().contains("Settings > Agents and MCP"),
        "{err}"
    );

    // Agents may not change it.
    let err = cli
        .call(Call::new(
            "project.set_allowed_roots",
            json!({ "roots": [path_str(&footage)] }),
        ))
        .unwrap_err();
    assert_eq!(err.code(), "forbidden");
    engine.shutdown();
}

/// WP-1J.05: agent connections are listed with their last command and announced; the UI's are
/// not.
#[test]
fn agent_connections_are_listed_and_announced() {
    let t = TempDir::new("connections");
    let mut config = EngineConfig::new(EngineMode::Gui);
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let mut events = h.subscribe();
    let user = h.connect(&Credential::Ui).unwrap();
    let mcp = h.connect(&agent("mcp")).unwrap();
    let opened = wait_for(&mut events, 10 * SEC, |e| {
        e.name() == "project.connection_opened"
    });
    assert_eq!(opened.payload()["actor"], "agent:mcp");
    let _ = mcp.call(Call::new("project.set_autosave", json!({})));
    must(&mcp, "project.info", json!({}));
    let listed = must(&user, "project.connections", json!({}));
    let list = listed["connections"].as_array().unwrap();
    assert_eq!(list.len(), 1, "the UI is not an agent: {listed}");
    assert_eq!(list[0]["actor"], "agent:mcp");
    assert_eq!(list[0]["last_command"], "project.info");
    // Read-only and open to agents too.
    assert_eq!(
        must(&mcp, "project.connections", json!({}))["connections"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    drop(mcp);
    let closed = wait_for(&mut events, 10 * SEC, |e| {
        e.name() == "project.connection_closed"
    });
    assert_eq!(closed.payload()["last_command"], "project.connections");
    assert_eq!(
        must(&user, "project.connections", json!({}))["connections"],
        json!([])
    );
    engine.shutdown();
}

#[test]
fn without_allowed_roots_agents_are_confined_to_the_start_project() {
    let t = TempDir::new("noroots");
    let start = empty_project(t.path(), "Start");
    let other = empty_project(t.path(), "Other");
    let mut config = EngineConfig::new(EngineMode::Headless);
    config.project = Some(start.clone());
    let engine = Engine::start(config).unwrap();
    let cli = engine.handle().connect(&agent("cli")).unwrap();
    refused(&cli, "project.open", &other);
    refused(&cli, "project.save_as", &t.path().join("New"));
    // The start project stays usable after it was closed.
    must(&cli, "project.close", json!({ "save": false }));
    refused(&cli, "project.open", &other);
    must(&cli, "project.open", json!({ "path": path_str(&start) }));
    engine.shutdown();

    // Untitled and without roots: an agent can name no path at all.
    let engine = Engine::start(EngineConfig::new(EngineMode::Oneshot)).unwrap();
    let cli = engine.handle().connect(&agent("cli")).unwrap();
    new_document(&cli, "Nowhere");
    refused(&cli, "project.save_as", &t.path().join("Nowhere"));
    refused(&cli, "project.open", &start);
    engine.shutdown();
}

// ----- media.import ----------------------------------------------------------------------------

struct Index;

impl AnalysisStage for Index {
    fn name(&self) -> &'static str {
        "index"
    }
    fn builds_index(&self) -> bool {
        true
    }
    fn run(&self, _: &AnalysisInput, ctx: &JobCtx) -> Result<(), JobError> {
        ctx.check()
    }
}

/// A media subsystem: a fake prober and one analysis stage.
struct FakeMedia {
    probe: Arc<FakeProbe>,
    stages: Arc<AnalysisStages>,
}

impl FakeMedia {
    fn new(paths: &[&str]) -> FakeMedia {
        let mut probe = FakeProbe::new();
        for (i, p) in paths.iter().enumerate() {
            probe = probe.with(p, FakeProbe::video(p, 10 + i64::try_from(i).unwrap(), true));
        }
        let mut stages = AnalysisStages::new();
        stages.add(Arc::new(Index)).unwrap();
        FakeMedia {
            probe: Arc::new(probe),
            stages: Arc::new(stages),
        }
    }
}

impl Subsystems for FakeMedia {
    fn media_probe(&self) -> Option<Arc<dyn MediaProbe>> {
        Some(Arc::clone(&self.probe) as Arc<dyn MediaProbe>)
    }
    fn analysis_stages(&self) -> Option<Arc<AnalysisStages>> {
        Some(Arc::clone(&self.stages))
    }
}

#[test]
fn media_import_restricts_agents_to_allowed_roots_and_registers_one_undo_step() {
    let t = TempDir::new("import");
    let approved = t.path().join("approved");
    std::fs::create_dir_all(&approved).unwrap();
    let elsewhere = |n: &str| path_str(&t.path().join("elsewhere").join(n));
    let (a, b, c) = (
        elsewhere("a.mp4"),
        elsewhere("b.mp4"),
        path_str(&approved.join("c.mp4")),
    );
    let mut config = EngineConfig::new(EngineMode::Gui);
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    config.allowed_roots = vec![approved.clone()];
    config.subsystems = Some(Box::new(FakeMedia::new(&[&a, &b, &c])));
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let user = h.connect(&Credential::Ui).unwrap();
    let mcp = h.connect(&agent("mcp")).unwrap();
    new_document(&user, "Import");
    let mut events = h.subscribe();

    // The UI imports what the user picked, anywhere: one transaction, analysis queued.
    let out = must(&user, "media.import", json!({ "paths": [a, b] }));
    assert_eq!(out["media_ids"].as_array().unwrap().len(), 2);
    let jobs = out["job_ids"].as_array().unwrap().clone();
    assert_eq!(jobs.len(), 2);
    let done = must(
        &user,
        "job.wait",
        json!({ "job_id": jobs[0], "timeout_ms": 10_000 }),
    );
    assert_eq!(done["state"], "succeeded");
    let indexed = wait_for(&mut events, 10 * SEC, |e| {
        matches!(e, EngineEvent::Media(MediaEvent::Indexed(_)))
    });
    assert_eq!(indexed.name(), "media.indexed");
    wait_for(&mut events, 10 * SEC, |e| e.name() == "job.progress");
    let patched: Vec<_> = drain(&mut events)
        .into_iter()
        .filter(|e| e.name() == "doc.patched")
        .collect();
    assert!(patched.len() <= 1, "the import committed more than once");
    assert_eq!(must(&user, "media.list", json!({}))["total"], 2);

    // An agent may not read outside the project folder and the approved roots.
    let err = mcp
        .call(Call::new(
            "media.import",
            json!({ "paths": [elsewhere("a.mp4")] }),
        ))
        .unwrap_err();
    assert_eq!(err.code(), "invalid");
    assert!(err.to_string().contains("/paths/0"), "{err}");
    let out = must(&mcp, "media.import", json!({ "paths": [c] }));
    assert_eq!(out["media"][0]["duplicate"], false);

    // Each import is one undo step of its own actor.
    must(&user, "edit.undo", json!({}));
    assert_eq!(must(&user, "media.list", json!({}))["total"], 1);
    must(&mcp, "edit.undo", json!({}));
    assert_eq!(must(&user, "media.list", json!({}))["total"], 0);
    engine.shutdown();
}

#[test]
fn without_a_media_backend_every_file_fails_to_import() {
    let t = TempDir::new("nobackend");
    let engine = Engine::start(EngineConfig::new(EngineMode::Oneshot)).unwrap();
    let conn = engine.handle().connect(&Credential::Internal).unwrap();
    new_document(&conn, "Core");
    let mut config_root = t.path().to_path_buf();
    config_root.push("x.mp4");
    // `system` is restricted too (not the UI credential): no roots, no import.
    let err = conn
        .call(Call::new(
            "media.import",
            json!({ "paths": [path_str(&config_root)] }),
        ))
        .unwrap_err();
    assert_eq!(err.code(), "invalid");
    engine.shutdown();

    let mut config = EngineConfig::new(EngineMode::Oneshot);
    config.allowed_roots = vec![t.path().to_path_buf()];
    let engine = Engine::start(config).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    new_document(&conn, "Core");
    let out = must(
        &conn,
        "media.import",
        json!({ "paths": [path_str(&config_root)] }),
    );
    assert_eq!(out["failed"][0]["code"], "io");
    assert_eq!(out["media_ids"], json!([]));
    engine.shutdown();
}

#[test]
fn view_commands_change_the_session_view_state_and_notify_the_others() {
    let t = TempDir::new("view");
    let folder = empty_project(t.path(), "View");
    let mut config = EngineConfig::new(EngineMode::Oneshot);
    config.project = Some(folder.clone());
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let conn = h.connect(&agent("cli")).unwrap();
    let mut events = h.subscribe();
    must(&conn, "view.set_playhead", json!({ "at": "2s" }));
    let changed = wait_for(&mut events, 5 * SEC, |e| e.name() == "view.changed");
    let EngineEvent::View { origin, .. } = &changed else {
        panic!("{changed:?}");
    };
    assert_eq!(*origin, Some(conn.ctx().conn()));
    let view = must(&conn, "view.get", json!({}));
    assert_eq!(view["playhead"], 2 * 705_600_000_i64);
    // Closing flushes the view state with the project.
    must(&conn, "project.close", json!({ "save": false }));
    let ui_state = std::fs::read_to_string(folder.join(".cutweave").join("ui-state.json"));
    assert!(ui_state.unwrap().contains("1411200000"));
    engine.shutdown();
}

/// Issue #253 / ADR-0050: only the engine knows which project is open, so a `view.set` that
/// names the project it was built for is refused once the engine has left that project. Tested
/// here, against a running engine with two real projects, because this refusal is what the
/// editor's leading-edge flush rests on.
#[test]
fn a_view_patch_for_a_project_that_is_no_longer_open_is_refused_whole() {
    let t = TempDir::new("view-project");
    let a = empty_project(t.path(), "A");
    let b = empty_project(t.path(), "B");
    let engine = Engine::start(headless(t.path())).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();

    let opened = must(&conn, "project.open", json!({ "path": path_str(&a) }));
    let a_path = opened["project"]["path"].as_str().unwrap().to_owned();
    // A's view, as the person left it.
    must(
        &conn,
        "view.set",
        json!({"patch": {"playhead": "1s", "zoom": 250.0}, "project": a_path}),
    );

    let opened = must(&conn, "project.open", json!({ "path": path_str(&b) }));
    let b_path = opened["project"]["path"].as_str().unwrap().to_owned();
    assert_ne!(a_path, b_path);
    let before = must(&conn, "view.get", json!({}));

    // The patch A's view had in flight arrives now, naming A: refused whole, with a conflict
    // that no value error and no missing reference can be mistaken for.
    let err = conn
        .call(Call::new(
            "view.set",
            json!({
                "patch": {"playhead": "7s", "zoom": 32.0},
                "on_missing": "drop",
                "project": a_path,
            }),
        ))
        .unwrap_err();
    assert_eq!(err.code(), "conflict");
    assert!(
        matches!(&err, CmdError::Conflict { reason, .. } if *reason == ConflictReason::WrongProject),
        "{err:?}"
    );
    assert_eq!(
        must(&conn, "view.get", json!({})),
        before,
        "nothing of B's view changed"
    );

    // Naming B, the project that is open, is an ordinary patch.
    let after = must(
        &conn,
        "view.set",
        json!({"patch": {"playhead": "3s"}, "project": b_path}),
    );
    assert_eq!(after["playhead"], 3 * 705_600_000_i64);

    // And A still has its own view: the refused patch reached neither B's state nor A's file.
    must(&conn, "project.open", json!({ "path": path_str(&a) }));
    let a_view = must(&conn, "view.get", json!({}));
    assert_eq!(a_view["playhead"], 705_600_000_i64);
    assert_eq!(a_view["zoom"], 250.0);
    engine.shutdown();
}

// ----- recovery and autosave -------------------------------------------------------------------

/// Leaves `n` unsaved renames in the journal of `folder` (an engine shut down without saving).
fn leave_unsaved_work(folder: &Path, n: usize) {
    let mut config = EngineConfig::new(EngineMode::Oneshot);
    config.project = Some(folder.to_path_buf());
    let engine = Engine::start(config).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    new_document(&conn, "Saved");
    must(&conn, "project.save", json!({}));
    for i in 0..n {
        must(
            &conn,
            "project.rename",
            json!({ "name": format!("Edit {i}") }),
        );
    }
    drop(conn);
    engine.shutdown();
}

/// Issue #236 (found by the crash harness, WP-2J.05): a save writes `path_rel` of every asset
/// into the file, the open document keeps its own (nothing for a file imported in this
/// session), so a later patch that carries the asset as an old value (removing it, undoing its
/// import) does not match the saved document. Replay must not stop there and drop the edits
/// that follow; a checkpoint from before the import survives too.
#[test]
fn recovery_replays_edits_after_a_save_that_remove_media_imported_before_it() {
    let t = TempDir::new("recover-media");
    let folder = empty_project(t.path(), "Media");
    let file = t.path().join("late.mp4");
    std::fs::write(&file, b"a stub video").unwrap();
    {
        let mut config = oneshot(t.path());
        config.project = Some(folder.clone());
        config.subsystems = Some(Box::new(cutweave_engine::DevStubMedia));
        let engine = Engine::start(config).unwrap();
        let conn = engine.handle().connect(&agent("cli")).unwrap();
        must(
            &conn,
            "edit.checkpoint",
            json!({ "name": "before the file" }),
        );
        let imported = must(&conn, "media.import", json!({ "paths": [path_str(&file)] }));
        must(&conn, "project.save", json!({}));
        must(
            &conn,
            "media.remove",
            json!({ "id": imported["media_ids"][0] }),
        );
        must(&conn, "project.rename", json!({ "name": "After" }));
        drop(conn);
        engine.shutdown();
    }

    let engine = Engine::start(oneshot(t.path())).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
    assert_eq!(opened["project"]["recovery"]["records"], 2);
    let recovered = must(&conn, "project.recover", json!({}));
    assert_eq!(recovered["applied"], 2, "{recovered}");
    assert_eq!(recovered["records_lost"], false);
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "After");
    let media = must(&conn, "media.list", json!({}));
    assert_eq!(media["media"].as_array().map(Vec::len), Some(0), "{media}");
    let checkpoints = must(&conn, "edit.list_checkpoints", json!({}));
    assert_eq!(
        checkpoints["checkpoints"][0]["name"], "before the file",
        "{checkpoints}"
    );
    drop(conn);
    engine.shutdown();
}

#[test]
fn recovery_waits_for_a_decision_then_restores_and_autosaves() {
    let t = TempDir::new("recover");
    let folder = empty_project(t.path(), "Recover");
    leave_unsaved_work(&folder, 3);

    let mut config = oneshot(t.path());
    config.autosave = Some(AutosaveConfig {
        idle: Duration::from_millis(100),
        poll: Duration::from_millis(20),
        ..AutosaveConfig::default()
    });
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let conn = h.connect(&agent("cli")).unwrap();
    let mut events = h.subscribe();
    let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
    assert_eq!(opened["project"]["recovery"]["records"], 3);
    let announced = wait_for(&mut events, 5 * SEC, |e| {
        e.name() == "project.recovery_available"
    });
    assert_eq!(announced.payload()["records"], 3);
    // The saved document is shown; edits and saves wait for the decision.
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Saved");
    let err = conn
        .call(Call::new("project.rename", json!({ "name": "Too early" })))
        .unwrap_err();
    assert_eq!(err.code(), "unsupported", "{err}");
    assert_eq!(
        conn.call(Call::new("project.save", json!({})))
            .unwrap_err()
            .code(),
        "unsupported"
    );

    let recovered = must(&conn, "project.recover", json!({}));
    assert_eq!(recovered["applied"], 3);
    assert_eq!(recovered["records_lost"], false);
    assert!(recovered["project"]["recovery"].is_null());
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Edit 2");
    // Undo history came back with the journal.
    must(&conn, "edit.undo", json!({}));
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Edit 1");
    // The restored work is unsaved until autosave writes it.
    let saved = wait_for(&mut events, 10 * SEC, |e| {
        matches!(e, EngineEvent::Project(ProjectEvent::Saved(_)))
    });
    assert!(
        saved.payload()["path"]
            .as_str()
            .unwrap()
            .ends_with("Recover.cutweave")
    );
    let deadline = Instant::now() + 5 * SEC;
    while h.status().unwrap().dirty && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!h.status().unwrap().dirty);
    engine.shutdown();
    let on_disk = ProjectStore::open(&folder).unwrap();
    assert_eq!(on_disk.project.meta.name, "Edit 1");
    assert!(on_disk.report.recovery.is_none());
}

/// CRC-32 (IEEE, the journal frame checksum), so a test can write a frame the scan accepts.
fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = !0_u32;
    for part in parts {
        for &b in *part {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
    }
    !c
}

/// Rewrites the `n`th commit record (from 1) of the newest journal segment of `folder` so that
/// its checksum is good but its patch's first preimage is not what the document holds there: a
/// record the scan reads whole and replay cannot apply. Returns every commit's time (`at`), in
/// order.
fn break_preimage(folder: &Path, n: usize) -> Vec<serde_json::Value> {
    let dir = folder.join(".cutweave").join("journal");
    let frames = |bytes: &[u8]| -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        let mut pos = 8;
        while pos < bytes.len() {
            let len = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            out.push(serde_json::from_slice(&bytes[pos + 4..pos + 4 + len]).unwrap());
            pos += len + 8;
        }
        out
    };
    let newest = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "jnl"))
        .max_by_key(|p| frames(&std::fs::read(p).unwrap())[0]["generation"].as_u64())
        .unwrap();
    let bytes = std::fs::read(&newest).unwrap();
    let mut out = bytes[..8].to_vec();
    let mut commits = 0;
    let mut at = Vec::new();
    for mut entry in frames(&bytes) {
        if entry["type"] == "commit" {
            commits += 1;
            at.push(entry["commit"]["at"].clone());
            if commits == n {
                let op = &mut entry["commit"]["patch"][0];
                assert!(op.get("old").is_some(), "{op}");
                op["old"] = json!("not what the document holds");
            }
        }
        let payload = serde_json::to_vec(&entry).unwrap();
        let len = u32::try_from(payload.len()).unwrap().to_le_bytes();
        out.extend_from_slice(&len);
        out.extend_from_slice(&payload);
        out.extend_from_slice(&crc32(&[&len, &payload]).to_le_bytes());
    }
    assert!(commits >= n, "the segment holds {commits} commits");
    std::fs::write(&newest, out).unwrap();
    at
}

/// Issue #396: a record that reads whole but whose patch does not apply stops replay there, and
/// that record and every one after it are not restored. The scan used to offer them all and
/// warn of nothing (`records` 3, `chain_incomplete` false, then `applied` 1 and `records_lost`).
/// The offer is now a dry run of that replay, so before anyone decides it counts only what a
/// restore brings back and says that records will be lost, alike in `project.open`'s status and
/// the `project.recovery_available` event; the restore then does exactly what it said. With the
/// first record broken nothing comes back, and the offer still stands, so the loss is not silent.
#[test]
fn the_recovery_offer_counts_only_what_a_restore_brings_back() {
    for broken in 1..=3_u64 {
        let t = TempDir::new("recover-mismatch");
        let folder = empty_project(t.path(), "Mismatch");
        leave_unsaved_work(&folder, 3);
        let at = break_preimage(&folder, usize::try_from(broken).unwrap());
        let restorable = broken - 1;

        let engine = Engine::start(oneshot(t.path())).unwrap();
        let h = engine.handle();
        let conn = h.connect(&agent("cli")).unwrap();
        let mut events = h.subscribe();
        let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
        let offer = opened["project"]["recovery"].clone();
        assert_eq!(offer["records"], restorable, "broken {broken}: {offer}");
        assert_eq!(offer["records_lost"], true, "broken {broken}: {offer}");
        // The scan read every record, so the chain is whole: that flag says nothing of loss.
        assert_eq!(offer["chain_incomplete"], false, "broken {broken}: {offer}");
        let base = offer["base_rev"].as_u64().unwrap();
        assert_eq!(
            offer["last_rev"],
            base + restorable,
            "broken {broken}: {offer}"
        );
        // The last edit that comes back; with none, the newest one the journal holds.
        let last = if restorable == 0 {
            at.len()
        } else {
            usize::try_from(restorable).unwrap()
        };
        assert_eq!(offer["last_ts"], at[last - 1], "broken {broken}: {offer}");
        let announced = wait_for(&mut events, 5 * SEC, |e| {
            e.name() == "project.recovery_available"
        });
        assert_eq!(announced.payload(), offer, "broken {broken}");

        let recovered = must(&conn, "project.recover", json!({}));
        assert_eq!(
            recovered["applied"], offer["records"],
            "broken {broken}: {recovered}"
        );
        assert_eq!(
            recovered["records_lost"], true,
            "broken {broken}: {recovered}"
        );
        let name = if restorable == 0 {
            "Saved".to_owned()
        } else {
            format!("Edit {}", restorable - 1)
        };
        assert_eq!(
            must(&conn, "project.info", json!({}))["name"],
            name.as_str()
        );
        // What the dialog tells the person: the records that did not come back are kept in the
        // project's backups folder.
        let backups = folder.join(".cutweave").join("backups");
        assert!(
            std::fs::read_dir(&backups).unwrap().any(|e| e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("journal-replaced-")),
            "broken {broken}: the segment is kept in {}",
            backups.display()
        );
        drop(conn);
        engine.shutdown();
    }
}

/// The part of a journal segment a test damages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Damage {
    /// The segment's header: nothing says which document the segment continues.
    Header,
    /// The first transaction after the save, behind a header that reads.
    FirstCommit,
}

/// Flips one byte inside the payload of the newest journal segment's header frame, or of its
/// first commit record, as a bad sector would: the frame's length stays whole, so the scan reads
/// on to it and its checksum fails. Returns the segment's path and the damaged bytes.
fn damage_journal(folder: &Path, damage: Damage) -> (std::path::PathBuf, Vec<u8>) {
    let dir = folder.join(".cutweave").join("journal");
    let frames = |bytes: &[u8]| -> Vec<(usize, serde_json::Value)> {
        let mut out = Vec::new();
        let mut pos = 8;
        while pos < bytes.len() {
            let len = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as usize;
            out.push((
                pos,
                serde_json::from_slice(&bytes[pos + 4..pos + 4 + len]).unwrap(),
            ));
            pos += len + 8;
        }
        out
    };
    let newest = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "jnl"))
        .max_by_key(|p| frames(&std::fs::read(p).unwrap())[0].1["generation"].as_u64())
        .unwrap();
    let mut bytes = std::fs::read(&newest).unwrap();
    let all = frames(&bytes);
    let (start, entry) = match damage {
        Damage::Header => all.first().unwrap(),
        Damage::FirstCommit => all.iter().find(|(_, e)| e["type"] == "commit").unwrap(),
    };
    assert!(
        damage != Damage::FirstCommit
            || all.iter().filter(|(_, e)| e["type"] == "commit").count() > 1,
        "the commits after the damaged one are lost with it: {entry}"
    );
    bytes[start + 4 + 16] ^= 0x55;
    std::fs::write(&newest, &bytes).unwrap();
    (newest, bytes)
}

/// When `path` was last written, as the engine reports times.
fn modified_ms(path: &Path) -> u64 {
    let at = std::fs::metadata(path).unwrap().modified().unwrap();
    u64::try_from(
        at.duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// The file in `folder`'s backups whose name starts with `prefix`.
fn backup_named(folder: &Path, prefix: &str) -> Option<std::path::PathBuf> {
    std::fs::read_dir(folder.join(".cutweave").join("backups"))
        .ok()?
        .map(|e| e.unwrap().path())
        .find(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(prefix))
        })
}

/// Issue #398: when the first record of the unsaved work cannot be read -- the segment's header,
/// or the first transaction behind a header that reads -- the project used to open with no offer
/// and no warning, and the segment went to the backups folder unannounced. Now that is an offer
/// with nothing to restore and the loss flagged (#396's zero-restorable state), alike in the
/// status and the event; saves wait for the decision; the decision reports the loss and keeps
/// the damaged segment, byte for byte, in the project's backups folder.
#[test]
fn an_unreadable_journal_is_offered_with_nothing_to_restore_and_the_loss_flagged() {
    for damage in [Damage::Header, Damage::FirstCommit] {
        for decide in ["project.recover", "project.discard_recovery"] {
            let t = TempDir::new("recover-unreadable");
            let folder = empty_project(t.path(), "Unreadable");
            leave_unsaved_work(&folder, 3);
            let (segment, damaged) = damage_journal(&folder, damage);
            let written = modified_ms(&segment);
            let case = format!("{damage:?}, {decide}");

            let engine = Engine::start(oneshot(t.path())).unwrap();
            let h = engine.handle();
            let conn = h.connect(&agent("cli")).unwrap();
            let mut events = h.subscribe();
            let opened = must(&conn, "project.open", json!({ "path": path_str(&folder) }));
            let offer = opened["project"]["recovery"].clone();
            assert!(offer.is_object(), "{case}: no offer in {opened}");
            assert_eq!(offer["records"], 0, "{case}: {offer}");
            assert_eq!(offer["records_lost"], true, "{case}: {offer}");
            // Reading stopped before the journal's end.
            assert_eq!(offer["chain_incomplete"], true, "{case}: {offer}");
            assert_eq!(offer["last_rev"], offer["base_rev"], "{case}: {offer}");
            // No transaction could be read, so the time is when the journal was last written.
            assert_eq!(offer["last_ts"], written, "{case}: {offer}");
            let announced = wait_for(&mut events, 5 * SEC, |e| {
                e.name() == "project.recovery_available"
            });
            assert_eq!(announced.payload(), offer, "{case}");
            // Saving now would orphan the journal: it waits for the decision like any offer.
            assert_eq!(must(&conn, "project.info", json!({}))["name"], "Saved");
            assert_eq!(
                conn.call(Call::new("project.save", json!({})))
                    .unwrap_err()
                    .code(),
                "unsupported",
                "{case}"
            );

            let decided = must(&conn, decide, json!({}));
            assert_eq!(decided["applied"], 0, "{case}: {decided}");
            if decide == "project.recover" {
                // The restore says what the offer said (the restart path reads this).
                assert_eq!(decided["records_lost"], true, "{case}: {decided}");
            }
            assert!(decided["project"]["recovery"].is_null(), "{case}");
            assert_eq!(decided["project"]["rev"], offer["base_rev"], "{case}");
            assert_eq!(must(&conn, "project.info", json!({}))["name"], "Saved");
            // What the dialog tells the person: the edits are kept in the backups folder.
            let prefix = match damage {
                Damage::Header => "journal-unreadable-",
                Damage::FirstCommit => "journal-replaced-",
            };
            let kept = backup_named(&folder, prefix)
                .unwrap_or_else(|| panic!("{case}: no {prefix}* in the backups folder"));
            assert_eq!(std::fs::read(&kept).unwrap(), damaged, "{case}");
            // The project edits and saves as usual, and the damage is not offered again.
            must(&conn, "project.rename", json!({ "name": "After" }));
            must(&conn, "project.save", json!({}));
            drop(conn);
            engine.shutdown();
            let reopened = ProjectStore::open(&folder).unwrap();
            assert_eq!(reopened.project.meta.name, "After", "{case}");
            assert!(reopened.report.recovery.is_none(), "{case}");
        }
    }
}

/// #398, the supervised restart: main reopens the project with `--project`, reads the pending
/// offer from the status (`rpc.hello`) and calls `project.recover` itself. With an unreadable
/// journal both used to say there was nothing to restore; now the status carries the offer and
/// the restore reports the loss, which main passes on to the editor's restart notice.
#[test]
fn a_restart_over_an_unreadable_journal_reports_the_loss() {
    for damage in [Damage::Header, Damage::FirstCommit] {
        let t = TempDir::new("restart-unreadable");
        let folder = empty_project(t.path(), "Restart");
        leave_unsaved_work(&folder, 2);
        damage_journal(&folder, damage);
        let mut config = EngineConfig::new(EngineMode::Oneshot);
        config.project = Some(folder.clone());
        let engine = Engine::start(config).unwrap();
        let h = engine.handle();
        let status = h.status().unwrap();
        let offer = status.recovery.as_ref().unwrap_or_else(|| {
            panic!("{damage:?}: the status carries no offer, so main would not recover")
        });
        assert_eq!(offer.records, 0, "{damage:?}");
        assert!(offer.records_lost, "{damage:?}");
        let conn = h.connect(&agent("cli")).unwrap();
        let out = must(&conn, "project.recover", json!({}));
        assert_eq!(out["applied"], 0, "{damage:?}: {out}");
        assert_eq!(out["records_lost"], true, "{damage:?}: {out}");
        drop(conn);
        engine.shutdown();
    }
}

#[test]
fn discarding_recovery_keeps_the_saved_document() {
    let t = TempDir::new("discard");
    let folder = empty_project(t.path(), "Discard");
    leave_unsaved_work(&folder, 2);
    // At start (`--project`), the pending recovery is part of the status.
    let mut config = EngineConfig::new(EngineMode::Oneshot);
    config.project = Some(folder.clone());
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let status = h.status().unwrap();
    assert_eq!(status.state, SessionState::Open);
    assert_eq!(status.recovery.as_ref().map(|r| r.records), Some(2));
    let conn = h.connect(&agent("cli")).unwrap();
    let out = must(&conn, "project.discard_recovery", json!({}));
    assert_eq!(out["applied"], 0);
    assert!(out["project"]["recovery"].is_null());
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "Saved");
    // A decision is made once.
    let err = conn
        .call(Call::new("project.recover", json!({})))
        .unwrap_err();
    assert_eq!(err.code(), "invalid");
    must(&conn, "project.rename", json!({ "name": "After discard" }));
    must(&conn, "project.save", json!({}));
    engine.shutdown();
    let on_disk = ProjectStore::open(&folder).unwrap();
    assert_eq!(on_disk.project.meta.name, "After discard");
    assert!(on_disk.report.recovery.is_none());
}

// ----- determinism -----------------------------------------------------------------------------

#[test]
fn deterministic_ids_seed_the_document_and_the_jobs_separately() {
    let t = TempDir::new("seed");
    let path = path_str(&t.path().join("m").join("a.mp4"));
    let run = || {
        let mut config = EngineConfig::new(EngineMode::Oneshot);
        config.deterministic_ids = Some(42);
        config.allowed_roots = vec![t.path().to_path_buf()];
        config.subsystems = Some(Box::new(FakeMedia::new(&[&path])));
        let engine = Engine::start(config).unwrap();
        let conn = engine.handle().connect(&agent("cli")).unwrap();
        let doc = must(&conn, "project.new", json!({ "name": "Seeded" }));
        let import = must(&conn, "media.import", json!({ "paths": [path] }));
        let out = (doc, import["media_ids"].clone(), import["job_ids"].clone());
        engine.shutdown();
        out
    };
    let first = run();
    let second = run();
    assert_eq!(first, second);
    let doc_id = first.0["sequence"].as_str().unwrap();
    let job_id = first.2[0].as_str().unwrap();
    assert_ne!(
        doc_id.split_once('_').unwrap().1,
        job_id.split_once('_').unwrap().1,
        "job ids must come from their own stream"
    );
}

// ----- dev stub media (R27) --------------------------------------------------------------------

#[test]
fn dev_stub_media_imports_by_extension_and_the_media_goes_on_the_timeline() {
    let t = TempDir::new("stub");
    let file = |n: &str, bytes: &[u8]| {
        let p = t.path().join(n);
        std::fs::write(&p, bytes).unwrap();
        path_str(&p)
    };
    let (mp4, wav, png) = (
        file("a.mp4", b"video"),
        file("b.wav", b"audio"),
        file("c.png", b"image"),
    );
    let (txt, gone) = (file("d.txt", b"text"), path_str(&t.path().join("gone.mp4")));

    let mut config = oneshot(t.path());
    config.subsystems = Some(Box::new(cutweave_engine::DevStubMedia));
    let engine = Engine::start(config).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    let (sequence, track) = new_document(&conn, "Stub");
    let out = must(
        &conn,
        "media.import",
        json!({ "paths": [mp4, wav, png, txt, gone] }),
    );
    let ids = out["media_ids"].as_array().unwrap().clone();
    assert_eq!(ids.len(), 3, "{out}");
    assert_eq!(out["failed"].as_array().unwrap().len(), 2, "{out}");
    assert_eq!(must(&conn, "media.list", json!({}))["total"], 3);

    let inserted = must(
        &conn,
        "timeline.insert",
        json!({ "sequence": sequence, "track": track, "media": ids[0], "at": "0s" }),
    );
    // Video with audio: linked video and audio clips.
    assert_eq!(inserted["clips"].as_array().unwrap().len(), 2);
    let still = must(
        &conn,
        "timeline.insert",
        json!({ "sequence": sequence, "track": track, "media": ids[2], "at": "10s", "duration": "3s" }),
    );
    assert_eq!(still["clips"].as_array().unwrap().len(), 1);
    engine.shutdown();
}

#[test]
fn without_the_dev_stub_an_existing_mp4_still_fails_to_import() {
    let t = TempDir::new("nostub");
    let mp4 = t.path().join("a.mp4");
    std::fs::write(&mp4, b"video").unwrap();
    let engine = Engine::start(oneshot(t.path())).unwrap();
    let conn = engine.handle().connect(&agent("cli")).unwrap();
    new_document(&conn, "Core");
    let out = must(&conn, "media.import", json!({ "paths": [path_str(&mp4)] }));
    assert_eq!(out["failed"][0]["code"], "io");
    assert_eq!(out["media_ids"], json!([]));
    engine.shutdown();
}

// ----- edit.set_history_limit (WP-2A.13) ------------------------------------------------------

#[test]
fn set_history_limit_holds_across_projects_and_project_info_reports_it() {
    let t = TempDir::new("history-limit");
    let a = empty_project(t.path(), "A");
    let b = empty_project(t.path(), "B");
    let mut config = oneshot(t.path());
    config.mode = EngineMode::Gui;
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let conn = h.connect(&Credential::Ui).unwrap();
    let cli = h.connect(&agent("cli")).unwrap();
    must(&conn, "project.open", json!({ "path": path_str(&a) }));
    assert_eq!(
        must(&conn, "project.info", json!({}))["history_limit"],
        1000
    );

    // An agent reads the limit and cannot change it.
    let err = cli
        .call(Call::new("edit.set_history_limit", json!({ "steps": 2 })))
        .unwrap_err();
    assert_eq!(err.code(), "forbidden");
    assert_eq!(must(&cli, "project.info", json!({}))["history_limit"], 1000);

    for name in ["one", "two", "three"] {
        must(&conn, "project.rename", json!({ "name": name }));
    }
    let rev = h.status().unwrap().rev;
    let out = must(&conn, "edit.set_history_limit", json!({ "steps": 2 }));
    assert_eq!(out["steps"], 2);
    // Not an edit: the document revision holds.
    assert_eq!(h.status().unwrap().rev, rev);
    assert_eq!(must(&cli, "project.info", json!({}))["history_limit"], 2);
    // Two of the three edits undo; the oldest was dropped.
    must(&conn, "edit.undo", json!({}));
    must(&conn, "edit.undo", json!({}));
    let err = conn.call(Call::new("edit.undo", json!({}))).unwrap_err();
    assert_eq!(err.code(), "invalid");
    assert_eq!(must(&conn, "project.info", json!({}))["name"], "one");

    // The limit also holds for the next project the engine opens (a session swap).
    must(&conn, "project.close", json!({ "save": false }));
    must(&conn, "project.open", json!({ "path": path_str(&b) }));
    assert_eq!(must(&conn, "project.info", json!({}))["history_limit"], 2);
    for name in ["b1", "b2", "b3"] {
        must(&conn, "project.rename", json!({ "name": name }));
    }
    must(&conn, "edit.undo", json!({}));
    must(&conn, "edit.undo", json!({}));
    let err = conn.call(Call::new("edit.undo", json!({}))).unwrap_err();
    assert_eq!(err.code(), "invalid");
    engine.shutdown();
}

// ----- project.set_autosave (WP-1M.10) --------------------------------------------------------

fn fast_autosave(t: &TempDir) -> EngineConfig {
    let mut config = oneshot(t.path());
    config.autosave = Some(AutosaveConfig {
        idle: Duration::from_millis(100),
        poll: Duration::from_millis(20),
        ..AutosaveConfig::default()
    });
    config
}

#[test]
fn set_autosave_never_dirties_and_off_stops_autosaves_across_projects() {
    let t = TempDir::new("set-autosave");
    let a = empty_project(t.path(), "A");
    let b = empty_project(t.path(), "B");
    // The app applies the person's preference to its own engine: the UI credential only.
    let mut config = fast_autosave(&t);
    config.mode = EngineMode::Gui;
    config.ui_token = Some(ui_token());
    config.api.run_dir = Some(t.path().join("run"));
    let engine = Engine::start(config).unwrap();
    let h = engine.handle();
    let conn = h.connect(&Credential::Ui).unwrap();
    let mut events = h.subscribe();
    must(&conn, "project.open", json!({ "path": path_str(&a) }));
    assert!(!h.status().unwrap().dirty);
    // An agent cannot override it (WP-1J.05).
    let err = h
        .connect(&agent("cli"))
        .unwrap()
        .call(Call::new(
            "project.set_autosave",
            json!({ "enabled": false, "interval_s": 60, "keep_backups": 5 }),
        ))
        .unwrap_err();
    assert_eq!(err.code(), "forbidden");

    let out = must(
        &conn,
        "project.set_autosave",
        json!({ "enabled": false, "interval_s": 60, "keep_backups": 5 }),
    );
    assert_eq!(out["interval_s"], 60);
    // Not an edit: the project stays clean, nothing is journaled, the document revision holds.
    let status = h.status().unwrap();
    assert!(!status.dirty);
    let rev = status.rev;
    must(
        &conn,
        "project.set_autosave",
        json!({ "enabled": false, "interval_s": 60, "keep_backups": 5 }),
    );
    assert_eq!(h.status().unwrap().rev, rev);
    assert!(!h.status().unwrap().dirty);
    for bad in [
        json!({ "enabled": true, "interval_s": 0, "keep_backups": 5 }),
        json!({ "enabled": true, "interval_s": 30, "keep_backups": 0 }),
    ] {
        let err = conn
            .call(Call::new("project.set_autosave", bad))
            .unwrap_err();
        assert_eq!(err.code(), "invalid");
    }

    must(&conn, "project.rename", json!({ "name": "Edited" }));
    std::thread::sleep(Duration::from_millis(600));
    assert!(h.status().unwrap().dirty, "autosave is off");
    assert!(
        !std::fs::read_to_string(a.join("A.cutweave"))
            .unwrap()
            .contains("Edited")
    );

    // The preference also holds for the next project the engine opens (a session swap).
    must(&conn, "project.close", json!({ "save": false }));
    must(&conn, "project.open", json!({ "path": path_str(&b) }));
    must(&conn, "project.rename", json!({ "name": "Edited B" }));
    std::thread::sleep(Duration::from_millis(600));
    assert!(h.status().unwrap().dirty);

    // Turning it on saves the pending edit.
    must(
        &conn,
        "project.set_autosave",
        json!({ "enabled": true, "interval_s": 30, "keep_backups": 10 }),
    );
    wait_for(&mut events, 10 * SEC, |e| {
        matches!(e, EngineEvent::Project(ProjectEvent::Saved(_)))
    });
    engine.shutdown();
    assert_eq!(
        ProjectStore::open(&b).unwrap().project.meta.name,
        "Edited B"
    );
}
