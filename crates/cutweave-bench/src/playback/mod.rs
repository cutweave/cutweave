// SPDX-License-Identifier: GPL-3.0-or-later
//! The playback benchmarks (WP-2J.03): `cutweave-bench playback|scrub|sync|export`, the §19
//! rows for dropped frames, scrub latency, A/V sync and export speed.
//!
//! They drive the full engine in this process (real decoders, the GPU, the transport and its
//! render loop, the null audio clock; see [`rig`]) through the commands a client sends, and
//! read the transport's counters directly. Every probe says in its module documentation what it
//! measures and what it leaves out, and every figure comes with the number of runs and samples
//! it is made of.
//!
//! | Command | Probe | Budget row it fills |
//! |---|---|---|
//! | `playback` | [`drops`]: 1080p60, 3 layers, 2 blend modes, animated caption, 60 s | `playback_1080p60_dropped_frames` |
//! | `playback --scene nested3` | the same count on a 3-level nest of compound clips, 1080p30, 30 s (WP-2B.04, #299) | `playback_nested3_1080p30_dropped_frames` |
//! | `scrub` | [`scrub`]: 200 random seeks, intra 1080p and 4K long-GOP | `scrub_proxy_p95_ms`, `scrub_4k_longgop_p95_ms` |
//! | `sync` | [`sync`]: flash and click against the audio clock, 60 ms self-test, `--soak` | `av_sync_offset_ms`, `av_sync_drift_frames` |
//! | `export` | [`export`]: 1080p H.264 export speed | `export_1080p_h264_realtime_x` |
//! | `pause` | [`pause`]: a pause's time to the stopped transport, the last frame and silence (issue #271) | none: a diagnostic |
//!
//! # Variance
//!
//! A benchmark on a shared machine is only as good as what it says about the machine. Each probe
//! repeats (`--runs`, a fresh engine each), reports the figure the budget names from **all** the
//! runs in the way its documentation says (the worst run for a count that must be zero, the
//! median of the runs for a latency), and keeps the per-run lines in its output. Before every
//! run a fixed piece of arithmetic is timed a dozen times ([`host_jitter`]); the ratio of the
//! slowest to the fastest is reported as `*_host_jitter_ratio`, and a value above 1.5 prints a
//! warning that the machine was busy and the figures of that run are not to be believed.
//!
//! # The result
//!
//! The same JSON as the engine suite (`bench/result.schema.json`), written to
//! `bench-results/{machine}/{date}.{command}.json`, so `cargo xtask bench-check` judges it
//! against `bench/budgets.toml` with no change. A metric over its budget is a **finding**: the
//! command prints the figure, exits non-zero, and writes `{date}.{command}.issue.md`, the text
//! of the tracking issue to file for it (see `bench/README.md`). Budgets are never changed by a
//! probe.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::BenchError;
use crate::result::{BenchResult, Budgets, Metric, Verdict, table, verdict};

pub mod count;
pub mod drops;
pub mod export;
pub mod pause;
pub mod rig;
pub mod scrub;
pub mod sim;
pub mod sync;

use rig::Setup;

/// Usage of the five commands.
pub const USAGE: &str = "usage: cutweave-bench <playback|scrub|sync|export|pause> [options]
  playback  1080p60, 3 video layers + 2 blend modes + an animated caption: dropped frames
            (--scene nested3: a 3-level compound nest at 1080p30)
  scrub     random seeks: time from the seek to the picture (intra 1080p and 4K long-GOP)
  sync      flash and click against the audio clock; detector self-test; --soak for drift
  export    1080p H.264 export speed as a multiple of the timeline's length
  pause     a diagnostic (issue #271): how long a pause takes to stop the transport, to deliver
            its last frame and to make the sound silent
  options:
    --smoke          tiny synthetic media and the software renderer: seconds, meaningless numbers
    --runs N         fresh engines to repeat the probe on (default 3; scrub 3, sync 3, export 3)
    --secs N         playback: seconds per run (60); sync: seconds per run (30); export: timeline
                     seconds (30)
    --seeks N        scrub: seeks per run (200)
    --soak MINUTES   sync: loop for this long and report drift (30 is the nightly)
    --case NAME      scrub: only the case whose id contains NAME (`proxy`, `4k`)
    --gop N          scrub: give the budget row's 4K file N-frame GOPs instead of 30: a
                     diagnostic of how the GOP length limits the scrub (issue #311); the figure
                     is then reported under a name of its own (scrub_4k_gop{N}_p95_ms)
    --quality SIZE   playback: render frames at full (default), half or quarter size: a diagnostic
                     of what limits playback; the figure is then reported under a name of its own.
                     pause: the size while playing, auto (default, the quality ladder), full, half
                     or quarter
    --scene NAME     playback: `layers` (default, the §19 scene) or `nested3` (a 3-level nest of
                     compound clips at 1080p30 for 30 s: WP-2B.04's criterion, issue #299)
    --pauses N       pause: pauses per run (20)
    --audio OUTPUT   pause: `null` (default) or `device`, the system's output device, whose
                     latency is then in the time to silence
    --out FILE       the result file (default bench-results/{machine}/{date}.{command}.json)
  Needs the FFmpeg bundle (`. scripts/ffmpeg/env.sh`, build with `--features ffmpeg`) except with
  --smoke. Run it through `python scripts/gpu-lock.py -- ...` on a shared machine. Set
  CUTWEAVE_BENCH_MACHINE to the reference machine id (ref-win-igpu, ref-mac-m1) to have the rows
  scoped to those machines judged.";

/// Parsed arguments of the five commands.
#[derive(Clone, Debug)]
pub struct Args {
    /// Smoke or real.
    pub setup: Setup,
    /// Fresh engines to repeat on.
    pub runs: usize,
    /// Seconds (see [`USAGE`]).
    pub secs: u32,
    /// Seeks per scrub run.
    pub seeks: usize,
    /// Soak minutes (0: none).
    pub soak_minutes: u32,
    /// `pause`: pauses per run.
    pub pauses: usize,
    /// What `playback` plays.
    pub scene: Scene,
    /// `scrub`: only the case whose id contains this (`intra`, `4k`).
    pub case: Option<String>,
    /// `scrub`: the budget row's 4K GOP in frames instead of 30 (a diagnostic, reported under
    /// its own name).
    pub gop: Option<u32>,
    /// `playback`: the size frames are rendered at while playing (`full`, `half`, `quarter`).
    /// Anything but `full` is a diagnostic of what limits playback, not the budget's figure.
    pub quality: String,
    /// Result file.
    pub out: Option<PathBuf>,
    /// The checkout.
    pub root: PathBuf,
}

impl Args {
    /// Parses `args` (after the command name) for `command`.
    pub fn parse(command: &str, root: &Path, args: &[String]) -> Result<Args, BenchError> {
        let mut out = Args {
            setup: Setup {
                smoke: false,
                device_audio: false,
            },
            runs: 3,
            secs: match command {
                "playback" => 60,
                _ => 30,
            },
            seeks: 200,
            soak_minutes: 0,
            pauses: 20,
            scene: Scene::Layers,
            case: None,
            gop: None,
            quality: if command == "pause" { "auto" } else { "full" }.into(),
            out: None,
            root: root.to_path_buf(),
        };
        let mut it = args.iter();
        while let Some(flag) = it.next() {
            let mut value = || {
                it.next()
                    .ok_or_else(|| BenchError::Spec(format!("{flag} needs a value")))
            };
            let number = |v: &String| {
                v.parse::<u32>()
                    .map_err(|_| BenchError::Spec(format!("{flag}: `{v}` is not a number")))
            };
            match flag.as_str() {
                "--smoke" => out.setup.smoke = true,
                "--runs" => out.runs = number(value()?)?.max(1) as usize,
                "--secs" => out.secs = number(value()?)?.max(1),
                "--seeks" => out.seeks = number(value()?)?.max(1) as usize,
                "--soak" => out.soak_minutes = number(value()?)?,
                "--pauses" => out.pauses = number(value()?)?.max(1) as usize,
                "--audio" => {
                    out.setup.device_audio = match value()?.as_str() {
                        "null" => false,
                        "device" => true,
                        other => {
                            return Err(BenchError::Spec(format!(
                                "--audio: `{other}` is not null or device"
                            )));
                        }
                    };
                }
                "--case" => out.case = Some(value()?.clone()),
                "--gop" => out.gop = Some(number(value()?)?.max(1)),
                "--quality" => {
                    out.quality = match value()?.as_str() {
                        q @ ("full" | "half" | "quarter") => q.to_owned(),
                        "auto" if command == "pause" => "auto".to_owned(),
                        other => {
                            return Err(BenchError::Spec(format!(
                                "--quality: `{other}` is not full, half or quarter"
                            )));
                        }
                    };
                }
                "--scene" => {
                    out.scene = match value()?.as_str() {
                        "layers" => Scene::Layers,
                        "nested3" => Scene::Nested3,
                        other => {
                            return Err(BenchError::Spec(format!(
                                "--scene: `{other}` is not `layers` or `nested3`"
                            )));
                        }
                    };
                    if out.scene == Scene::Nested3 && !args.iter().any(|a| a == "--secs") {
                        out.secs = 30;
                    }
                }
                "--out" => out.out = Some(PathBuf::from(value()?)),
                other => return Err(BenchError::Spec(format!("unknown option `{other}`"))),
            }
        }
        Ok(out)
    }

    /// Where the made media are kept between runs.
    #[must_use]
    pub fn media_dir(&self) -> PathBuf {
        let tag = if self.setup.smoke { "smoke" } else { "media" };
        self.root
            .join("target")
            .join("tmp")
            .join("bench-scratch")
            .join("playback")
            .join(tag)
    }

    /// A scratch folder for one engine, emptied first.
    #[must_use]
    pub fn scratch(&self, name: &str) -> PathBuf {
        let dir = self
            .root
            .join("target")
            .join("tmp")
            .join("bench-scratch")
            .join("playback")
            .join("engines")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
}

/// What the `playback` probe plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    /// §19: 1080p60, three layers, two blend modes, an animated caption.
    Layers,
    /// WP-2B.04's criterion (issue #299): a 3-level nest of compound clips at 1080p30, 30 s.
    Nested3,
}

/// What a probe found.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    /// The metrics, in the result format.
    pub metrics: Vec<Metric>,
    /// Lines for people: the per-run figures, what was set up, what was left out.
    pub notes: Vec<String>,
    /// The budget rows this probe is meant to fill; one it did not is reported as not measured.
    pub expects: Vec<&'static str>,
    /// Where the numbers come from (`gpu`: the adapter the engine opened); goes to the result's
    /// `details`.
    pub details: serde_json::Map<String, serde_json::Value>,
    /// Files written beside the result, as (extension, content): `("trace.csv", …)` next to
    /// `2026-12-01.sync.json` is `2026-12-01.sync.trace.csv`.
    pub attachments: Vec<(String, String)>,
}

impl Probe {
    /// Notes the machine of the first run of a probe, in words and in the result: the adapter
    /// the engine actually opened, not the label it was asked to wear.
    pub fn record_machine(&mut self, rig: &rig::Rig) {
        self.notes.push(format!("machine: {}", rig.machine_note()));
        self.details.insert("gpu".into(), rig.machine_record());
    }

    /// Adds the busiest-machine indicator of `probe`'s runs (see the module documentation).
    pub fn push_jitter(&mut self, probe: &str, jitter: &[f64]) {
        let worst = jitter.iter().copied().fold(1.0, f64::max);
        self.metrics.push(Metric::new(
            &format!("{probe}_host_jitter_ratio"),
            worst,
            "x",
            jitter.len().max(1),
        ));
        if worst > 1.5 {
            self.notes.push(format!(
                "WARNING: the machine was busy while this ran (a fixed piece of work took up to \
                 {worst:.2}x the fastest time of the same work): do not believe these figures \
                 without repeating them on a quiet machine"
            ));
        }
    }
}

/// The median of `v` (0 when empty).
#[must_use]
pub fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    crate::stats::percentile(&s, 0.5)
}

/// Times a fixed amount of integer work a dozen times and returns the slowest over the fastest:
/// 1.0 on a quiet machine, more when something else is taking the cores or the clock.
#[must_use]
pub fn host_jitter() -> f64 {
    let mut times = Vec::new();
    for _ in 0..12 {
        let t0 = std::time::Instant::now();
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..12_000_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
        }
        std::hint::black_box(x);
        times.push(t0.elapsed().as_secs_f64());
    }
    let fastest = times.iter().copied().fold(f64::INFINITY, f64::min);
    let slowest = times.iter().copied().fold(0.0, f64::max);
    if fastest > 0.0 {
        slowest / fastest
    } else {
        1.0
    }
}

/// The text of the tracking issue for a metric over its budget.
#[must_use]
pub fn issue_template(
    budgets: &Budgets,
    result: &BenchResult,
    metric: &Metric,
    command: &str,
) -> String {
    let budget = budgets.get(&metric.id);
    let limit = budget.map_or_else(
        || "-".to_owned(),
        |b| format!("{} {} {}", b.op.symbol(), b.value, b.unit),
    );
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Title: perf: {} misses its budget on {} ({} {}, budget {limit})\n",
        metric.id, result.machine, metric.value, metric.unit
    );
    let _ = writeln!(
        out,
        "Labels: type:perf, epic:2J\n\n\
         **Budget:** `{}` {limit} (docs/01-architecture.md §19, `bench/budgets.toml`)\n\
         **Measured:** {} {} over {} sample(s)\n\
         **Machine:** {} at commit {}, {}\n\
         **Command:** `cutweave-bench {command}` (WP-2J.03; the output beside this file lists every run)\n\n\
         What to do: attach the result file and the per-run lines, say whether the machine was \
         quiet (`*_host_jitter_ratio` in the result), and take it to the owner. The budget is not \
         changed by the benchmark.",
        metric.id,
        metric.value,
        metric.unit,
        metric.samples,
        result.machine,
        result.commit,
        result.date
    );
    out
}

/// Writes the result of a probe, prints the table and the notes, and returns whether every
/// judged metric passed.
pub fn finish(
    root: &Path,
    command: &str,
    probe: &Probe,
    out: Option<&Path>,
) -> Result<(String, bool), BenchError> {
    let budgets = Budgets::load(root).map_err(BenchError::Other)?;
    let mut result = BenchResult::now(root, command, probe.metrics.clone());
    if !probe.details.is_empty() {
        result = result.with_details(serde_json::Value::Object(probe.details.clone()));
    }
    let default = root
        .join("bench-results")
        .join(&result.machine)
        .join(format!("{}.{command}.json", result.date));
    let path = out.map_or(default, Path::to_path_buf);
    result.write(&path).map_err(BenchError::Other)?;
    let mut report = String::new();
    for note in &probe.notes {
        let _ = writeln!(report, "{note}");
    }
    let _ = write!(report, "\n{}", table(&budgets, &result));
    let _ = writeln!(report, "result: {}", path.display());
    for (extension, content) in &probe.attachments {
        let beside = path.with_extension(extension);
        std::fs::write(&beside, content).map_err(|e| BenchError::io("write", &beside, e))?;
        let _ = writeln!(report, "{extension}: {}", beside.display());
    }
    let mut passed = true;
    let mut issues = String::new();
    for m in &result.metrics {
        if verdict(&budgets, &result.machine, m) == Verdict::Fail {
            passed = false;
            let _ = writeln!(report, "OVER BUDGET: {} = {} {}", m.id, m.value, m.unit);
            let _ = writeln!(
                issues,
                "{}\n---\n",
                issue_template(&budgets, &result, m, command)
            );
        }
    }
    if !issues.is_empty() {
        let issue_path = path.with_extension("issue.md");
        std::fs::write(&issue_path, &issues)
            .map_err(|e| BenchError::io("write", &issue_path, e))?;
        let _ = writeln!(report, "tracking issue text: {}", issue_path.display());
    }
    // A budget row the probe is meant to fill but did not is said, not left to be missed.
    for id in &probe.expects {
        if !result.metrics.iter().any(|m| m.id == *id) {
            let what = budgets.get(id).map_or("", |b| b.metric.as_str());
            let _ = writeln!(report, "not measured: {id} ({what})");
            passed = false;
        }
    }
    if result.machine == "local" {
        let _ = writeln!(
            report,
            "note: machine is `local`, so rows scoped to the reference machines are not judged; \
             set CUTWEAVE_BENCH_MACHINE on a reference machine"
        );
    }
    Ok((report, passed))
}

/// Runs one of the five commands; returns what to print and whether it passed.
pub fn command(root: &Path, command: &str, args: &[String]) -> Result<(String, bool), BenchError> {
    let args = Args::parse(command, root, args)?;
    let probe = match command {
        "playback" => drops::run(&args)?,
        "scrub" => scrub::run(&args)?,
        "sync" => sync::run(&args)?,
        "export" => export::run(&args)?,
        "pause" => pause::run(&args)?,
        other => return Err(BenchError::Spec(format!("unknown command `{other}`"))),
    };
    finish(root, command, &probe, args.out.as_deref())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn parse(command: &str, s: &str) -> Result<Args, BenchError> {
        let args: Vec<String> = s.split_whitespace().map(str::to_owned).collect();
        Args::parse(command, Path::new("/x"), &args)
    }

    #[test]
    fn defaults_are_the_wbs_numbers() {
        let a = parse("playback", "").unwrap();
        assert_eq!((a.secs, a.runs, a.seeks, a.soak_minutes), (60, 3, 200, 0));
        assert!(!a.setup.smoke);
        let s = parse("sync", "--soak 30 --runs 1 --smoke --out r.json").unwrap();
        assert_eq!((s.soak_minutes, s.runs, s.secs), (30, 1, 30));
        assert!(s.setup.smoke);
        assert_eq!(s.out, Some(PathBuf::from("r.json")));
        assert!(parse("scrub", "--seeks").is_err());
        assert!(parse("scrub", "--seeks x").is_err());
        assert!(parse("scrub", "--nope").is_err());
    }

    #[test]
    fn the_issue_text_names_the_figure_the_budget_and_the_machine() {
        let budgets = Budgets {
            budget: vec![
                toml::from_str(
                    "id = \"playback_1080p60_dropped_frames\"\nmetric = \"m\"\nop = \"<=\"\nvalue = 0\n\
                     unit = \"frames\"\nmachine_scope = [\"ref-win-igpu\"]\n",
                )
                .unwrap(),
            ],
            wp: Vec::new(),
            synthetic: Vec::new(),
        };
        let m = Metric::new("playback_1080p60_dropped_frames", 7.0, "frames", 3);
        let mut r = BenchResult::now(Path::new("/x"), "playback", vec![m.clone()]);
        r.machine = "ref-win-igpu".into();
        let text = issue_template(&budgets, &r, &m, "playback");
        assert!(text.contains("playback_1080p60_dropped_frames misses its budget on ref-win-igpu"));
        assert!(text.contains("<= 0 frames"));
        assert!(text.contains("7 frames over 3 sample(s)"));
    }

    #[test]
    fn host_jitter_is_at_least_one() {
        assert!(host_jitter() >= 1.0);
        assert!((median(&[3.0, 1.0, 2.0]) - 2.0).abs() < f64::EPSILON);
    }
}
