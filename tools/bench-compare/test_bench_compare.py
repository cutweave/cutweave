# SPDX-License-Identifier: GPL-3.0-or-later
"""Unit tests of bench-compare (WP-2J.04): the 15% rule and its edge cases, the nightly absolute
check with known misses and the machine proof, storage, validation and the trend page, all from
the sample JSON in fixtures/. Run: python -m unittest discover -s tools/bench-compare"""

import copy
import json
import math
import shutil
import tempfile
import unittest
from pathlib import Path

import bench_compare as bc
import trend

HERE = Path(__file__).resolve().parent
FIX = HERE / "fixtures"
ROOT = bc.ROOT
BUDGETS = bc.load_budgets(ROOT / "bench" / "budgets.toml")
MACHINES = bc.load_machines(ROOT / "bench" / "machines.toml")
GATE = bc.load_gate(ROOT / "bench" / "gate.toml")
KNOWN = bc.load_known_misses(ROOT / "bench" / "known-misses.toml")


def fixture(name: str) -> dict:
    return bc.load_result(FIX / name)


def metric(result: dict, mid: str) -> dict:
    return next(m for m in result["metrics"] if m["id"] == mid)


def rows_by_id(report: dict) -> dict:
    return {r["id"]: r for r in report["rows"]}


def cmp(baselines, currents, gate=GATE) -> dict:
    return bc.compare(baselines, currents, gate, BUDGETS)


class ClassifyTest(unittest.TestCase):
    def c(self, base, cur, lower=True, floor=0.0, noisy=False):
        return bc.classify(base, cur, lower=lower, tol=0.15, floor=floor, noisy=noisy)[0]

    def test_a_25_percent_regression_fails(self):
        self.assertEqual(self.c(10.0, 12.5), bc.REGRESSED)

    def test_exactly_15_percent_passes_and_just_over_fails(self):
        self.assertEqual(self.c(10.0, 11.5), bc.OK)
        self.assertEqual(self.c(10.0, 11.51), bc.REGRESSED)

    def test_no_baseline_is_never_a_failure(self):
        self.assertEqual(self.c(None, 12.5), bc.NO_BASELINE)
        self.assertEqual(self.c(float("nan"), 12.5), bc.NO_BASELINE)

    def test_an_improvement_is_not_a_regression(self):
        self.assertEqual(self.c(10.0, 7.0), bc.IMPROVED)
        self.assertEqual(self.c(10.0, 9.5), bc.OK)  # better, but inside the tolerance

    def test_higher_is_better_metrics_regress_downwards(self):
        self.assertEqual(self.c(60.0, 45.0, lower=False), bc.REGRESSED)
        self.assertEqual(self.c(60.0, 75.0, lower=False), bc.IMPROVED)
        self.assertEqual(self.c(60.0, 58.0, lower=False), bc.OK)

    def test_a_change_under_the_noise_floor_is_not_a_regression(self):
        # 1.0 -> 1.9 ms is 90% worse, but 0.9 ms is within what a hosted runner wobbles by.
        self.assertEqual(self.c(1.0, 1.9, floor=1.0), bc.OK)
        self.assertEqual(self.c(1.0, 2.5, floor=1.0), bc.REGRESSED)

    def test_a_busy_machine_makes_a_regression_inconclusive_not_a_failure(self):
        self.assertEqual(self.c(10.0, 14.0, noisy=True), bc.INCONCLUSIVE)

    def test_a_zero_baseline_regresses_only_past_the_floor(self):
        self.assertEqual(self.c(0.0, 3.0, floor=5.0), bc.OK)
        self.assertEqual(self.c(0.0, 8.0, floor=5.0), bc.REGRESSED)

    def test_nonsense_values_are_invalid(self):
        for bad in (None, float("nan"), math.inf, True, "12"):
            self.assertEqual(self.c(10.0, bad), bc.INVALID)


class CompareTest(unittest.TestCase):
    def test_a_clean_run_passes(self):
        base = fixture("pr-baseline.json")
        report = cmp([base], [copy.deepcopy(base)])
        self.assertEqual(report["failed"], [])
        self.assertEqual({r["status"] for r in report["rows"]}, {bc.OK})

    def test_an_injected_25_percent_regression_fails_the_gate(self):
        report = cmp([fixture("pr-baseline.json")], [fixture("pr-regress25.json")])
        self.assertEqual(sorted(r["id"] for r in report["failed"]), ["command_roundtrip_p95_ms", "project_open_1h_ms"])
        # An ungated metric (p50) is reported by nobody, even though it more than doubled.
        self.assertNotIn("command_roundtrip_p50_ms", rows_by_id(report))
        self.assertIn("FAILED", bc.render_markdown(report, {}))

    def test_a_first_run_with_no_baseline_passes_and_says_so(self):
        report = cmp([], [fixture("pr-regress25.json")])
        self.assertEqual(report["failed"], [])
        self.assertTrue(all(r["status"] == bc.NO_BASELINE for r in report["rows"]))
        md = bc.render_markdown(report, {})
        self.assertIn("nothing was compared", md)
        self.assertIn(bc.MARKER, md)

    def test_a_new_metric_has_no_baseline(self):
        base = fixture("pr-baseline.json")
        base["metrics"] = [m for m in base["metrics"] if m["id"] != "timeline_get_p400_ms"]
        report = cmp([base], [fixture("pr-baseline.json")])
        self.assertEqual(report["failed"], [])
        self.assertEqual(rows_by_id(report)["timeline_get_p400_ms"]["status"], bc.NO_BASELINE)

    def test_a_metric_that_stopped_being_measured_fails(self):
        cur = fixture("pr-baseline.json")
        cur["metrics"] = [m for m in cur["metrics"] if m["id"] != "placement_ripple_p5k_ms"]
        report = cmp([fixture("pr-baseline.json")], [cur])
        self.assertEqual([r["id"] for r in report["failed"]], ["placement_ripple_p5k_ms"])
        self.assertEqual(report["failed"][0]["status"], bc.MISSING)

    def test_a_changed_unit_fails(self):
        cur = fixture("pr-baseline.json")
        metric(cur, "command_roundtrip_p95_ms")["unit"] = "us"
        report = cmp([fixture("pr-baseline.json")], [cur])
        self.assertEqual(report["failed"][0]["status"], bc.UNIT_CHANGED)

    def test_an_improvement_passes(self):
        cur = fixture("pr-baseline.json")
        metric(cur, "project_open_1h_ms")["value"] = 800.0
        report = cmp([fixture("pr-baseline.json")], [cur])
        self.assertEqual(report["failed"], [])
        self.assertEqual(rows_by_id(report)["project_open_1h_ms"]["status"], bc.IMPROVED)

    def test_a_baseline_from_another_runner_os_is_not_compared(self):
        base = fixture("pr-baseline.json")
        base["details"]["ci"]["runner_os"] = "Windows"
        report = cmp([base], [fixture("pr-regress25.json")])
        self.assertEqual(report["failed"], [])
        self.assertTrue(any("not comparable" in n for n in report["notes"]))

    def test_a_baseline_from_another_adapter_is_not_compared(self):
        base, cur = fixture("nightly-igpu-playback.json"), fixture("nightly-igpu-playback.json")
        cur["details"]["gpu"]["adapter"]["name"] = "Something Else"
        self.assertIn("adapter", bc.comparable(base, cur))

    def test_a_busy_run_regresses_to_inconclusive(self):
        cur = fixture("pr-regress25.json")
        cur["metrics"].append({"id": "engine_host_jitter_ratio", "value": 2.4, "unit": "x", "samples": 12})
        report = cmp([fixture("pr-baseline.json")], [cur])
        self.assertEqual(report["failed"], [])
        self.assertEqual(rows_by_id(report)["command_roundtrip_p95_ms"]["status"], bc.INCONCLUSIVE)

    def test_the_relative_gate_ignores_budgets(self):
        # 100 ms is far over the 16 ms budget of command_roundtrip_p95_ms; unchanged from main it passes.
        base, cur = fixture("pr-baseline.json"), fixture("pr-baseline.json")
        for r in (base, cur):
            metric(r, "command_roundtrip_p95_ms")["value"] = 100.0
        self.assertEqual(cmp([base], [cur])["failed"], [])

    def test_a_metric_in_two_files_is_an_error(self):
        a = fixture("pr-baseline.json")
        with self.assertRaises(bc.BenchError):
            cmp([a], [a, copy.deepcopy(a)])

    def test_a_per_metric_tolerance_overrides_the_default(self):
        gate = copy.deepcopy(GATE)
        gate["pr_metric"] = [{"match": "command_roundtrip_p95_ms", "tolerance": 0.30}]
        self.assertEqual(cmp([fixture("pr-baseline.json")], [fixture("pr-regress25.json")], gate)["failed"], [])


class AbsoluteTest(unittest.TestCase):
    def run_abs(self, results, gate=None, known=None, today="2026-12-01"):
        gate = gate or {**GATE, "nightly": {}}
        return bc.absolute(results, BUDGETS, MACHINES, KNOWN if known is None else known, gate, today)

    def kinds(self, report):
        return {f["id"]: f["kind"] for f in report["findings"]}

    def test_a_known_miss_is_visible_and_does_not_fail(self):
        report = self.run_abs([fixture("nightly-igpu-playback.json")])
        self.assertEqual(report["failed"], [])
        self.assertEqual(self.kinds(report)["playback_1080p60_dropped_frames"], bc.KNOWN_MISS)
        self.assertEqual(self.kinds(report)["playback_nested3_1080p30_dropped_frames"], bc.PASS)
        notes = bc.annotations(report)
        self.assertTrue(any(n.startswith("::warning title=KNOWN MISS #311") for n in notes))

    def test_a_known_miss_that_gets_worse_fails_with_the_metric_in_the_title(self):
        res = fixture("nightly-igpu-playback.json")
        metric(res, "playback_1080p60_dropped_frames")["value"] = 2200
        report = self.run_abs([res])
        self.assertEqual(len(report["failed"]), 1)
        self.assertIn("playback_1080p60_dropped_frames", report["failed"][0]["title"])
        self.assertEqual(report["failed"][0]["kind"], bc.BEYOND_KNOWN)

    def test_an_unlisted_miss_fails_and_names_the_metric(self):
        report = self.run_abs([fixture("nightly-igpu-playback.json")], known=[])
        titles = [f["title"] for f in report["failed"]]
        self.assertEqual(len(titles), 1)
        self.assertTrue(titles[0].startswith("OVER BUDGET: playback_1080p60_dropped_frames = 1421 frames"))
        self.assertTrue(bc.annotations(report)[0].startswith("::error title=OVER BUDGET"))

    def test_a_known_miss_that_now_passes_is_called_out_not_failed(self):
        res = fixture("nightly-igpu-playback.json")
        metric(res, "playback_1080p60_dropped_frames")["value"] = 0
        report = self.run_abs([res])
        self.assertEqual(report["failed"], [])
        self.assertEqual(self.kinds(report)["playback_1080p60_dropped_frames"], bc.NOW_PASSING)

    def test_an_overdue_known_miss_is_marked(self):
        report = self.run_abs([fixture("nightly-igpu-playback.json")], today="2027-02-01")
        miss = next(f for f in report["findings"] if f["kind"] == bc.KNOWN_MISS)
        self.assertTrue(miss["overdue"])
        self.assertEqual(report["failed"], [])

    def test_a_result_from_the_wrong_adapter_is_refused_not_judged(self):
        report = self.run_abs([fixture("nightly-wrong-adapter.json")])
        self.assertTrue(report["failed"])
        self.assertTrue(all(f["kind"] == bc.WRONG_MACHINE for f in report["findings"]))
        text = " ".join(f["message"] for f in report["findings"])
        self.assertIn("CUTWEAVE_GPU was not set", text)  # the unpinned run
        self.assertIn("NVIDIA", text)  # and the adapter it really used
        self.assertIn("DiscreteGpu", text)

    def test_a_software_adapter_cannot_stand_for_a_reference_machine(self):
        res = fixture("nightly-igpu-playback.json")
        res["details"]["gpu"]["adapter"].update(software=True, name="Microsoft Basic Render Driver")
        self.assertTrue(bc.verify_machine(res, MACHINES, GATE))

    def test_a_gpu_suite_without_adapter_details_is_refused(self):
        res = fixture("nightly-igpu-playback.json")
        del res["details"]
        problems = bc.verify_machine(res, MACHINES, GATE)
        self.assertTrue(problems and "details.gpu" in problems[0])

    def test_an_engine_adapter_of_null_means_the_cpu_renderer(self):
        res = fixture("nightly-igpu-playback.json")
        res["details"]["gpu"]["adapter"] = None
        self.assertTrue(any("CPU" in p for p in bc.verify_machine(res, MACHINES, GATE)))

    def test_a_degraded_engine_is_refused(self):
        res = fixture("nightly-igpu-playback.json")
        res["details"]["gpu"]["degraded"] = ["gpu: device lost"]
        self.assertTrue(bc.verify_machine(res, MACHINES, GATE))

    def test_a_machine_outside_the_registry_is_not_evidence(self):
        for label in ("local", "ci-hosted"):
            res = fixture("nightly-igpu-playback.json")
            res["machine"] = label
            self.assertTrue(bc.verify_machine(res, MACHINES, GATE))

    def test_the_proven_machine_passes_verification(self):
        self.assertEqual(bc.verify_machine(fixture("nightly-igpu-playback.json"), MACHINES, GATE), [])

    def test_a_benchmark_that_stopped_running_is_not_measured_and_fails(self):
        report = bc.absolute([fixture("nightly-igpu-playback.json")], BUDGETS, MACHINES, KNOWN, GATE, "2026-12-01")
        missing = sorted(f["id"] for f in report["failed"] if f["kind"] == bc.NOT_MEASURED)
        self.assertIn("scrub_4k_longgop_p95_ms", missing)
        self.assertNotIn("playback_1080p60_dropped_frames", missing)

    def test_budget_rows_for_other_machines_are_skipped(self):
        res = fixture("nightly-igpu-playback.json")
        res["machine"] = "ref-win-dgpu"
        res["details"]["gpu"]["adapter"].update(name="NVIDIA GeForce RTX 3080 Laptop GPU", device_type="DiscreteGpu")
        res["details"]["gpu"]["requested"] = "discrete"
        report = self.run_abs([res])
        self.assertEqual(self.kinds(report)["playback_1080p60_dropped_frames"], bc.SKIPPED)
        self.assertEqual(report["failed"], [])

    def test_a_wrong_unit_fails(self):
        res = fixture("nightly-igpu-playback.json")
        metric(res, "playback_nested3_1080p30_dropped_frames")["unit"] = "ms"
        self.assertEqual(self.kinds(self.run_abs([res]))["playback_nested3_1080p30_dropped_frames"], bc.FAIL)

    def test_annotation_properties_are_escaped(self):
        line = bc.annotations({"findings": [{"kind": bc.FAIL, "title": "a: b, c", "message": "x\ny"}]})[0]
        self.assertEqual(line, "::error title=a%3A b%2C c::x%0Ay")

    def test_markdown_lists_failures_first(self):
        md = bc.render_absolute_markdown(self.run_abs([fixture("nightly-igpu-playback.json")], known=[]))
        self.assertIn("**FAILED**", md)


class ConfigTest(unittest.TestCase):
    def gate_file(self, text: str) -> Path:
        d = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, d, True)
        p = Path(d) / "gate.toml"
        p.write_text(text, encoding="utf-8")
        return p

    def test_the_real_gate_names_its_gpu_suites_at_the_top_level(self):
        self.assertEqual(GATE["gpu_suites"], ["playback", "scrub", "sync", "export"])
        self.assertNotIn("gpu_suites", GATE["floor"])

    def test_a_gate_without_gpu_suites_is_rejected_not_ignored(self):
        text = (ROOT / "bench" / "gate.toml").read_text(encoding="utf-8")
        without = "\n".join(line for line in text.splitlines() if not line.startswith("gpu_suites"))
        with self.assertRaises(bc.BenchError):
            bc.load_gate(self.gate_file(without))

    def test_gpu_suites_written_under_a_table_header_is_rejected(self):
        text = (ROOT / "bench" / "gate.toml").read_text(encoding="utf-8")
        line = next(l for l in text.splitlines() if l.startswith("gpu_suites"))
        misplaced = text.replace(line + "\n", "", 1).replace("[floor]\n", "[floor]\n" + line + "\n", 1)
        with self.assertRaises(bc.BenchError):
            bc.load_gate(self.gate_file(misplaced))

    def test_every_key_that_could_check_nothing_is_required(self):
        text = (ROOT / "bench" / "gate.toml").read_text(encoding="utf-8")
        for needle in ("[[pr_metric]]", "[nightly."):
            cut = text[: text.index(needle)]
            with self.assertRaises(bc.BenchError, msg=needle):
                bc.load_gate(self.gate_file(cut))

    def test_the_repository_configuration_is_consistent(self):
        self.assertEqual(bc.validate(BUDGETS, MACHINES, GATE, KNOWN), [])

    def test_the_two_tracked_misses_of_311_are_registered(self):
        self.assertEqual(sorted(k["id"] for k in KNOWN if k["issue"] == 311), ["playback_1080p60_dropped_frames", "scrub_4k_longgop_p95_ms"])

    def test_a_ceiling_inside_the_budget_excuses_nothing(self):
        bad = [{"id": "scrub_4k_longgop_p95_ms", "machine": "ref-win-igpu", "issue": 1, "ceiling": 100}]
        self.assertTrue(any("inside its budget" in e for e in bc.validate(BUDGETS, MACHINES, GATE, bad)))

    def test_a_known_miss_for_an_unknown_row_or_machine_is_an_error(self):
        bad = [{"id": "nope", "machine": "ref-nowhere", "issue": 1, "ceiling": 1}]
        errs = bc.validate(BUDGETS, MACHINES, GATE, bad)
        self.assertTrue(any("budgets.toml" in e for e in errs) and any("machines.toml" in e for e in errs))

    def test_a_pr_metric_may_not_need_a_reference_machine(self):
        gate = {**GATE, "pr_metric": [{"match": "playback_1080p60_dropped_frames"}]}
        self.assertTrue(any("hosted runners" in e for e in bc.validate(BUDGETS, MACHINES, gate, KNOWN)))

    def test_machine_env_pins_the_adapter(self):
        self.assertEqual(bc.machine_env(MACHINES, "ref-win-igpu"), ["CUTWEAVE_BENCH_MACHINE=ref-win-igpu", "CUTWEAVE_GPU=integrated"])
        with self.assertRaises(bc.BenchError):
            bc.machine_env(MACHINES, "local")


class StorageTest(unittest.TestCase):
    def test_store_writes_history_and_baseline_by_series(self):
        with tempfile.TemporaryDirectory() as tmp:
            written = bc.store([FIX / "pr-baseline.json"], Path(tmp), also_baseline=True)
            names = sorted(p.relative_to(tmp).as_posix() for p in written)
            self.assertEqual(names, ["baseline/ci-hosted-linux/pr-baseline.json", "history/ci-hosted-linux/2026-11-30-1111111.pr-baseline.json"])
            # What is stored is what a later compare reads back as its baseline.
            base = bc.load_results([Path(tmp) / "baseline"])
            self.assertEqual(len(base), 1)
            self.assertEqual(cmp(base, [fixture("pr-regress25.json")])["failed"][0]["status"], bc.REGRESSED)

    def test_the_harness_file_names_map_to_stable_tags(self):
        self.assertEqual(bc.file_tag(Path("2026-12-01.json"), "engine"), "engine")
        self.assertEqual(bc.file_tag(Path("2026-12-01.playback.json"), "playback"), "playback")
        self.assertEqual(bc.file_tag(Path("playback-nested3.json"), "playback"), "playback-nested3")
        self.assertEqual(bc.file_tag(Path("timeline.json"), "timeline"), "timeline")

    def test_a_tag_keeps_variants_of_one_suite_apart(self):
        with tempfile.TemporaryDirectory() as tmp:
            (p,) = bc.store([FIX / "nightly-igpu-playback.json"], Path(tmp), False, tag="playback-nested3")
            self.assertEqual(p.name, "2026-12-01-8d80c4d.playback-nested3.json")
            with self.assertRaises(bc.BenchError):
                bc.store([FIX / "pr-baseline.json", FIX / "pr-regress25.json"], Path(tmp), False, tag="x")

    def test_a_reference_machine_is_its_own_series(self):
        self.assertEqual(bc.series_name(fixture("nightly-igpu-playback.json")), "ref-win-igpu")

    def test_stamp_records_where_a_result_came_from(self):
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "r.json"
            f.write_text((FIX / "nightly-igpu-playback.json").read_text(encoding="utf-8"), encoding="utf-8")
            bc.stamp(f, {"run_url": "https://example.test/run/1", "runner_os": None})
            d = json.loads(f.read_text(encoding="utf-8"))["details"]
            self.assertEqual(d["ci"], {"run_url": "https://example.test/run/1"})
            self.assertIn("gpu", d)  # what the run recorded about itself is kept

    def test_load_results_skips_the_round_trip_histogram(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "x.command-rtt.json").write_text('{"buckets": [1, 2]}', encoding="utf-8")
            (Path(tmp) / "r.json").write_text((FIX / "pr-baseline.json").read_text(encoding="utf-8"), encoding="utf-8")
            self.assertEqual(len(bc.load_results([Path(tmp)])), 1)
            self.assertEqual(bc.load_results([Path(tmp) / "missing"]), [])

    def test_a_file_that_is_not_a_result_is_an_error(self):
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "x.json"
            f.write_text("{}", encoding="utf-8")
            with self.assertRaises(bc.BenchError):
                bc.load_result(f)

    def test_preflight_reports_missing_downloads(self):
        with tempfile.TemporaryDirectory() as tmp:
            errs = bc.preflight(Path(tmp), electron=True, playwright=False)
            self.assertEqual(len(errs), 1)
            self.assertIn("before anything is measured", errs[0])
            pkg = Path(tmp) / "apps" / "desktop" / "node_modules" / "electron"
            (pkg / "dist").mkdir(parents=True)
            (pkg / "path.txt").write_text("electron.exe", encoding="utf-8")
            self.assertEqual(bc.preflight(Path(tmp), electron=True, playwright=False), [])


class TrendTest(unittest.TestCase):
    def page(self, data=FIX):
        return trend.build(data, BUDGETS, MACHINES, KNOWN, GATE)

    def test_the_page_leads_with_the_regression_and_the_known_misses(self):
        page = self.page()
        self.assertIn("Cutweave benchmarks", page)
        self.assertIn("REGRESSED", page)  # command_roundtrip_p95_ms: 10.1 -> 12.9 on the hosted series
        self.assertIn("KNOWN MISS #311", page)  # the 1080p60 playback, tracked
        self.assertLess(page.index('class="verdict'), page.index("ci-hosted-linux"))
        self.assertIn("Adapter that ran: AMD Radeon(TM) Graphics", page)

    def test_the_page_is_self_contained(self):
        page = self.page()
        self.assertNotIn("<script", page)
        self.assertNotIn("http://", page)
        self.assertNotIn("https://", page)
        self.assertIn("prefers-color-scheme", page)

    def test_the_page_is_a_pure_function_of_the_data(self):
        self.assertEqual(self.page(), self.page())

    def test_no_data_says_so(self):
        with tempfile.TemporaryDirectory() as tmp:
            self.assertIn("No benchmark results stored yet", self.page(Path(tmp)))

    def test_a_clean_history_has_no_alarm(self):
        with tempfile.TemporaryDirectory() as tmp:
            for i, f in enumerate(sorted((FIX / "history" / "ci-hosted-linux").glob("*.json"))[:5]):
                dest = Path(tmp) / "history" / "ci-hosted-linux" / f.name
                dest.parent.mkdir(parents=True, exist_ok=True)
                dest.write_text(f.read_text(encoding="utf-8"), encoding="utf-8")
            page = self.page(Path(tmp))
            self.assertIn("No metric is over budget or has regressed", page)
            self.assertNotIn("REGRESSED", page)

    def test_a_history_from_the_wrong_adapter_is_flagged(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "history" / "ref-win-igpu" / "2026-12-01-xxxxxxx.playback.json"
            dest.parent.mkdir(parents=True)
            dest.write_text((FIX / "nightly-wrong-adapter.json").read_text(encoding="utf-8"), encoding="utf-8")
            page = self.page(Path(tmp))
            self.assertIn("Not proven to be this machine", page)

    def test_the_budget_line_is_drawn_for_a_budgeted_metric(self):
        self.assertIn('class="budget"', self.page())


if __name__ == "__main__":
    unittest.main()
