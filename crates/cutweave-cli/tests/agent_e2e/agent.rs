// SPDX-License-Identifier: GPL-3.0-or-later
//! The scripted agent's client: `cutweave mcp` over stdio, one rmcp client, and a recording of
//! every call (its arguments, the text the server answered with and the bytes of the whole result)
//! so the run can be written down as a transcript and its cost tracked.
//!
//! [`Transport`] says which engine `cutweave mcp` reaches: its own headless one (CI), or a GUI
//! engine it attaches to, started here the way the desktop app starts it (the attach run).
//!
//! The agent has exactly one door: [`Agent::call`] is `tools/call`, and `tools/list` is read once
//! at the start. Nothing here reads the document, the engine's files or its internal APIs. The
//! test itself asks one read-only question the agent does not ([`Agent::observe`]: which adapter
//! rendered), through the same door and outside the recording.

use std::path::Path;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine as _;
use cutweave_api::Token;
use rmcp::RoleClient;
use rmcp::{
    ClientHandler, ServiceExt as _,
    model::{CallToolRequestParams, ClientConfig, ContentBlock, ProtocolVersion},
    service::RunningService,
};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};

const BIN: &str = env!("CARGO_BIN_EXE_cutweave");

/// Flicks per second.
pub const SEC: i64 = 705_600_000;

/// How the agent reaches the engine (`CUTWEAVE_AGENT_E2E_TRANSPORT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// `cutweave mcp --headless`: a one-shot engine inside the MCP process. The default; CI.
    Headless,
    /// `attach`: a GUI-mode engine (`cutweave engine` with its UI credential on stdin, as the
    /// desktop app starts it, here with seeded ids and no sound), and `cutweave mcp --attach`
    /// to it through its run-file: the agent edits the document an editor would show (#356's
    /// attach run, `just agent-e2e-attach`).
    Attach,
}

impl Transport {
    /// From `CUTWEAVE_AGENT_E2E_TRANSPORT` (`headless`, the default, or `attach`).
    pub fn from_env() -> Transport {
        match std::env::var("CUTWEAVE_AGENT_E2E_TRANSPORT").as_deref() {
            Ok("attach") => Transport::Attach,
            Ok("" | "headless") | Err(_) => Transport::Headless,
            Ok(other) => panic!("CUTWEAVE_AGENT_E2E_TRANSPORT={other}: use headless or attach"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Transport::Headless => "headless",
            Transport::Attach => "attach",
        }
    }
}

/// The GUI engine of an attach run; its stdin is the handshake pipe, and closing it stops it.
struct GuiEngine {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
}

impl GuiEngine {
    /// Starts `cutweave engine` in GUI mode on `work` with seeded ids, sends a fresh UI
    /// credential and waits for its ready line.
    async fn start(seed: u32, work: &Path, cache: &Path, run_dir: &Path) -> GuiEngine {
        let mut child = tokio::process::Command::new(BIN)
            .args([
                "engine",
                "--port",
                "0",
                "--no-log",
                "--i-know-this-is-a-test",
            ])
            .args(["--deterministic-ids", &seed.to_string()])
            .arg("--run-dir")
            .arg(run_dir)
            .arg("--allow-root")
            .arg(work)
            .arg("--cache-dir")
            .arg(cache)
            // A test engine is silent: no output device is opened.
            .env("CUTWEAVE_AUDIO", "null")
            .env_remove("CUTWEAVE_DETERMINISTIC_IDS")
            .env_remove("CUTWEAVE_DEV_STUB_MEDIA")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn cutweave engine");
        let mut stdin = child.stdin.take().unwrap();
        let token = Token::generate().expect("a UI credential");
        stdin
            .write_all(format!("{}\n", token.expose()).as_bytes())
            .await
            .expect("send the UI credential");
        stdin.flush().await.unwrap();
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        loop {
            let line = tokio::time::timeout(Duration::from_secs(60), lines.next_line())
                .await
                .expect("the GUI engine is ready within 60 s")
                .expect("read the engine's stdout")
                .expect("the GUI engine said ready before closing its stdout");
            let event: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            match event["event"].as_str() {
                Some("ready") => break,
                Some("error") => panic!("the GUI engine did not start: {line}"),
                _ => {}
            }
        }
        // The engine writes nothing more that matters; keep its stdout drained.
        tokio::spawn(async move { while let Ok(Some(_)) = lines.next_line().await {} });
        GuiEngine { child, stdin }
    }

    /// Closes the handshake pipe (the engine's signal to stop) and returns its exit code.
    async fn stop(self) -> Option<i32> {
        let GuiEngine { mut child, stdin } = self;
        drop(stdin);
        tokio::time::timeout(Duration::from_secs(60), child.wait())
            .await
            .expect("the GUI engine stops when its stdin closes")
            .expect("wait")
            .code()
    }
}

/// What a tool call cost and said.
#[derive(Clone, Debug)]
pub struct Call {
    pub tool: String,
    pub args: Value,
    /// The first line of the result's text block (the human summary), working folder scrubbed.
    pub summary: String,
    /// Bytes of the whole `tools/call` result as serialized JSON (images included).
    pub result_bytes: usize,
    /// Bytes of the result's image blocks, decoded (0 when none).
    pub image_bytes: usize,
    pub is_error: bool,
    /// A wait (`job_wait`, `job.wait_all`) that returned while its job was still running, so
    /// the script waited again. How many there are is the machine's speed (each wait lasts at
    /// most 60 s): they count toward the budget but are left out of the transcript and of the
    /// run-to-run comparison.
    pub still_running: bool,
}

#[derive(Clone)]
struct Client;

impl ClientHandler for Client {
    fn get_info(&self) -> ClientConfig {
        ClientConfig::default().with_protocol_version(ProtocolVersion::V_2025_11_25)
    }
}

/// The result of one call.
pub struct Reply {
    pub structured: Value,
    /// Decoded image blocks (JPEG or PNG bytes).
    pub images: Vec<Vec<u8>>,
}

pub struct Agent {
    service: RunningService<RoleClient, Client>,
    child: Option<(tokio::process::Child, tokio::task::JoinHandle<String>)>,
    /// The engine `cutweave mcp` attached to (attach transport only).
    gui: Option<GuiEngine>,
    calls: Mutex<Vec<Call>>,
    /// The working folder, as the recordings must not show it.
    work: String,
    pub tools_list_bytes: usize,
    pub tools_listed: Vec<String>,
}

impl Agent {
    /// Spawns `cutweave mcp` over [`Transport::from_env`]: headless, `--deterministic-ids <seed>`
    /// allowed to read and write `work`, caching in `cache`; or attached to a GUI engine started
    /// with the same seed, folder and cache.
    pub async fn start(seed: u32, work: &Path, cache: &Path) -> Agent {
        let mut command = tokio::process::Command::new(BIN);
        let gui = match Transport::from_env() {
            Transport::Headless => {
                command
                    .args(["mcp", "--headless", "--no-log"])
                    .args(["--deterministic-ids", &seed.to_string()])
                    .args(["--allow-root", work.to_str().unwrap()])
                    .args(["--cache-dir", cache.to_str().unwrap()]);
                None
            }
            Transport::Attach => {
                let run_dir = work.join("run");
                std::fs::create_dir_all(&run_dir).unwrap();
                let gui = GuiEngine::start(seed, work, cache, &run_dir).await;
                command
                    .args(["mcp", "--attach", "--run-dir"])
                    .arg(&run_dir)
                    .args(["--pid", &gui.child.id().unwrap().to_string()]);
                Some(gui)
            }
        };
        let mut child = command
            .env_remove("CUTWEAVE_DETERMINISTIC_IDS")
            .env_remove("CUTWEAVE_DEV_STUB_MEDIA")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn cutweave mcp");
        let stdout = child.stdout.take().unwrap();
        let stdin = child.stdin.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let stderr = tokio::spawn(async move {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text).await;
            text
        });
        let service = Client.serve((stdout, stdin)).await.expect("initialize");
        let listed = service.list_tools(None).await.expect("tools/list");
        let tools_list_bytes = serde_json::to_vec(&listed).unwrap().len();
        let tools_listed = listed.tools.iter().map(|t| t.name.to_string()).collect();
        Agent {
            service,
            child: Some((child, stderr)),
            gui,
            calls: Mutex::new(Vec::new()),
            work: work.to_string_lossy().replace('\\', "/"),
            tools_list_bytes,
            tools_listed,
        }
    }

    fn scrub(&self, text: &str) -> String {
        text.replace('\\', "/").replace(&self.work, "<work>")
    }

    /// `tools/call`; a tool error is a panic that shows the server's answer. Returns the
    /// structured content.
    pub async fn call(&self, tool: &str, args: Value) -> Value {
        self.call_full(tool, args).await.structured
    }

    pub async fn call_full(&self, tool: &str, args: Value) -> Reply {
        let (reply, is_error) = self.raw(tool, args).await;
        assert!(!is_error, "{tool} failed: {}", reply.structured);
        reply
    }

    async fn raw(&self, tool: &str, args: Value) -> (Reply, bool) {
        let Value::Object(map) = args.clone() else {
            panic!("arguments must be an object")
        };
        let result = self
            .service
            .call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(map))
            .await
            .unwrap_or_else(|e| panic!("{tool}: {e}"));
        let mut summary = None;
        let mut images = Vec::new();
        for block in &result.content {
            match block {
                ContentBlock::Text(t) if summary.is_none() => summary = Some(t.text.clone()),
                ContentBlock::Image(i) => images.push(
                    base64::engine::general_purpose::STANDARD
                        .decode(i.data.as_bytes())
                        .expect("image base64"),
                ),
                _ => {}
            }
        }
        let summary = summary.unwrap_or_default();
        let is_error = result.is_error == Some(true);
        let structured = result.structured_content.clone().unwrap_or(Value::Null);
        self.calls.lock().unwrap().push(Call {
            tool: tool.to_owned(),
            args: scrub_value(&args, &self.work),
            summary: self.scrub(summary.lines().next().unwrap_or("")),
            result_bytes: serde_json::to_vec(&result).unwrap().len(),
            image_bytes: images.iter().map(Vec::len).sum(),
            is_error,
            still_running: false,
        });
        (Reply { structured, images }, is_error)
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// The test's own look at the engine, not the agent's: a read-only `cutweave_query` that is
    /// left out of the recording, so it is not in the transcript, the byte records or the call
    /// budget. Used once, after the script's last recorded call, to name the adapter that
    /// rendered the frames (`media.capabilities`).
    pub async fn observe(&self, name: &str, args: Value) -> Value {
        let Value::Object(map) = json!({ "name": name, "args": args }) else {
            unreachable!()
        };
        let result = self
            .service
            .call_tool(CallToolRequestParams::new("cutweave_query").with_arguments(map))
            .await
            .unwrap_or_else(|e| panic!("cutweave_query {name}: {e}"));
        assert_ne!(
            result.is_error,
            Some(true),
            "cutweave_query {name}: {result:?}"
        );
        result.structured_content.unwrap_or(Value::Null)
    }

    /// Marks the last call as a wait that returned with its job still running.
    fn waits_again(&self) {
        if let Some(last) = self.calls.lock().unwrap().last_mut() {
            last.still_running = true;
        }
    }

    /// Waits for a background job to end; each `job_wait` is a call (at most 60 s).
    pub async fn wait_job(&self, job: &Value, limit: Duration) -> Value {
        let deadline = Instant::now() + limit;
        loop {
            let state = self
                .call("job_wait", json!({ "job_id": job, "timeout_ms": 60_000 }))
                .await;
            let running = matches!(state["state"].as_str(), Some("queued" | "running"));
            if !running || Instant::now() >= deadline {
                return state;
            }
            self.waits_again();
        }
    }

    /// Waits for all of `jobs` with `job.wait_all` (ADR-0056, through `cutweave_query`): one
    /// call for everything an import queued, again while some are pending (at most 60 s each).
    pub async fn wait_all(&self, jobs: &Value, limit: Duration) -> Value {
        let deadline = Instant::now() + limit;
        loop {
            let out = self
                .query(
                    "job.wait_all",
                    json!({ "job_ids": jobs, "timeout_ms": 60_000 }),
                )
                .await
                .structured;
            if out["all_done"] == true || Instant::now() >= deadline {
                return out;
            }
            self.waits_again();
        }
    }

    /// `cutweave_execute` with steps `[(cmd, args)]`; returns each step's output.
    pub async fn execute(&self, steps: &[(&str, Value)]) -> Vec<Value> {
        let steps: Vec<Value> = steps
            .iter()
            .map(|(cmd, args)| json!({ "cmd": cmd, "args": args }))
            .collect();
        let out = self
            .call("cutweave_execute", json!({ "steps": steps }))
            .await;
        out["steps"]
            .as_array()
            .unwrap_or_else(|| panic!("no steps: {out}"))
            .iter()
            .map(|s| s["output"].clone())
            .collect()
    }

    /// `cutweave_query`.
    pub async fn query(&self, name: &str, args: Value) -> Reply {
        self.call_full("cutweave_query", json!({ "name": name, "args": args }))
            .await
    }

    /// Closes the session; returns the child's exit code and stderr. An attached GUI engine is
    /// stopped afterwards and must exit cleanly too.
    pub async fn close(self) -> (Option<i32>, String) {
        let Agent {
            service,
            child,
            gui,
            ..
        } = self;
        let _ = service.cancel().await;
        let (mut child, stderr) = child.unwrap();
        let status = tokio::time::timeout(Duration::from_secs(30), child.wait())
            .await
            .expect("cutweave mcp exits when its stdin closes")
            .expect("wait");
        let stderr = stderr.await.unwrap_or_default();
        if let Some(gui) = gui {
            let code = gui.stop().await;
            assert_eq!(code, Some(0), "the GUI engine's exit code");
        }
        (status.code(), stderr)
    }
}

/// Replaces the working folder in every string of `value`.
fn scrub_value(value: &Value, work: &str) -> Value {
    match value {
        Value::String(s) => Value::String(s.replace('\\', "/").replace(work, "<work>")),
        Value::Array(a) => Value::Array(a.iter().map(|v| scrub_value(v, work)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), scrub_value(v, work)))
                .collect(),
        ),
        other => other.clone(),
    }
}
