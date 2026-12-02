// SPDX-License-Identifier: GPL-3.0-or-later
//! What a run leaves for the three-OS CI job to upload (#356, `.github/workflows/three-os.yml`):
//! text and JSON only, never media. With `CUTWEAVE_AGENT_E2E_OUT` set, the folder gets
//!
//! - `transcript.md` and `bytes.json`: the transcript and the byte records, as
//!   `docs/examples/agent-session-p2*.{md,json}` are generated;
//! - `run.json`: the OS, `CUTWEAVE_GPU`, and per script the calls against the budget, the bytes
//!   of `tools/list` and of the results, the adapter that rendered, each frame's signature with
//!   its golden and the distance, and the export's `ffprobe` summary, size and fingerprint;
//! - `summary.md`: the same in a table, for the job summary.
//!
//! The fingerprint (FNV-1a, 64 bits) shows whether two runs exported the same bytes; it is not
//! a security hash. Which of these may be compared across operating systems is in the README.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::golden::{Signature, TOLERANCE};
use crate::{Outcome, transcript};

/// One script's results for the record.
pub struct Session<'a> {
    pub title: &'a str,
    pub outcome: &'a Outcome,
    pub budget: usize,
    /// Its golden fixture, read from `tests/fixtures`.
    pub golden: Value,
}

/// `CUTWEAVE_AGENT_E2E_OUT`, a relative path taken from the checkout's root; `None` when unset.
pub fn dir() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("CUTWEAVE_AGENT_E2E_OUT")?);
    Some(if dir.is_absolute() {
        dir
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join(dir)
    })
}

/// FNV-1a, 64 bits, as 16 hex digits.
pub fn fingerprint(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn frames(o: &Outcome, golden: &Value) -> Vec<Value> {
    o.frames
        .iter()
        .map(|(label, sig)| {
            json!({
                "label": label,
                "size": [sig.width, sig.height],
                "luma": sig.cells,
                "golden_luma": Signature::golden_cells(&golden[label]),
                "distance": sig.distance(&golden[label]),
                "tolerance": TOLERANCE,
            })
        })
        .collect()
}

fn export(o: &Outcome) -> Value {
    let bytes = std::fs::read(&o.export).unwrap_or_default();
    json!({
        "bytes": bytes.len(),
        "fnv1a64": fingerprint(&bytes),
        "duration": o.probe["format"]["duration"],
        "streams": o.probe["streams"].as_array().map(|streams| streams.iter().map(|s| json!({
            "codec": s["codec_name"], "width": s["width"], "height": s["height"],
            "r_frame_rate": s["r_frame_rate"], "nb_frames": s["nb_frames"],
            "duration": s["duration"],
        })).collect::<Vec<_>>()),
    })
}

/// Writes the evidence of `sessions` into `dir`.
pub fn write(dir: &Path, sessions: &[Session<'_>]) {
    std::fs::create_dir_all(dir).unwrap();
    let pairs: Vec<(&str, &Outcome)> = sessions.iter().map(|s| (s.title, s.outcome)).collect();
    std::fs::write(dir.join("transcript.md"), transcript::markdown(&pairs)).unwrap();
    let bytes = transcript::byte_records(&pairs);
    std::fs::write(
        dir.join("bytes.json"),
        format!("{}\n", serde_json::to_string_pretty(&bytes).unwrap()),
    )
    .unwrap();

    let mut run = serde_json::Map::new();
    run.insert("os".into(), json!(std::env::consts::OS));
    run.insert("arch".into(), json!(std::env::consts::ARCH));
    run.insert(
        "cutweave_gpu".into(),
        json!(std::env::var("CUTWEAVE_GPU").ok()),
    );
    let transport = crate::agent::Transport::from_env().name();
    run.insert("transport".into(), json!(transport));
    let mut summary = format!(
        "### Scripted agents ({}, {}, {transport})\n\n\
         | script | calls (budget) | tools/list bytes | result bytes | adapter | worst frame distance (limit {TOLERANCE}) | export | export bytes | fingerprint |\n\
         |---|---|---|---|---|---|---|---|---|\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    for s in sessions {
        let o = s.outcome;
        let frames = frames(o, &s.golden);
        let export = export(o);
        let worst = frames
            .iter()
            .filter_map(|f| f["distance"].as_i64())
            .max()
            .map_or_else(|| "n/a".to_owned(), |d| d.to_string());
        let adapter = if o.adapter.is_object() {
            format!(
                "{} ({}, {})",
                o.adapter["name"].as_str().unwrap_or("?"),
                o.adapter["backend"].as_str().unwrap_or("?"),
                o.adapter["device_type"].as_str().unwrap_or("?")
            )
        } else {
            "CPU reference renderer".to_owned()
        };
        let video = export["streams"]
            .as_array()
            .and_then(|a| a.iter().find(|s| s["width"].is_number()))
            .map_or_else(String::new, |v| {
                format!(
                    "{}x{} {}",
                    v["width"],
                    v["height"],
                    v["codec"].as_str().unwrap_or("?")
                )
            });
        summary.push_str(&format!(
            "| {} | {} ({}) | {} | {} | {adapter} | {worst} | {video}, {} s | {} | `{}` |\n",
            s.title,
            o.calls.len(),
            s.budget,
            o.tools_list_bytes,
            o.calls.iter().map(|c| c.result_bytes).sum::<usize>(),
            export["duration"].as_str().unwrap_or("?"),
            export["bytes"],
            export["fnv1a64"].as_str().unwrap_or("?"),
        ));
        run.insert(
            s.title.to_owned(),
            json!({
                "calls": o.calls.len(),
                "budget": s.budget,
                "tools_list_bytes": o.tools_list_bytes,
                "tools_listed": o.tools_listed,
                "result_bytes_total": o.calls.iter().map(|c| c.result_bytes).sum::<usize>(),
                "image_bytes_total": o.calls.iter().map(|c| c.image_bytes).sum::<usize>(),
                "waits_while_running": o.calls.iter().filter(|c| c.still_running).count(),
                "adapter": o.adapter,
                "frames": frames,
                "export": export,
            }),
        );
    }
    std::fs::write(
        dir.join("run.json"),
        format!("{}\n", serde_json::to_string_pretty(&run).unwrap()),
    )
    .unwrap();
    std::fs::write(dir.join("summary.md"), summary).unwrap();
}

#[test]
fn the_fingerprint_is_fnv1a_64() {
    // The published FNV-1a test vectors.
    assert_eq!(fingerprint(b""), "cbf29ce484222325");
    assert_eq!(fingerprint(b"a"), "af63dc4c8601ec8c");
    assert_eq!(fingerprint(b"foobar"), "85944171f73967e8");
}
