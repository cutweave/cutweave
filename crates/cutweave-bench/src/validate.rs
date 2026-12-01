// SPDX-License-Identifier: GPL-3.0-or-later
//! `cutweave-bench validate`: what one `Project::violations()` costs on a whole document
//! (#337).
//!
//! The question it answers is what the prevention change would cost per commit. `DocState`
//! already runs this check on a rebased commit, and on every undo and redo, and on a valid
//! document it is **one** call: `check_rebased` takes `t.view.violations()` and returns as soon
//! as it is empty, so the second `self.committed.violations()` only runs for a document that is
//! already invalid. So one call on a valid document is the figure, and it is the figure for
//! every commit if the `if t.rebased` guard goes.
//!
//! Nothing here touches the disk, the engine or FFmpeg: the fixtures are generated in memory
//! and the only thing timed is `violations()` on the finished document. Run it on a quiet
//! machine; it reports the minimum as well as the median, because the minimum is the one that
//! is not someone else's scheduler.
//!
//! ```text
//! cutweave-bench validate
//! cutweave-bench validate --fixture p-5k --runs 200
//! ```

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use cutweave_model::Project;

use crate::BenchError;
use crate::fixture::{CANONICAL_MEDIA_ROOT, FixtureSpec, generate_at};

/// Usage of `cutweave-bench validate`.
pub const USAGE: &str = "usage: cutweave-bench validate [--fixture NAME]... [--runs N]
                               [--warmup N]

Times one `Project::violations()` (what `Project::validate` calls) on each fixture and prints
a row per fixture: the document's size, how much of it is attached and linked, and the
minimum, median and mean of N runs.

  --fixture NAME  a preset (p-400, p-5k, p-5k-attached, p-5k-attached-max, p-short, smoke);
                  repeatable. Default: p-5k, p-5k-attached, p-5k-attached-max, which are the
                  same 5,000 items with 0, 400 and 2,000 of them attached and linked.
  --runs N        timed runs per fixture (default 100)
  --warmup N      untimed runs first (default 10)

Measures no I/O and starts no engine: the fixtures are built in memory.";

/// One fixture's figures.
#[derive(Clone, Debug)]
pub struct Measured {
    /// The fixture.
    pub name: String,
    /// Items in the document.
    pub items: usize,
    /// Items that are attached to a parent.
    pub attached: usize,
    /// Items that are attached **and** carry a linked group: the ones INV-9 scans the whole
    /// sequence for, so the ones that make the check superlinear.
    pub attached_linked: usize,
    /// Keyframes.
    pub keyframes: u32,
    /// Fastest run.
    pub min: Duration,
    /// Middle run.
    pub median: Duration,
    /// Mean of the runs.
    pub mean: Duration,
}

/// Counts the items, the attached ones and the attached-and-linked ones in `doc`.
fn shape(doc: &Project) -> (usize, usize, usize) {
    let mut items = 0;
    let mut attached = 0;
    let mut attached_linked = 0;
    for item in doc
        .sequences
        .values()
        .flat_map(|s| s.tracks.values())
        .flat_map(|t| t.items.iter())
    {
        items += 1;
        if item.attached_to().is_some() {
            attached += 1;
            if item.linked_group().is_some() {
                attached_linked += 1;
            }
        }
    }
    (items, attached, attached_linked)
}

/// Times `violations()` on the fixture `spec` builds.
pub fn measure(spec: &FixtureSpec, runs: usize, warmup: usize) -> Result<Measured, BenchError> {
    let fixture = generate_at(spec, CANONICAL_MEDIA_ROOT)?;
    let doc = fixture.project;
    let (items, attached, attached_linked) = shape(&doc);
    for _ in 0..warmup {
        let found = doc.violations();
        if !found.is_empty() {
            return Err(BenchError::Other(format!(
                "{}: the fixture is invalid, so this would not measure the valid-document \
                 path: {}",
                spec.name, found[0]
            )));
        }
    }
    let mut times = Vec::with_capacity(runs);
    for _ in 0..runs {
        let at = Instant::now();
        let found = doc.violations();
        times.push(at.elapsed());
        // Keeps the call from being optimised away, and costs one branch.
        if !found.is_empty() {
            return Err(BenchError::Other(format!("{}: became invalid", spec.name)));
        }
    }
    times.sort_unstable();
    let total: Duration = times.iter().sum();
    Ok(Measured {
        name: spec.name.clone(),
        items,
        attached,
        attached_linked,
        keyframes: fixture.manifest.keyframes,
        min: times[0],
        median: times[times.len() / 2],
        mean: total / u32::try_from(times.len()).unwrap_or(1),
    })
}

/// The fixtures measured when none is named: the same 5,000 items with none, a realistic
/// minority, and a great many of them attached and linked.
fn default_fixtures() -> Vec<FixtureSpec> {
    vec![
        FixtureSpec::p_5k(),
        FixtureSpec::p_5k_attached(),
        FixtureSpec::p_5k_attached_max(),
    ]
}

/// `cutweave-bench validate`: returns what to print.
pub fn command(args: &[String]) -> Result<String, BenchError> {
    let (mut specs, mut runs, mut warmup) = (Vec::new(), 100_usize, 10_usize);
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let flag = arg.as_str();
        let next = it.next();
        let value = next
            .ok_or_else(|| BenchError::Spec(format!("{flag} needs a value")))?
            .as_str();
        match flag {
            "--fixture" => specs.push(
                FixtureSpec::preset(value)
                    .ok_or_else(|| BenchError::Spec(format!("unknown fixture `{value}`")))?,
            ),
            "--runs" | "--warmup" => {
                let n = value
                    .parse::<usize>()
                    .map_err(|_| BenchError::Spec(format!("{flag}: `{value}` is not a count")))?;
                if flag == "--runs" {
                    if n == 0 {
                        return Err(BenchError::Spec("--runs must be at least 1".into()));
                    }
                    runs = n;
                } else {
                    warmup = n;
                }
            }
            other => return Err(BenchError::Spec(format!("unknown option `{other}`"))),
        }
    }
    if specs.is_empty() {
        specs = default_fixtures();
    }
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Project::violations() over the whole document, {runs} runs ({warmup} warm-up)\n"
    );
    let _ = writeln!(
        out,
        "{:<18} {:>6} {:>9} {:>9} {:>7} {:>10} {:>10} {:>10}",
        "fixture", "items", "attached", "att+link", "keys", "min", "median", "mean"
    );
    for spec in &specs {
        let m = measure(spec, runs, warmup)?;
        let _ = writeln!(
            out,
            "{:<18} {:>6} {:>9} {:>9} {:>7} {:>10} {:>10} {:>10}",
            m.name,
            m.items,
            m.attached,
            m.attached_linked,
            m.keyframes,
            format!("{:.3}ms", m.min.as_secs_f64() * 1000.0),
            format!("{:.3}ms", m.median.as_secs_f64() * 1000.0),
            format!("{:.3}ms", m.mean.as_secs_f64() * 1000.0),
        );
    }
    let _ = writeln!(
        out,
        "\nOne commit would pay one of these if the `if t.rebased` guard in\n\
         `DocState::commit` goes (#337): on a valid document `check_rebased` returns after the\n\
         first call."
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_small_fixture_measures_and_reports_its_shape() {
        let m = measure(&FixtureSpec::smoke(), 2, 1).unwrap();
        assert_eq!(m.name, "P-smoke");
        assert_eq!(m.items, 32);
        assert_eq!(m.attached, 0, "the WBS presets attach nothing");
        assert!(m.median > Duration::ZERO);
    }

    #[test]
    fn the_attached_fixture_has_two_attached_and_linked_items_per_pair() {
        let spec = FixtureSpec {
            name: "P-pairs".to_owned(),
            attached_pairs: Some(3),
            main_items: Some(8),
            ..FixtureSpec::new("P-pairs", 5, 24, 4, 0)
        };
        let m = measure(&spec, 1, 0).unwrap();
        assert_eq!(m.items, 24, "the pairs come out of the item budget");
        assert_eq!(m.attached, 6);
        assert_eq!(m.attached_linked, 6, "both members of every pair");
    }

    #[test]
    fn an_unknown_fixture_is_refused() {
        let args = ["--fixture".to_owned(), "p-nope".to_owned()];
        assert!(command(&args).is_err());
    }
}
