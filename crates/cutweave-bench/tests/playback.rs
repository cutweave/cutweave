// SPDX-License-Identifier: GPL-3.0-or-later
//! The playback benchmarks (WP-2J.03) at smoke scale: each of `playback`, `scrub`, `sync` and
//! `export` runs end to end on the full engine with tiny synthetic media and the software
//! renderer, and writes a result in the shared format. The numbers mean nothing here; what is
//! checked is that the probes work, so a change that breaks them fails `just check-affected`.
//! The arithmetic and the self-tests have their own unit tests next to the code.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use cutweave_bench::playback;
use cutweave_bench::result::BenchResult;
use cutweave_bench::workspace_root;

fn smoke(command: &str, extra: &[&str]) -> BenchResult {
    let out: PathBuf = workspace_root()
        .join("target")
        .join("tmp")
        .join("bench-scratch")
        .join("playback-smoke-results")
        .join(format!("{command}.json"));
    let mut args: Vec<String> = ["--smoke", "--runs", "1", "--out"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    args.push(out.to_string_lossy().into_owned());
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    let (report, _passed) = playback::command(&workspace_root(), command, &args)
        .unwrap_or_else(|e| panic!("`{command}` failed: {e}"));
    println!("{report}");
    let text = std::fs::read_to_string(&out).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn has(result: &BenchResult, id: &str) -> bool {
    result.metrics.iter().any(|m| m.id == id)
}

#[test]
fn the_playback_probe_counts_frames_and_reports_the_budget_row() {
    let r = smoke("playback", &["--secs", "3"]);
    assert!(has(&r, "playback_1080p60_dropped_frames"));
    assert!(has(&r, "playback_1080p60_delivered_frames"));
    let delivered = r
        .metrics
        .iter()
        .find(|m| m.id == "playback_1080p60_delivered_frames")
        .unwrap();
    assert!(
        delivered.value > 30.0,
        "a few seconds of 30 fps: {delivered:?}"
    );
    assert_eq!(r.suite.as_deref(), Some("playback"));
}

#[test]
fn the_nested_scene_plays_a_three_level_compound() {
    let r = smoke("playback", &["--scene", "nested3", "--secs", "3"]);
    assert!(has(&r, "playback_nested3_1080p30_dropped_frames"));
    assert!(!has(&r, "playback_1080p60_dropped_frames"));
}

#[test]
fn the_scrub_probe_times_both_cases() {
    let r = smoke("scrub", &["--seeks", "6"]);
    for id in ["scrub_proxy_p95_ms", "scrub_4k_longgop_p95_ms"] {
        let m = r.metrics.iter().find(|m| m.id == id).unwrap();
        assert!(m.value > 0.0 && m.value < 10_000.0, "{m:?}");
        assert_eq!(m.samples, 6);
    }
}

#[test]
fn the_sync_probe_runs_its_self_test_and_reports_an_offset() {
    let r = smoke("sync", &[]);
    let err = r
        .metrics
        .iter()
        .find(|m| m.id == "av_sync_selftest_error_ms")
        .unwrap();
    assert!(err.value <= 5.0, "{err:?}");
    assert!(has(&r, "av_sync_offset_ms"));
    assert!(has(&r, "av_sync_median_offset_ms"));
}

#[test]
fn the_export_probe_runs_up_to_the_encoder() {
    // The fake backend of a smoke run has no encoder: the probe says so and reports no speed.
    // With FFmpeg, `cutweave-bench export` is the real thing.
    let (report, _) = playback::command(
        &workspace_root(),
        "export",
        &[
            "--smoke".to_owned(),
            "--runs".to_owned(),
            "1".to_owned(),
            "--out".to_owned(),
            {
                workspace_root()
                    .join("target/tmp/bench-scratch/playback-smoke-results/export.json")
                    .to_string_lossy()
                    .into_owned()
            },
        ],
    )
    .unwrap();
    assert!(report.contains("nothing was exported"), "{report}");
}
