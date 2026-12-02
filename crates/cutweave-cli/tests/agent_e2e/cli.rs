// SPDX-License-Identifier: GPL-3.0-or-later
//! The parity side of the package: the same two edits built with the command line instead of MCP,
//! so a test can compare the timelines (acceptance: the MCP run equals the CLI run, ignoring ids).
//!
//! A real headless engine (`cutweave engine --headless`, FFmpeg) and one `cutweave exec` /
//! `cutweave query` process per request, attached through the engine's run-file: the way a shell
//! script drives Cutweave. The steps are the commands the MCP tools run (`clip_split` is
//! `clip.split`), with the same arguments.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

use crate::{Env, youtube};

const BIN: &str = env!("CARGO_BIN_EXE_cutweave");

/// A headless engine and the run directory the CLI finds it by; killed on drop.
pub struct Cli {
    child: Child,
    _stdout: BufReader<std::process::ChildStdout>,
    run_dir: std::path::PathBuf,
}

impl Cli {
    pub fn start(work: &Path) -> Cli {
        let run_dir = work.join("run");
        std::fs::create_dir_all(&run_dir).unwrap();
        let mut child = Command::new(BIN)
            .args(["engine", "--headless", "--port", "0", "--no-log"])
            .arg("--run-dir")
            .arg(&run_dir)
            .arg("--allow-root")
            .arg(work)
            .arg("--cache-dir")
            .arg(work.join("cache"))
            .env_remove("CUTWEAVE_DETERMINISTIC_IDS")
            .env_remove("CUTWEAVE_DEV_STUB_MEDIA")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn cutweave engine");
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        let ready: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert_eq!(ready["event"], "ready", "{line}");
        Cli {
            child,
            _stdout: stdout,
            run_dir,
        }
    }

    fn run(&self, args: &[&str]) -> Value {
        let out = Command::new(BIN)
            .args(args)
            .arg("--run-dir")
            .arg(&self.run_dir)
            .output()
            .expect("run cutweave");
        assert!(
            out.status.success(),
            "cutweave {args:?} failed: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stdout)))
    }

    /// `cutweave exec` of one command; its output.
    pub fn exec(&self, cmd: &str, args: Value) -> Value {
        let request = json!({ "cmd": cmd, "args": args }).to_string();
        let out = self.run(&["exec", &request]);
        // One step answers with the step's output, several with `steps`.
        out.get("output")
            .cloned()
            .or_else(|| out["steps"][0].get("output").cloned())
            .unwrap_or(out)
    }

    pub fn query(&self, name: &str, args: Value) -> Value {
        // The CLI wraps a query's answer with the document revision.
        let out = self.run(&["query", name, &args.to_string()]);
        out.get("output").cloned().unwrap_or(out)
    }

    /// Waits for every job a result lists.
    pub fn wait_all(&self, jobs: &Value) {
        for job in jobs.as_array().unwrap() {
            for _ in 0..30 {
                let state = self.exec("job.wait", json!({ "job_id": job, "timeout_ms": 60_000 }));
                if !matches!(state["state"].as_str(), Some("queued" | "running")) {
                    assert_eq!(state["state"], "succeeded", "{state}");
                    break;
                }
            }
        }
    }
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Script (a) as shell commands; returns the final `timeline.get` (depth 2) and `item.get` of the
/// first B-roll clip, as the MCP script reads them.
pub fn youtube(env: &Env, work: &Path) -> Value {
    let media_dir = work.join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    let paths: Vec<String> = [youtube::A_ROLL, youtube::B_ROLL[0], youtube::B_ROLL[1]]
        .iter()
        .map(|n| env.stage(n, &media_dir).to_string_lossy().into_owned())
        .collect();
    let cli = Cli::start(work);
    let created = cli.exec(
        "project.new",
        json!({ "name": youtube::PROJECT, "main_magnetic": true }),
    );
    let (sequence, v1) = (created["sequence"].clone(), created["video_track"].clone());
    let imported = cli.exec("media.import", json!({ "paths": paths }));
    cli.wait_all(&imported["job_ids"]);
    let media = imported["media_ids"].as_array().unwrap().clone();

    let placed = cli.exec(
        "timeline.insert",
        json!({ "sequence": sequence, "track": v1, "media": media[0], "at": 0 }),
    );
    let first = cli.exec(
        "clip.split",
        json!({ "item": placed["clips"][0], "at": "12s" }),
    );
    let second = cli.exec("clip.split", json!({ "item": first["right"], "at": "20s" }));
    cli.exec("item.delete", json!({ "items": [second["left"]] }));
    cli.exec(
        "clip.trim",
        json!({ "item": second["right"], "edge": "end", "to": "24s" }),
    );
    let v2 = cli.exec(
        "track.add",
        json!({ "sequence": sequence, "kind": "video" }),
    )["track"]
        .clone();
    let b1 = cli.exec(
        "timeline.insert",
        json!({ "sequence": sequence, "track": v2, "media": media[1], "at": "6s",
                "duration": "4s", "link": false }),
    )["clips"][0]
        .clone();
    let b2 = cli.exec(
        "timeline.insert",
        json!({ "sequence": sequence, "track": v2, "media": media[2], "at": "16s",
                "duration": "3s" }),
    )["clips"][0]
        .clone();
    cli.exec(
        "item.set_props",
        json!({ "items": [b1, b2], "props": { "name": "B-roll" } }),
    );
    json!({
        "timeline": cli.query("timeline.get", json!({ "sequence": sequence, "depth": 2 })),
        "items": [cli.query("item.get", json!({ "item": b1 }))],
    })
}

/// Script (b) as shell commands; returns `timeline.get` of the short (depth 2) and `item.get` of
/// its picture and music clips.
pub fn short(env: &Env, work: &Path) -> Value {
    use crate::short::{FILES, FILL_SCALE, PAN, PROJECT};
    let media_dir = work.join("media");
    std::fs::create_dir_all(&media_dir).unwrap();
    let paths: Vec<String> = FILES
        .iter()
        .map(|n| env.stage(n, &media_dir).to_string_lossy().into_owned())
        .collect();
    let cli = Cli::start(work);
    cli.exec("project.new", json!({ "name": PROJECT }));
    let made = cli.exec(
        "sequence.create",
        json!({ "name": "Short", "preset": "9:16", "main_magnetic": true }),
    );
    let sequence = made["sequence"].clone();
    let imported = cli.exec("media.import", json!({ "paths": paths }));
    cli.wait_all(&imported["job_ids"]);
    let media = imported["media_ids"].as_array().unwrap().clone();
    let video = cli.exec(
        "timeline.insert",
        json!({ "sequence": sequence, "track": made["video_track"], "media": media[0],
                "at": 0, "duration": "5s", "link": false }),
    )["clips"][0]
        .clone();
    let music = cli.exec(
        "timeline.insert",
        json!({ "sequence": sequence, "track": made["audio_track"], "media": media[1],
                "at": 0, "duration": "5s" }),
    )["clips"][0]
        .clone();
    cli.exec(
        "item.set_props",
        json!({ "item": video, "props": { "transform": { "scale": { "x": FILL_SCALE, "y": FILL_SCALE } } } }),
    );
    cli.exec(
        "keyframe.set",
        json!({ "item": video, "prop": "transform.position", "keys": [
            { "at": "0s", "value": { "x": PAN, "y": 0 }, "easing": "linear" },
            { "at": "f:149", "value": { "x": -PAN, "y": 0 } } ] }),
    );
    cli.exec(
        "audio.set",
        json!({ "item": music, "set": { "kind": "fade", "in": "0.5s", "out": "1s" } }),
    );
    cli.exec(
        "audio.set",
        json!({ "item": music, "set": { "kind": "volume", "db": -6 } }),
    );
    json!({
        "timeline": cli.query("timeline.get", json!({ "sequence": sequence, "depth": 2 })),
        "items": [
            cli.query("item.get", json!({ "item": video })),
            cli.query("item.get", json!({ "item": music })),
        ],
    })
}
