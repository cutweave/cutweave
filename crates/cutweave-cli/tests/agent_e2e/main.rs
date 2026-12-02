// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::too_many_lines,
    clippy::panic,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::format_push_string,
    clippy::implicit_hasher,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::similar_names,
    missing_docs
)]
//! WP-2I.06: two scripted agents that edit end to end through Cutweave's MCP surface, with no
//! screenshots, no UI and no side door (arch §14, ADR-0009, ADR-0040).
//!
//! A deterministic client (no LLM) drives `cutweave mcp --headless --deterministic-ids <seed>`
//! over stdio on the full engine, with FFmpeg, from the repo's local media corpus (never the
//! network). It calls tools only; the document is read back with `timeline_get` and
//! `cutweave_query`.
//!
//! | script | what it does |
//! |---|---|
//! | [`youtube`] | rough cut of the Sintel trailer, B-roll insert, loudness normalize, 1080p export |
//! | [`short`] | new 9:16 sequence, manual reframe with keyframes, music with fades, Shorts export |
//!
//! Each script checkpoints before a risky step and proves `edit_restore` brings the timeline back
//! exactly, asserts its state with `timeline_get` and `cutweave_query`, looks at the result with
//! `render_contact_sheet` byte counts and a rendered-frame golden compare ([`golden`]), exports and
//! checks the file with `ffprobe`.
//!
//! The generated transcript and the byte records are written by
//! `CUTWEAVE_UPDATE_FIXTURES=1 cargo test -p cutweave-cli --features ffmpeg --test agent_e2e`
//! to `docs/examples/agent-session-p2.md` and `docs/examples/agent-session-p2-bytes.json`, next to
//! the fixtures in `tests/fixtures/agent_e2e_*.json`.
//!
//! Needs `cutweave` built with `--features ffmpeg`, the FFmpeg bundle on the path
//! (`. scripts/ffmpeg/env.sh`) and the corpus (`CUTWEAVE_CORPUS_DIR`, else `testdata/corpus`).
//! Without them the tests say why and pass, unless `CUTWEAVE_AGENT_E2E_REQUIRED=1` (CI): then
//! they are required.
//!
//! WP-2I.06b: the same tests run on three operating systems (`.github/workflows/three-os.yml`,
//! with [`evidence`] for the upload) and over the attach transport against a GUI engine
//! ([`agent::Transport`]). What is compared exactly, what with tolerance and what only within
//! one machine is written down in this folder's README.

mod agent;
mod cli;
mod evidence;
mod golden;
mod short;
mod transcript;
mod youtube;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

pub use golden::frame_signature;

/// What a finished script leaves for the tests.
pub struct Outcome {
    /// The calls, in order.
    pub calls: Vec<agent::Call>,
    pub tools_list_bytes: usize,
    pub tools_listed: Vec<String>,
    /// The final `timeline_get` (depth 2) with ids replaced by their order of appearance.
    pub timeline: Value,
    /// The same, as the server sent it (ids from the seeded generator).
    pub raw_timeline: Value,
    /// What the CLI script of the same edit is compared with: `{timeline, items}`, the timeline
    /// and `item.get` of the clips the script set properties on, ids as sent.
    pub parity: Value,
    /// Rendered frames the script saw: `(label, signature)`.
    pub frames: Vec<(String, golden::Signature)>,
    /// The same frames as the engine sent them (JPEG), for the perturbed-frame check.
    pub jpegs: Vec<(String, Vec<u8>)>,
    /// `media.capabilities`'s `gpu` after the script: the adapter that rendered its frames and
    /// its export (`{name, backend, device_type, software}`); null when the engine rendered on
    /// the CPU reference renderer.
    pub adapter: Value,
    /// The exported file and what `ffprobe` says about it.
    pub export: PathBuf,
    pub probe: Value,
}

/// The machine's media: corpus, `ffprobe`, FFmpeg in the binary.
pub struct Env {
    corpus: PathBuf,
    pub ffprobe: PathBuf,
}

impl Env {
    /// `None` (with the reason printed) when the machine cannot run the scripts; a failure when
    /// `CUTWEAVE_AGENT_E2E_REQUIRED` is set.
    pub fn detect() -> Option<Env> {
        let required = std::env::var_os("CUTWEAVE_AGENT_E2E_REQUIRED").is_some();
        let skip = |why: &str| {
            assert!(!required, "the agent e2e cannot run: {why}");
            eprintln!("skipping the agent e2e: {why}");
            None
        };
        if !cfg!(feature = "ffmpeg") {
            return skip("cutweave is built without `--features ffmpeg`");
        }
        let Some(corpus) = corpus_dir() else {
            return skip("no corpus (cargo xtask fetch-corpus --tier small)");
        };
        let needed = [youtube::A_ROLL, youtube::B_ROLL[0], youtube::B_ROLL[1]]
            .into_iter()
            .chain(short::FILES);
        if let Some(missing) = needed.into_iter().find(|f| !corpus.join(f).is_file()) {
            return skip(&format!("{missing} is not in {}", corpus.display()));
        }
        let Some(ffprobe) = ffprobe() else {
            return skip("no ffprobe (FFMPEG_DIR or the path)");
        };
        Some(Env { corpus, ffprobe })
    }

    /// Copies a corpus file into `dir` (the engine only reads from folders it was allowed).
    pub fn stage(&self, name: &str, dir: &Path) -> PathBuf {
        let target = dir.join(name);
        std::fs::copy(self.corpus.join(name), &target).unwrap();
        target
    }

    /// `ffprobe -show_format -show_streams` of `file`, as JSON.
    pub fn probe(&self, file: &Path) -> Value {
        let out = std::process::Command::new(&self.ffprobe)
            .args([
                "-v",
                "error",
                "-show_format",
                "-show_streams",
                "-of",
                "json",
            ])
            .arg(file)
            .output()
            .expect("run ffprobe");
        assert!(
            out.status.success(),
            "ffprobe refused {}: {}",
            file.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("ffprobe JSON")
    }
}

/// `CUTWEAVE_CORPUS_DIR`, else `testdata/corpus` of this checkout, else that of the main
/// checkout when this is a git worktree (the corpus is not committed).
fn corpus_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("CUTWEAVE_CORPUS_DIR") {
        let dir = PathBuf::from(dir);
        return dir.is_dir().then_some(dir);
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2)?;
    let local = root.join("testdata").join("corpus");
    if local.is_dir() {
        return Some(local);
    }
    let gitdir = std::fs::read_to_string(root.join(".git")).ok()?;
    let gitdir = PathBuf::from(gitdir.strip_prefix("gitdir:")?.trim());
    let dir = gitdir
        .parent()?
        .parent()?
        .parent()?
        .join("testdata")
        .join("corpus");
    dir.is_dir().then_some(dir)
}

/// `ffprobe` of the FFmpeg bundle (`FFMPEG_DIR/bin`) or the path, if it runs.
fn ffprobe() -> Option<PathBuf> {
    let exe = format!("ffprobe{}", std::env::consts::EXE_SUFFIX);
    let candidate = std::env::var_os("FFMPEG_DIR")
        .map(|d| PathBuf::from(d).join("bin").join(&exe))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(&exe));
    std::process::Command::new(&candidate)
        .arg("-version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|_| candidate)
}

pub fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

/// `docs/examples/<name>` of this checkout.
pub fn example_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("docs")
        .join("examples")
        .join(name)
}

/// `CUTWEAVE_UPDATE_FIXTURES`: rewrite the fixtures, goldens and `docs/examples`. Only a headless
/// run may: the attach transport is compared with what the headless one recorded.
pub fn updating() -> bool {
    let update = std::env::var_os("CUTWEAVE_UPDATE_FIXTURES").is_some();
    assert!(
        !update || agent::Transport::from_env() == agent::Transport::Headless,
        "CUTWEAVE_UPDATE_FIXTURES is for the headless transport: the fixtures, the goldens and \
         docs/examples are what an attach run is compared with"
    );
    update
}

/// `value` with every untrusted-text label of the MCP layer (`{"untrusted": true, "text": s}`,
/// #347) replaced by its text. The label is how MCP hands a free-form string to an agent, not part
/// of the document: comparisons with the CLI, which prints the engine's output unlabelled, read
/// through it.
pub fn plain(value: &Value) -> Value {
    match value {
        Value::Object(o) if is_untrusted(value) => o["text"].clone(),
        Value::Array(a) => Value::Array(a.iter().map(plain).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), plain(v))).collect()),
        _ => value.clone(),
    }
}

/// Whether `value` is the MCP layer's untrusted-text label.
fn is_untrusted(value: &Value) -> bool {
    value.as_object().is_some_and(|o| {
        o.len() == 2 && o.get("untrusted") == Some(&Value::Bool(true)) && o.contains_key("text")
    })
}

/// A free-form string of an MCP result (a name), through its untrusted label; `""` when `value`
/// is neither.
pub fn text(value: &Value) -> &str {
    let value = if is_untrusted(value) {
        &value["text"]
    } else {
        value
    };
    value.as_str().unwrap_or("")
}

/// Replaces every entity id (`itm_<32 hex>`, ...) with `<prefix>#<n>`, n in order of first
/// appearance, so a comparison does not depend on id generation.
pub fn normalize_ids(value: &Value, seen: &mut HashMap<String, String>) -> Value {
    match value {
        Value::String(s) => {
            let prefixes = ["med_", "seq_", "trk_", "itm_", "grp_"];
            let is_id = prefixes.iter().any(|p| {
                s.strip_prefix(p)
                    .is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            });
            if is_id {
                let n = seen.len();
                let short = seen
                    .entry(s.clone())
                    .or_insert_with(|| format!("{}#{n}", &s[..3]));
                Value::String(short.clone())
            } else {
                value.clone()
            }
        }
        Value::Array(a) => Value::Array(a.iter().map(|v| normalize_ids(v, seen)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), normalize_ids(v, seen)))
                .collect(),
        ),
        _ => value.clone(),
    }
}

/// Compares `value` with the JSON fixture `name` (written when updating fixtures).
pub fn assert_fixture(name: &str, value: &Value) {
    let path = fixture_path(name);
    if updating() {
        let pretty = serde_json::to_string_pretty(value).unwrap();
        std::fs::write(&path, format!("{pretty}\n")).unwrap();
    }
    let expected: Value = serde_json::from_slice(
        &std::fs::read(&path).expect("fixture (CUTWEAVE_UPDATE_FIXTURES=1 writes it)"),
    )
    .unwrap();
    assert_eq!(value, &expected, "differs from {}", path.display());
}

// ----- the runs -----------------------------------------------------------------------------

/// The deterministic-ids seed of every run.
const SEED: u32 = 42;

/// A finished script and the folder that holds its export.
struct Run {
    outcome: Outcome,
    _work: tempfile::TempDir,
}

static YOUTUBE: tokio::sync::OnceCell<Option<Run>> = tokio::sync::OnceCell::const_new();
static SHORT: tokio::sync::OnceCell<Option<Run>> = tokio::sync::OnceCell::const_new();

async fn run_youtube() -> Option<Run> {
    let env = Env::detect()?;
    let work = tempfile::tempdir().unwrap();
    let outcome = youtube::run(&env, work.path(), SEED).await;
    Some(Run {
        outcome,
        _work: work,
    })
}

async fn run_short() -> Option<Run> {
    let env = Env::detect()?;
    let work = tempfile::tempdir().unwrap();
    let outcome = short::run(&env, work.path(), SEED).await;
    Some(Run {
        outcome,
        _work: work,
    })
}

/// The ffprobe checks of an export: H.264 `width`x`height` at 30 fps, AAC sound, and a length
/// within one frame of `secs`.
fn check_export(probe: &Value, (width, height): (u64, u64), secs: f64) {
    let streams = probe["streams"].as_array().unwrap();
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .unwrap_or_else(|| panic!("no video stream: {probe}"));
    assert_eq!(video["codec_name"], "h264", "{probe}");
    assert_eq!(
        (video["width"].as_u64(), video["height"].as_u64()),
        (Some(width), Some(height)),
        "{probe}"
    );
    assert_eq!(video["r_frame_rate"], "30/1", "{probe}");
    let audio = streams
        .iter()
        .find(|s| s["codec_type"] == "audio")
        .unwrap_or_else(|| panic!("no audio stream: {probe}"));
    assert_eq!(audio["codec_name"], "aac", "{probe}");
    let duration: f64 = probe["format"]["duration"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(
        (duration - secs).abs() <= 1.0 / 30.0,
        "the file lasts {duration} s, the timeline {secs} s"
    );
}

/// The agent used listed tools and the generic ones only, within its call budget.
fn check_calls(outcome: &Outcome, budget: usize) {
    for call in &outcome.calls {
        assert!(
            outcome.tools_listed.contains(&call.tool),
            "{} is not a listed tool",
            call.tool
        );
        assert!(
            !call.is_error,
            "{}: the script made a failing call",
            call.tool
        );
    }
    // Every call counts, the waits that found their job still running too: those depend on the
    // machine's speed, and the message says how many there were.
    assert!(
        outcome.calls.len() <= budget,
        "{} tool calls ({} of them waits that found the job still running), the budget is {budget}",
        outcome.calls.len(),
        outcome.calls.iter().filter(|c| c.still_running).count()
    );
}

/// The golden fixture `name` (the frames' luma signatures by label).
fn read_golden(name: &str) -> Value {
    serde_json::from_slice(
        &std::fs::read(fixture_path(name)).expect("golden (CUTWEAVE_UPDATE_FIXTURES=1 writes it)"),
    )
    .unwrap()
}

/// What of `frames` the golden compare refuses: one line per frame that has another shape than
/// its golden or differs from it by more than [`golden::TOLERANCE`] in a cell. Empty: they pass.
fn golden_failures(golden: &Value, frames: &[(String, golden::Signature)]) -> Vec<String> {
    frames
        .iter()
        .filter_map(|(label, sig)| match sig.distance(&golden[label]) {
            None => Some(format!("frame `{label}` has another shape than its golden")),
            Some(d) if d > golden::TOLERANCE => Some(format!(
                "frame `{label}` differs from its golden by {d} of 255 (limit {})\n{:?}",
                golden::TOLERANCE,
                sig.cells
            )),
            Some(_) => None,
        })
        .collect()
}

/// The golden compare: each frame's luma signature against the fixture `name`.
fn assert_golden(name: &str, frames: &[(String, golden::Signature)]) {
    if updating() {
        let map: serde_json::Map<String, Value> = frames
            .iter()
            .map(|(label, sig)| (label.clone(), sig.to_json()))
            .collect();
        std::fs::write(
            fixture_path(name),
            format!("{}\n", serde_json::to_string_pretty(&map).unwrap()),
        )
        .unwrap();
    }
    let golden = read_golden(name);
    let failures = golden_failures(&golden, frames);
    assert!(failures.is_empty(), "{name}: {}", failures.join("\n"));
    assert_eq!(
        golden.as_object().unwrap().len(),
        frames.len(),
        "{name}: the frame set changed"
    );
}

/// With `CUTWEAVE_GPU_REQUIRED=1` (CI) the frames must come from a GPU adapter, a software one
/// included: an engine that could open none renders on the CPU reference renderer, and a run on
/// that other picture path fails here instead of passing unnoticed.
fn check_adapter(o: &Outcome) {
    if std::env::var("CUTWEAVE_GPU_REQUIRED").as_deref() == Ok("1") {
        assert!(
            o.adapter.is_object(),
            "the engine rendered on the CPU reference renderer: no GPU adapter opened \
             (CUTWEAVE_GPU={:?})",
            std::env::var("CUTWEAVE_GPU").ok()
        );
    }
}

#[tokio::test]
async fn youtube_edit_is_done_with_mcp_tools_only() {
    let Some(run) = YOUTUBE.get_or_init(run_youtube).await else {
        return;
    };
    let o = &run.outcome;
    check_calls(o, youtube::MAX_CALLS);
    check_adapter(o);
    assert_eq!(
        youtube::layout(&o.raw_timeline, "V1"),
        [(0.0, 12.0), (12.0, 12.0)]
    );
    assert_eq!(
        youtube::layout(&o.raw_timeline, "A1"),
        [(0.0, 12.0), (12.0, 12.0)]
    );
    assert_eq!(
        youtube::layout(&o.raw_timeline, "V2"),
        [(6.0, 4.0), (16.0, 3.0)]
    );
    assert_eq!(
        o.raw_timeline["duration"],
        youtube::LENGTH_SECS as i64 * agent::SEC
    );
    assert_fixture("agent_e2e_youtube_timeline.json", &o.timeline);
    assert_golden("agent_e2e_youtube_golden.json", &o.frames);
    check_export(&o.probe, (1920, 1080), youtube::LENGTH_SECS);
}

#[tokio::test]
async fn short_is_done_with_mcp_tools_only() {
    let Some(run) = SHORT.get_or_init(run_short).await else {
        return;
    };
    let o = &run.outcome;
    check_calls(o, short::MAX_CALLS);
    check_adapter(o);
    assert_eq!(o.raw_timeline["format"]["width"], 1080);
    assert_eq!(o.raw_timeline["format"]["height"], 1920);
    assert_eq!(
        youtube::layout(&o.raw_timeline, "V1"),
        [(0.0, short::LENGTH_SECS)]
    );
    assert_eq!(
        youtube::layout(&o.raw_timeline, "A1"),
        [(0.0, short::LENGTH_SECS)]
    );
    assert_fixture("agent_e2e_short_timeline.json", &o.timeline);
    assert_golden("agent_e2e_short_golden.json", &o.frames);
    check_export(&o.probe, (1080, 1920), short::LENGTH_SECS);
}

/// What of a run must be the same every time: everything but the waits that found their job
/// still running, whose number is the machine's speed.
fn stable(o: &Outcome) -> Value {
    json!({
        "calls": o.calls.iter().filter(|c| !c.still_running).map(|c| json!({
            "tool": c.tool, "args": c.args, "summary": c.summary,
            "result_bytes": c.result_bytes, "image_bytes": c.image_bytes,
        })).collect::<Vec<_>>(),
        "tools_list_bytes": o.tools_list_bytes,
        "timeline": o.raw_timeline,
        "frames": o.frames.iter().map(|(l, s)| (l.clone(), s.to_json()))
            .collect::<std::collections::BTreeMap<_, _>>(),
        "probe": {
            "streams": o.probe["streams"].as_array().unwrap().iter().map(|s| json!({
                "codec": s["codec_name"], "width": s["width"], "height": s["height"],
                "duration": s["duration"], "nb_frames": s["nb_frames"],
            })).collect::<Vec<_>>(),
            "duration": o.probe["format"]["duration"],
        },
    })
}

/// Same inputs, same project: each script is run a second time in a fresh engine and folder and
/// must leave the same timeline (ids included), the same calls, results, picture signatures and
/// export streams, and the same exported bytes, as the first run.
#[tokio::test]
async fn both_scripts_are_deterministic() {
    let (Some(a), Some(b)) = (
        YOUTUBE.get_or_init(run_youtube).await,
        SHORT.get_or_init(run_short).await,
    ) else {
        return;
    };
    let env = Env::detect().unwrap();
    let work = tempfile::tempdir().unwrap();
    let again = youtube::run(&env, work.path(), SEED).await;
    assert_eq!(
        stable(&a.outcome),
        stable(&again),
        "youtube: the second run differs"
    );
    assert!(
        std::fs::read(&a.outcome.export).unwrap() == std::fs::read(&again.export).unwrap(),
        "youtube: the exported files differ byte for byte"
    );
    let work = tempfile::tempdir().unwrap();
    let again = short::run(&env, work.path(), SEED).await;
    assert_eq!(
        stable(&b.outcome),
        stable(&again),
        "short: the second run differs"
    );
    assert!(
        std::fs::read(&b.outcome.export).unwrap() == std::fs::read(&again.export).unwrap(),
        "short: the exported files differ byte for byte"
    );
}

/// The CI run's evidence (#356; `.github/workflows/three-os.yml` uploads it): with
/// `CUTWEAVE_AGENT_E2E_OUT` set, [`evidence`] writes the transcript, the byte records, the
/// adapter, the frame distances and the export probes there. Nothing is asserted here: the other
/// tests do that, and the record is wanted most when one of them fails.
#[tokio::test]
async fn the_run_leaves_its_evidence() {
    let Some(dir) = evidence::dir() else {
        return;
    };
    let (Some(a), Some(b)) = (
        YOUTUBE.get_or_init(run_youtube).await,
        SHORT.get_or_init(run_short).await,
    ) else {
        return;
    };
    evidence::write(
        &dir,
        &[
            evidence::Session {
                title: "YouTube edit",
                outcome: &a.outcome,
                budget: youtube::MAX_CALLS,
                golden: read_golden("agent_e2e_youtube_golden.json"),
            },
            evidence::Session {
                title: "9:16 short",
                outcome: &b.outcome,
                budget: short::MAX_CALLS,
                golden: read_golden("agent_e2e_short_golden.json"),
            },
        ],
    );
}

/// The transcript without its "`tools/list` offered N tools" part: a GUI engine lists more tools
/// than a headless one (the README says which), so an attach run's transcript is compared with the
/// headless one call by call, without that count.
fn without_tool_count(text: &str) -> String {
    text.lines()
        .map(|line| {
            line.split_once(" `tools/list` offered ")
                .map_or(line, |(calls, _)| calls)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The generated transcript and the byte records (`docs/examples`). With
/// `CUTWEAVE_UPDATE_FIXTURES=1` they are written; otherwise the transcript must be what the
/// scripts did (the byte records change with the platform's encoders and are not compared). Over
/// the attach transport it is compared without the count of listed tools.
#[tokio::test]
async fn the_transcript_is_what_the_scripts_did() {
    let (Some(a), Some(b)) = (
        YOUTUBE.get_or_init(run_youtube).await,
        SHORT.get_or_init(run_short).await,
    ) else {
        return;
    };
    let sessions = [("YouTube edit", &a.outcome), ("9:16 short", &b.outcome)];
    let text = transcript::markdown(&sessions);
    let bytes = transcript::byte_records(&sessions);
    let (md_path, json_path) = (
        example_path("agent-session-p2.md"),
        example_path("agent-session-p2-bytes.json"),
    );
    if updating() {
        std::fs::create_dir_all(md_path.parent().unwrap()).unwrap();
        std::fs::write(&md_path, &text).unwrap();
        std::fs::write(
            &json_path,
            format!("{}\n", serde_json::to_string_pretty(&bytes).unwrap()),
        )
        .unwrap();
    }
    let on_disk = std::fs::read_to_string(&md_path)
        .expect("docs/examples/agent-session-p2.md (CUTWEAVE_UPDATE_FIXTURES=1 writes it)")
        .replace("\r\n", "\n");
    if agent::Transport::from_env() == agent::Transport::Attach {
        assert_eq!(
            without_tool_count(&on_disk),
            without_tool_count(&text),
            "the attach run's calls differ from the headless transcript"
        );
    } else {
        assert_eq!(on_disk, text, "the transcript is stale");
    }
    assert!(json_path.is_file(), "the byte records are missing");
}

/// The tolerance is not so wide that it hides a regression (#356): each frame this machine
/// rendered, with one signature cell moved [`golden::PERTURBATION`] levels away from its golden
/// and encoded again, fails the golden compare. The same frame encoded again unchanged moves no
/// cell by more than 2, so the failure is the perturbation's, not the round trip's.
#[tokio::test]
async fn a_perturbed_frame_fails_the_golden_compare() {
    let (Some(a), Some(b)) = (
        YOUTUBE.get_or_init(run_youtube).await,
        SHORT.get_or_init(run_short).await,
    ) else {
        return;
    };
    for (name, o) in [
        ("agent_e2e_youtube_golden.json", &a.outcome),
        ("agent_e2e_short_golden.json", &b.outcome),
    ] {
        let golden = read_golden(name);
        for (label, jpeg) in &o.jpegs {
            let original = frame_signature(jpeg);
            let round_trip = frame_signature(&golden::perturb(jpeg, 0, 0));
            let drift = original
                .cells
                .iter()
                .zip(&round_trip.cells)
                .map(|(&x, &y)| (i32::from(x) - i32::from(y)).abs())
                .max()
                .unwrap();
            assert!(
                drift <= 2,
                "{name} `{label}`: the JPEG round trip alone moves a cell by {drift}"
            );
            let want = golden::Signature::golden_cells(&golden[label]);
            // The first candidate cell whose pixels do not clip: it moves by the whole delta.
            let tried: Vec<(usize, i32, golden::Signature)> =
                golden::perturbations(&original, &want)
                    .into_iter()
                    .take(8)
                    .map(|(cell, delta)| {
                        (
                            cell,
                            delta,
                            frame_signature(&golden::perturb(jpeg, cell, delta)),
                        )
                    })
                    .collect();
            let shift = |cell: usize, moved: &golden::Signature| {
                i32::from(moved.cells[cell]) - i32::from(original.cells[cell])
            };
            let found = tried.iter().find(|(cell, delta, moved)| {
                let shift = shift(*cell, moved);
                shift.signum() == delta.signum() && shift.abs() >= delta.abs() - 2
            });
            let Some((cell, _, moved)) = found else {
                let seen: Vec<(usize, i32, i32)> = tried
                    .iter()
                    .map(|(cell, delta, moved)| (*cell, *delta, shift(*cell, moved)))
                    .collect();
                panic!(
                    "{name} `{label}`: no cell takes the perturbation; (cell, delta, moved): \
                     {seen:?}; cells {:?}",
                    original.cells
                );
            };
            let cell = *cell;
            let failures = golden_failures(&golden, &[(label.clone(), moved.clone())]);
            assert!(
                !failures.is_empty(),
                "{name} `{label}`: cell {cell} moved {} levels from {} to {} (golden {}) and the \
                 golden compare still passes it",
                golden::PERTURBATION,
                original.cells[cell],
                moved.cells[cell],
                want[cell]
            );
        }
    }
}

/// Parity: the same edits made with `cutweave exec` / `cutweave query` against a headless engine
/// leave the same timeline as the MCP run, ids aside (the timeline, and `item.get` of the clips
/// whose properties were set: the B-roll names; the reframe, the pan keys and the music fades).
/// MCP labels free-form strings as untrusted (#347) and the CLI does not; both sides are read
/// through the label ([`plain`]).
#[tokio::test]
async fn the_mcp_run_equals_the_cli_script_ignoring_ids() {
    let (Some(a), Some(b)) = (
        YOUTUBE.get_or_init(run_youtube).await,
        SHORT.get_or_init(run_short).await,
    ) else {
        return;
    };
    let env = Env::detect().unwrap();
    let work = tempfile::tempdir().unwrap();
    let by_cli = cli::youtube(&env, work.path());
    assert_eq!(
        normalize_ids(&plain(&a.outcome.parity), &mut HashMap::new()),
        normalize_ids(&plain(&by_cli), &mut HashMap::new()),
        "youtube: MCP and CLI differ"
    );
    let work = tempfile::tempdir().unwrap();
    let by_cli = cli::short(&env, work.path());
    assert_eq!(
        normalize_ids(&plain(&b.outcome.parity), &mut HashMap::new()),
        normalize_ids(&plain(&by_cli), &mut HashMap::new()),
        "short: MCP and CLI differ"
    );
}
