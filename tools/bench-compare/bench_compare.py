# SPDX-License-Identifier: GPL-3.0-or-later
"""bench-compare (WP-2J.04, #290): the CI benchmark gate.

Two judgements, kept apart on purpose:

* `compare`: the pull-request gate. Relative only: a gated metric fails when it is worse than the
  stored baseline of main by more than 15% (and by more than the unit's noise floor). It never
  reads a budget, so a metric that misses its budget today passes while it does not get worse.
* `absolute`: the nightly check on a reference machine. Judges results against bench/budgets.toml,
  after proving which machine and adapter produced them. A budget miss listed in
  bench/known-misses.toml is reported as KNOWN MISS (with its issue) and does not fail while it is
  no worse than its ceiling.

Plus `stamp`, `store`, `trend` (tools/bench-compare/trend.py), `machine-env`, `validate` and
`preflight`. Standard library only (Python 3.11+ for tomllib).
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import math
import os
import re
import shutil
import sys
import tomllib
from datetime import date as _date
from pathlib import Path

DEFAULT_TOLERANCE = 0.15
JITTER_LIMIT = 1.5  # `*_host_jitter_ratio` above this: the machine was busy
HIGHER_BETTER_UNITS = {"fps", "x"}
MARKER = "<!-- bench-compare -->"

# Relative statuses.
OK, IMPROVED, REGRESSED = "ok", "improved", "regressed"
INCONCLUSIVE, NO_BASELINE, MISSING = "inconclusive", "no-baseline", "missing"
INVALID, UNIT_CHANGED = "invalid", "unit-changed"
RELATIVE_FAILURES = {REGRESSED, MISSING, INVALID, UNIT_CHANGED}

# Absolute findings.
PASS, FAIL, KNOWN_MISS = "pass", "fail", "known-miss"
BEYOND_KNOWN, NOW_PASSING, NOT_MEASURED = "beyond-known-miss", "now-passing", "not-measured"
WRONG_MACHINE, SKIPPED, INFO = "wrong-machine", "skipped", "info"
ABSOLUTE_FAILURES = {FAIL, BEYOND_KNOWN, NOT_MEASURED, WRONG_MACHINE}

ROOT = Path(__file__).resolve().parents[2]


class BenchError(Exception):
    """A file or an argument that cannot be used; the gate fails closed on it."""


# --------------------------------------------------------------------------- loading


def read_toml(path: Path) -> dict:
    try:
        return tomllib.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise BenchError(f"{path}: {e}") from e


def load_budgets(path: Path) -> dict[str, dict]:
    """`budgets.toml` rows by id, across [[budget]], [[wp]] and [[synthetic]]."""
    doc = read_toml(path)
    rows: dict[str, dict] = {}
    for table in ("budget", "wp", "synthetic"):
        for row in doc.get(table, []):
            rows[row["id"]] = row
    return rows


def load_machines(path: Path) -> dict[str, dict]:
    return {m["id"]: m for m in read_toml(path).get("machine", [])}


def load_gate(path: Path) -> dict:
    """`gate.toml`. Fails closed: a missing or mistyped key that would make a check look at
    nothing (no GPU suites to prove, nothing to gate, nothing expected nightly) is an error, never
    an empty default. (A TOML key written below a [table] header belongs to that table, which is
    how `gpu_suites` once landed inside [floor] and silently disabled the machine proof.)"""
    gate = read_toml(path)
    gate.setdefault("tolerance", DEFAULT_TOLERANCE)
    for key, kind in (("gpu_suites", list), ("pr_metric", list), ("floor", dict), ("nightly", dict)):
        if not isinstance(gate.get(key), kind) or not gate[key]:
            raise BenchError(f"{path}: `{key}` is missing or empty at the top level of the file: the gate would check nothing")
    if not all(isinstance(x, str) for x in gate["gpu_suites"]):
        raise BenchError(f"{path}: `gpu_suites` must be a list of suite names")
    for key in ("gpu_suites", "pr_metric"):
        if key in gate["floor"]:
            raise BenchError(f"{path}: `{key}` is inside [floor]: move it above the first [table] header")
    return gate


def load_known_misses(path: Path) -> list[dict]:
    return read_toml(path).get("known_miss", [])


def is_result(obj: object) -> bool:
    return isinstance(obj, dict) and isinstance(obj.get("metrics"), list) and "machine" in obj


def load_result(path: Path) -> dict:
    """One result file (bench/result.schema.json), validated just enough to be judged."""
    try:
        obj = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as e:
        raise BenchError(f"{path}: {e}") from e
    if not is_result(obj):
        raise BenchError(f"{path}: not a benchmark result (no `machine` and `metrics`)")
    for m in obj["metrics"]:
        if not isinstance(m, dict) or "id" not in m or "unit" not in m or "value" not in m:
            raise BenchError(f"{path}: a metric without id, value and unit: {m!r}")
    obj.setdefault("suite", None)
    obj["_path"] = str(path)
    return obj


def load_results(paths: list[str | Path]) -> list[dict]:
    """Result files under `paths` (files, or directories searched recursively). Other JSON in a
    directory (the command round-trip histogram) is skipped; a missing path is simply nothing."""
    out: list[dict] = []
    for p in map(Path, paths):
        files = sorted(p.rglob("*.json")) if p.is_dir() else ([p] if p.exists() else [])
        for f in files:
            try:
                obj = json.loads(f.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                if p.is_dir():
                    continue
                raise BenchError(f"{f}: not readable JSON") from None
            if is_result(obj):
                out.append(load_result(f))
            elif not p.is_dir():
                raise BenchError(f"{f}: not a benchmark result")
    return out


# --------------------------------------------------------------------------- helpers


def fmt(v: float | None) -> str:
    if v is None:
        return "-"
    if not math.isfinite(v):
        return str(v)
    if v == int(v) and abs(v) < 1e9:
        return str(int(v))
    return f"{v:.3g}" if abs(v) >= 100 else f"{v:.4g}"


def gpu_details(result: dict) -> dict | None:
    d = result.get("details")
    g = d.get("gpu") if isinstance(d, dict) else None
    return g if isinstance(g, dict) else None


def adapter_name(result: dict) -> str | None:
    g = gpu_details(result)
    a = g.get("adapter") if g else None
    return a.get("name") if isinstance(a, dict) else None


def runner_os(result: dict) -> str | None:
    d = result.get("details")
    ci = d.get("ci") if isinstance(d, dict) else None
    return ci.get("runner_os") if isinstance(ci, dict) else None


def series_name(result: dict) -> str:
    """The directory a result is stored under: the machine, and for hosted runners the OS."""
    os_name = runner_os(result)
    return f"{result['machine']}-{os_name.lower()}" if os_name else str(result["machine"])


def lower_is_better(mid: str, unit: str, budgets: dict, entry: dict | None) -> bool:
    if entry and entry.get("better"):
        return entry["better"] == "lower"
    row = budgets.get(mid)
    if row:
        return row["op"] in ("<", "<=")
    return unit not in HIGHER_BETTER_UNITS


def gate_entry(mid: str, gate: dict) -> dict | None:
    for e in gate["pr_metric"]:
        if fnmatch.fnmatchcase(mid, e["match"]):
            return e
    return None


def is_noisy(result: dict) -> bool:
    return any(
        m["id"].endswith("_host_jitter_ratio")
        and isinstance(m["value"], (int, float))
        and m["value"] > JITTER_LIMIT
        for m in result["metrics"]
    )


# --------------------------------------------------------------------------- relative gate


def classify(
    base: float | None, cur: float | None, *, lower: bool, tol: float, floor: float, noisy: bool = False
) -> tuple[str, float | None]:
    """How `cur` stands against `base`. Returns (status, signed fraction; positive = worse).

    A regression needs BOTH a relative change above `tol` (exactly `tol` passes) and an absolute
    change of at least `floor`. On a busy machine (`noisy`) it is INCONCLUSIVE, not a failure.
    No baseline (first run, new metric) is never a failure."""
    if cur is None or isinstance(cur, bool) or not isinstance(cur, (int, float)) or not math.isfinite(cur):
        return INVALID, None
    if base is None or not isinstance(base, (int, float)) or not math.isfinite(base):
        return NO_BASELINE, None
    worse = (cur - base) if lower else (base - cur)
    if base == 0:
        frac = math.inf if worse > 0 else (-math.inf if worse < 0 else 0.0)
    else:
        frac = worse / abs(base)
    if worse > 0 and frac > tol + 1e-12 and worse >= floor:
        return (INCONCLUSIVE if noisy else REGRESSED), frac
    if worse < 0 and -frac > tol + 1e-12 and -worse >= floor:
        return IMPROVED, frac
    return OK, frac


def comparable(base: dict, cur: dict) -> str | None:
    """None when `base` may be compared with `cur`, else why not. A comparison across machines,
    runner OSes or adapters would measure the machine, not the change."""
    if base["machine"] != cur["machine"]:
        return f"baseline is from machine `{base['machine']}`, this run is `{cur['machine']}`"
    b_os, c_os = runner_os(base), runner_os(cur)
    if b_os and c_os and b_os != c_os:
        return f"baseline ran on {b_os}, this run on {c_os}"
    b_ad, c_ad = adapter_name(base), adapter_name(cur)
    if b_ad and c_ad and b_ad != c_ad:
        return f"baseline adapter `{b_ad}`, this run's `{c_ad}`"
    return None


def compare(baselines: list[dict], currents: list[dict], gate: dict, budgets: dict) -> dict:
    """The pull-request gate: every gated metric of `currents` against the baseline result of the
    same suite. Returns {rows, notes, failed}."""
    rows: list[dict] = []
    notes: list[str] = []
    tol_default = float(gate["tolerance"])
    seen: set[str] = set()
    for cur in currents:
        suite = cur.get("suite")
        base = next((b for b in baselines if b.get("suite") == suite and b["machine"] == cur["machine"]), None)
        why = None
        if base is None:
            notes.append(f"suite `{suite}`: no baseline (first run, or none stored for this runner): nothing to compare")
        else:
            why = comparable(base, cur)
            if why:
                notes.append(f"suite `{suite}`: baseline not comparable ({why}): nothing to compare")
        noisy = is_noisy(cur)
        if noisy:
            notes.append(f"suite `{suite}`: the machine was busy (a host jitter ratio is above {JITTER_LIMIT}): regressions are inconclusive")
        base_by_id = {m["id"]: m for m in base["metrics"]} if base and not why else {}
        cur_ids = set()
        for m in cur["metrics"]:
            entry = gate_entry(m["id"], gate)
            if entry is None:
                continue
            if m["id"] in seen:
                raise BenchError(f"metric `{m['id']}` appears in two result files")
            seen.add(m["id"])
            cur_ids.add(m["id"])
            b = base_by_id.get(m["id"])
            row = {"id": m["id"], "unit": m["unit"], "base": b["value"] if b else None, "cur": m["value"], "suite": suite, "note": ""}
            if b and b["unit"] != m["unit"]:
                row.update(status=UNIT_CHANGED, frac=None, note=f"unit `{b['unit']}` -> `{m['unit']}`")
            else:
                lower = lower_is_better(m["id"], m["unit"], budgets, entry)
                tol = float(entry.get("tolerance", tol_default))
                floor = float(gate["floor"].get(m["unit"], 0.0))
                status, frac = classify(b["value"] if b else None, m["value"], lower=lower, tol=tol, floor=floor, noisy=noisy)
                row.update(status=status, frac=frac)
                if status == NO_BASELINE and b is None and base is not None and not why:
                    row["note"] = "new metric"
            rows.append(row)
        for mid, b in base_by_id.items():
            if mid not in cur_ids and gate_entry(mid, gate) is not None:
                rows.append({"id": mid, "unit": b["unit"], "base": b["value"], "cur": None, "suite": suite, "status": MISSING, "frac": None, "note": "in the baseline, not measured now"})
    rows.sort(key=lambda r: (r["status"] not in RELATIVE_FAILURES, r["status"] != INCONCLUSIVE, r["id"]))
    failed = [r for r in rows if r["status"] in RELATIVE_FAILURES]
    return {"rows": rows, "notes": notes, "failed": failed, "tolerance": tol_default}


WORDS = {
    OK: "ok", IMPROVED: "improved", REGRESSED: "REGRESSED", INCONCLUSIVE: "inconclusive (busy machine)",
    NO_BASELINE: "no baseline", MISSING: "NOT MEASURED", INVALID: "INVALID VALUE", UNIT_CHANGED: "UNIT CHANGED",
}


def percent(frac: float | None) -> str:
    if frac is None:
        return "-"
    if not math.isfinite(frac):
        return "from 0"
    return f"{-frac * 100:.1f}% better" if frac < 0 else f"{frac * 100:.1f}% worse"


def render_markdown(report: dict, ctx: dict) -> str:
    rows, failed = report["rows"], report["failed"]
    tol = report["tolerance"] * 100
    if failed:
        head = f"**Benchmark gate: FAILED.** {len(failed)} metric(s) are worse than main by more than {tol:g}%."
    elif not rows:
        head = "**Benchmark gate: nothing to compare.** No gated metric was measured."
    elif all(r["status"] == NO_BASELINE for r in rows):
        head = "**Benchmark gate: passed, but nothing was compared** (no baseline yet for this runner)."
    else:
        head = f"**Benchmark gate: passed.** No gated metric is worse than main by more than {tol:g}%."
    lines = [MARKER, "### Benchmarks against main", "", head, ""]
    if rows:
        lines += ["| Metric | Main | This PR | Change | Result |", "|---|---:|---:|---:|---|"]
        for r in rows:
            result = WORDS[r["status"]] + (f" ({r['note']})" if r["note"] else "")
            lines.append(f"| `{r['id']}` | {fmt(r['base'])} {r['unit']} | {fmt(r['cur'])} {r['unit']} | {percent(r['frac'])} | {result} |")
        lines.append("")
    for n in report["notes"]:
        lines.append(f"- {n}")
    if ctx:
        bits = [f"{k} `{v}`" for k, v in ctx.items() if v]
        lines += ["", "<sub>" + ", ".join(bits) + ". Hosted runners are shared machines: the gate compares a relative change, never a budget.</sub>"]
    return "\n".join(lines) + "\n"


# --------------------------------------------------------------------------- absolute (nightly)


def verify_machine(result: dict, machines: dict, gate: dict) -> list[str]:
    """Why `result` cannot be taken as measured on the machine it is labelled with ([] = proven)."""
    mid = result["machine"]
    reg = machines.get(mid)
    if reg is None:
        return [f"machine `{mid}` is not in bench/machines.toml: not a reference machine, so no evidence for a budget"]
    if result.get("suite") not in gate["gpu_suites"]:  # load_gate guarantees the list is not empty
        return []
    g = gpu_details(result)
    if g is None:
        return [f"the result carries no `details.gpu`: nothing says which adapter measured it, so it cannot be labelled `{mid}`"]
    problems: list[str] = []
    want = reg.get("bench_gpu")
    if want and not g.get("requested"):
        problems.append(f"CUTWEAVE_GPU was not set (this machine pins `{want}`): the engine chose the adapter itself")
    adapter = g.get("adapter")
    if not isinstance(adapter, dict):
        return problems + ["the engine opened no adapter (it rendered on the CPU)"]
    if g.get("renders_on") not in (None, "gpu") or adapter.get("software"):
        problems.append(f"it ran on a software renderer (`{adapter.get('name')}`)")
    forced = reg.get("adapter_forced")
    if forced and forced.lower() not in str(adapter.get("name", "")).lower():
        problems.append(f"adapter `{adapter.get('name')}` is not the one `{mid}` is defined with (`{forced}`)")
    dev = reg.get("bench_device_type")
    if dev and adapter.get("device_type") != dev:
        problems.append(f"adapter is a {adapter.get('device_type')}, `{mid}` needs a {dev}")
    if g.get("degraded"):
        problems.append(f"the engine degraded during the run: {g['degraded']}")
    return problems


def op_holds(op: str, value: float, limit: float) -> bool:
    return {"<": value < limit, "<=": value <= limit, ">=": value >= limit, ">": value > limit}[op]


def known_miss_for(known: list[dict], mid: str, machine: str) -> dict | None:
    return next((k for k in known if k["id"] == mid and k["machine"] == machine), None)


def finding(kind: str, mid: str, machine: str, message: str, title: str | None = None, **extra) -> dict:
    return {"kind": kind, "id": mid, "machine": machine, "message": message, "title": title or message, **extra}


def absolute(results: list[dict], budgets: dict, machines: dict, known: list[dict], gate: dict, today: str | None = None) -> dict:
    """The nightly check. Returns {findings, failed}. Every failure has a `title` that names the
    offending metric, for the check's annotation."""
    today = today or _date.today().isoformat()
    findings: list[dict] = []
    measured: dict[str, set[str]] = {}
    for res in results:
        machine = res["machine"]
        problems = verify_machine(res, machines, gate)
        if problems:
            for text in problems:
                findings.append(finding(WRONG_MACHINE, f"suite:{res.get('suite')}", machine, f"{res.get('suite')} on `{machine}`: {text}", title=f"WRONG MACHINE: {res.get('suite')} result labelled {machine}: {text}"))
            continue  # nothing of an unproven result is judged
        measured.setdefault(machine, set()).update(m["id"] for m in res["metrics"])
        for m in res["metrics"]:
            row = budgets.get(m["id"])
            if row is None:
                continue
            if machine not in row["machine_scope"] and "any" not in row["machine_scope"]:
                findings.append(finding(SKIPPED, m["id"], machine, f"budget is scoped to {row['machine_scope']}"))
                continue
            limit = f"{row['op']} {fmt(row['value'])} {row['unit']}"
            shown = f"{fmt(m['value'])} {m['unit']}"
            if m["unit"] != row["unit"]:
                findings.append(finding(FAIL, m["id"], machine, f"{m['id']}: unit `{m['unit']}` but the budget is in `{row['unit']}`", title=f"OVER BUDGET: {m['id']}: wrong unit {m['unit']} (budget in {row['unit']})"))
                continue
            kn = known_miss_for(known, m["id"], machine)
            if op_holds(row["op"], float(m["value"]), float(row["value"])):
                if kn:
                    findings.append(finding(NOW_PASSING, m["id"], machine, f"{m['id']} = {shown} passes ({limit}); remove it from bench/known-misses.toml (issue #{kn['issue']})", value=m["value"], issue=kn["issue"]))
                else:
                    findings.append(finding(PASS, m["id"], machine, f"{m['id']} = {shown} ({limit})", value=m["value"], limit=limit))
                continue
            if kn is None:
                findings.append(finding(FAIL, m["id"], machine, f"{m['id']} = {shown} misses its budget ({limit}) on {machine}", title=f"OVER BUDGET: {m['id']} = {shown} (need {limit}) on {machine}", value=m["value"], limit=limit))
                continue
            worse_than_ceiling = (float(m["value"]) > float(kn["ceiling"])) if row["op"] in ("<", "<=") else (float(m["value"]) < float(kn["ceiling"]))
            if worse_than_ceiling:
                findings.append(finding(BEYOND_KNOWN, m["id"], machine, f"{m['id']} = {shown} is worse than the known miss of #{kn['issue']} (ceiling {fmt(kn['ceiling'])} {m['unit']}, budget {limit})", title=f"WORSE THAN KNOWN MISS #{kn['issue']}: {m['id']} = {shown} (ceiling {fmt(kn['ceiling'])}, need {limit}) on {machine}", value=m["value"], limit=limit, issue=kn["issue"]))
            else:
                overdue = kn.get("review_by") and str(kn["review_by"]) < today
                findings.append(finding(KNOWN_MISS, m["id"], machine, f"{m['id']} = {shown} misses its budget ({limit}); known, tracked in #{kn['issue']}" + (" (review overdue)" if overdue else ""), title=f"KNOWN MISS #{kn['issue']}: {m['id']} = {shown} (need {limit}) on {machine}", value=m["value"], limit=limit, issue=kn["issue"], overdue=bool(overdue)))
    for machine, cfg in gate["nightly"].items():
        if machine not in {r["machine"] for r in results}:
            continue
        for mid in cfg.get("expect", []):
            if mid not in measured.get(machine, set()):
                findings.append(finding(NOT_MEASURED, mid, machine, f"{mid} was not measured on {machine}", title=f"NOT MEASURED: {mid} on {machine}"))
    failed = [f for f in findings if f["kind"] in ABSOLUTE_FAILURES]
    return {"findings": findings, "failed": failed}


def escape_annotation(text: str, prop: bool = False) -> str:
    text = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
    return text.replace(":", "%3A").replace(",", "%2C") if prop else text


def annotations(report: dict) -> list[str]:
    out = []
    for f in report["findings"]:
        if f["kind"] in ABSOLUTE_FAILURES:
            level = "error"
        elif f["kind"] in (KNOWN_MISS, NOW_PASSING):
            level = "warning"
        else:
            continue
        out.append(f"::{level} title={escape_annotation(f['title'], True)}::{escape_annotation(f['message'])}")
    return out


def render_absolute_markdown(report: dict) -> str:
    f = report["findings"]
    count = lambda *kinds: sum(1 for x in f if x["kind"] in kinds)  # noqa: E731
    lines = ["### Nightly benchmarks against the budgets", ""]
    if report["failed"]:
        lines.append("**FAILED**: " + "; ".join(x["title"] for x in report["failed"]))
    else:
        lines.append("**Passed.**")
    lines += ["", f"{count(PASS)} within budget, {count(KNOWN_MISS)} known misses, {count(FAIL, BEYOND_KNOWN, NOT_MEASURED, WRONG_MACHINE)} failures, {count(NOW_PASSING)} now passing.", ""]
    lines += ["| Metric | Machine | Result |", "|---|---|---|"]
    order = {k: i for i, k in enumerate([WRONG_MACHINE, FAIL, BEYOND_KNOWN, NOT_MEASURED, KNOWN_MISS, NOW_PASSING, PASS, SKIPPED, INFO])}
    for x in sorted(f, key=lambda x: (order.get(x["kind"], 99), x["id"])):
        if x["kind"] == SKIPPED:
            continue
        lines.append(f"| `{x['id']}` | {x['machine']} | {x['kind'].upper().replace('-', ' ')}: {x['message']} |")
    return "\n".join(lines) + "\n"


# --------------------------------------------------------------------------- stamp, store, env, validate, preflight


def stamp(path: Path, ci: dict) -> None:
    """Adds where a result came from (runner OS, run URL, ...) to its `details.ci`."""
    obj = load_result(path)
    obj.pop("_path", None)
    details = obj.get("details") if isinstance(obj.get("details"), dict) else {}
    details["ci"] = {**details.get("ci", {}), **{k: v for k, v in ci.items() if v}}
    obj["details"] = details
    Path(path).write_text(json.dumps(obj, indent=2) + "\n", encoding="utf-8", newline="\n")


def file_tag(path: Path, suite: str | None) -> str:
    """What names a result in storage: the file's own name without its leading date (the harness
    writes `{date}.{command}.json`, the nightly writes `playback-nested3.json`), else the suite."""
    stem = re.sub(r"^\d{4}-\d{2}-\d{2}\.?", "", Path(path).stem)
    return stem or suite or "result"


def store(files: list[Path], data: Path, also_baseline: bool, tag: str | None = None) -> list[Path]:
    """Copies results into the bench-data layout: history/{series}/{date}-{commit7}.{suite}.json
    (every run, kept) and, with `also_baseline`, baseline/{series}/{suite}.json (the latest of
    main). A second run of the same commit and name replaces its file. The name is `tag` (one
    file only) or `file_tag`: one suite may run in variants (`playback`, `playback-nested3`)."""
    if tag and len(files) != 1:
        raise BenchError("--tag names one file")
    written = []
    for f in files:
        r = load_result(f)
        series, suite = series_name(r), tag or file_tag(f, r.get("suite"))
        name = f"{r['date']}-{str(r['commit'])[:7]}.{suite}.json"
        targets = [data / "history" / series / name]
        if also_baseline:
            targets.append(data / "baseline" / series / f"{suite}.json")
        for t in targets:
            t.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(f, t)
            written.append(t)
    return written


def machine_env(machines: dict, mid: str) -> list[str]:
    m = machines.get(mid)
    if m is None:
        raise BenchError(f"`{mid}` is not in bench/machines.toml")
    if not m.get("bench_gpu"):
        raise BenchError(f"`{mid}` has no bench_gpu in bench/machines.toml")
    return [f"CUTWEAVE_BENCH_MACHINE={mid}", f"CUTWEAVE_GPU={m['bench_gpu']}"]


def validate(budgets: dict, machines: dict, gate: dict, known: list[dict]) -> list[str]:
    """Cross-file consistency of the gate's configuration; [] when sound."""
    errs = []
    for k in known:
        if k["id"] not in budgets:
            errs.append(f"known-misses: `{k['id']}` is not a row of budgets.toml")
        if k["machine"] not in machines:
            errs.append(f"known-misses: machine `{k['machine']}` is not in machines.toml")
        elif budgets.get(k["id"]) and k["machine"] not in budgets[k["id"]]["machine_scope"] and "any" not in budgets[k["id"]]["machine_scope"]:
            errs.append(f"known-misses: `{k['id']}` is not judged on `{k['machine']}` (machine_scope)")
        for need in ("issue", "ceiling"):
            if need not in k:
                errs.append(f"known-misses: `{k['id']}` has no `{need}`")
        row = budgets.get(k["id"])
        if row and "ceiling" in k:
            lower = row["op"] in ("<", "<=")
            if op_holds(row["op"], float(k["ceiling"]), float(row["value"])):
                errs.append(f"known-misses: the ceiling of `{k['id']}` is inside its budget: it excuses nothing")
            if "recorded" in k and ((float(k["recorded"]) > float(k["ceiling"])) if lower else (float(k["recorded"]) < float(k["ceiling"]))):
                errs.append(f"known-misses: `{k['id']}` was recorded past its own ceiling")
    for e in gate["pr_metric"]:
        if "match" not in e:
            errs.append("gate: a pr_metric without `match`")
        if e.get("better") not in (None, "lower", "higher"):
            errs.append(f"gate: `{e.get('match')}`: better must be `lower` or `higher`")
        for mid, row in budgets.items():
            if fnmatch.fnmatchcase(mid, e.get("match", "")) and not (row["machine_scope"] == ["any"]):
                errs.append(f"gate: pr_metric `{e['match']}` matches `{mid}`, a budget scoped to reference machines (hosted runners cannot measure it)")
    if not 0 < float(gate["tolerance"]) < 1:
        errs.append("gate: tolerance must be between 0 and 1")
    for mid, cfg in gate["nightly"].items():
        if mid not in machines:
            errs.append(f"gate: nightly machine `{mid}` is not in machines.toml")
        for eid in cfg.get("expect", []):
            if eid not in budgets:
                errs.append(f"gate: nightly {mid} expects `{eid}`, which budgets.toml does not have")
    for mid, m in machines.items():
        if m.get("status") != "tbd" and not m.get("bench_gpu"):
            errs.append(f"machines: `{mid}` has no bench_gpu")
    return errs


def playwright_cache() -> Path:
    env = os.environ.get("PLAYWRIGHT_BROWSERS_PATH")
    if env and env != "0":
        return Path(env)
    if sys.platform == "win32":
        return Path(os.environ.get("LOCALAPPDATA", str(Path.home()))) / "ms-playwright"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Caches" / "ms-playwright"
    return Path.home() / ".cache" / "ms-playwright"


def preflight(root: Path, electron: bool, playwright: bool) -> list[str]:
    """What a measured step needs on disk before it starts, so nothing is downloaded while a
    clock is running (#345: Electron fetches its binary lazily on first use)."""
    errs = []
    if electron:
        pkg = root / "apps" / "desktop" / "node_modules" / "electron"
        if not (pkg / "path.txt").is_file() or not (pkg / "dist").is_dir():
            errs.append(f"Electron is not installed ({pkg}: no path.txt / dist): run `node -e \"require('electron')\"` in apps/desktop in the setup step, before anything is measured")
    if playwright:
        cache = playwright_cache()
        if not (cache.is_dir() and any(cache.glob("chromium*"))):
            errs.append(f"Playwright's Chromium is not installed under {cache}: run `playwright install chromium` in the setup step")
    return errs


# --------------------------------------------------------------------------- command line


def _paths(opts: argparse.Namespace) -> dict:
    root = Path(opts.root)
    return {
        "budgets": Path(opts.budgets or root / "bench" / "budgets.toml"),
        "machines": Path(opts.machines or root / "bench" / "machines.toml"),
        "gate": Path(opts.gate or root / "bench" / "gate.toml"),
        "known": Path(opts.known_misses or root / "bench" / "known-misses.toml"),
    }


def _write(path: str | None, text: str) -> None:
    if path:
        Path(path).parent.mkdir(parents=True, exist_ok=True)
        Path(path).write_text(text, encoding="utf-8", newline="\n")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="bench-compare", description=__doc__.split("\n\n")[0])
    ap.add_argument("--root", default=str(ROOT), help="repository root (default: this checkout)")
    for flag in ("--budgets", "--machines", "--gate", "--known-misses"):
        ap.add_argument(flag, default=None)
    sub = ap.add_subparsers(dest="cmd", required=True)

    c = sub.add_parser("compare", help="pull-request gate: current results against the stored baseline")
    c.add_argument("--baseline", nargs="*", default=[], help="baseline result files or directories (none: first run)")
    c.add_argument("--current", nargs="+", required=True)
    c.add_argument("--markdown", help="write the PR comment here")
    c.add_argument("--json", help="write the machine-readable report here")
    c.add_argument("--context", action="append", default=[], metavar="KEY=VALUE", help="shown under the table (commit, runner)")

    a = sub.add_parser("absolute", help="nightly check: reference-machine results against the budgets")
    a.add_argument("--result", nargs="+", required=True)
    a.add_argument("--markdown")
    a.add_argument("--json")
    a.add_argument("--today", help="YYYY-MM-DD (for review_by; default today)")

    s = sub.add_parser("stamp", help="record where a result came from in details.ci")
    s.add_argument("files", nargs="+")
    for k in ("runner-os", "run-url", "event", "ref"):
        s.add_argument(f"--{k}")

    st = sub.add_parser("store", help="copy results into the bench-data layout")
    st.add_argument("files", nargs="+")
    st.add_argument("--data", required=True)
    st.add_argument("--baseline", action="store_true", help="also make them main's baseline")
    st.add_argument("--tag", help="file name for a suite that runs in variants (one file)")

    t = sub.add_parser("trend", help="generate the static trend page from a bench-data checkout")
    t.add_argument("--data", required=True)
    t.add_argument("--out", required=True)

    e = sub.add_parser("machine-env", help="print the environment a benchmark run on a machine needs")
    e.add_argument("machine")

    sub.add_parser("validate", help="check the gate's configuration files against each other")

    p = sub.add_parser("preflight", help="fail unless the downloads a measured step needs are already on disk")
    p.add_argument("--electron", action="store_true")
    p.add_argument("--playwright", action="store_true")

    opts = ap.parse_args(argv)
    try:
        return _run(opts)
    except BenchError as err:
        print(f"bench-compare: {err}", file=sys.stderr)
        return 2


def _run(opts: argparse.Namespace) -> int:
    cfg = _paths(opts)
    if opts.cmd == "compare":
        report = compare(load_results(opts.baseline), [r for r in load_results(opts.current)], load_gate(cfg["gate"]), load_budgets(cfg["budgets"]))
        ctx = dict(kv.split("=", 1) for kv in opts.context)
        md = render_markdown(report, ctx)
        _write(opts.markdown, md)
        _write(opts.json, json.dumps(report, indent=2, default=str) + "\n")
        print(md)
        for r in report["failed"]:
            print(f"::error title=BENCH REGRESSION: {escape_annotation(r['id'], True)} {escape_annotation(percent(r['frac']), True)}::{escape_annotation(WORDS[r['status']])}: {r['id']} {fmt(r['base'])} -> {fmt(r['cur'])} {r['unit']}")
        return 1 if report["failed"] else 0
    if opts.cmd == "absolute":
        results = load_results(opts.result)
        if not results:
            raise BenchError("no result files: a nightly with nothing measured is a failure, not a pass")
        report = absolute(results, load_budgets(cfg["budgets"]), load_machines(cfg["machines"]), load_known_misses(cfg["known"]), load_gate(cfg["gate"]), opts.today)
        md = render_absolute_markdown(report)
        _write(opts.markdown, md)
        _write(opts.json, json.dumps(report, indent=2, default=str) + "\n")
        print(md)
        for line in annotations(report):
            print(line)
        return 1 if report["failed"] else 0
    if opts.cmd == "stamp":
        for r in load_results(opts.files):  # files or directories; the round-trip histogram is skipped
            stamp(Path(r["_path"]), {"runner_os": opts.runner_os, "run_url": opts.run_url, "event": opts.event, "ref": opts.ref})
        return 0
    if opts.cmd == "store":
        for w in store([Path(r["_path"]) for r in load_results(opts.files)], Path(opts.data), opts.baseline, opts.tag):
            print(f"stored {w}")
        return 0
    if opts.cmd == "trend":
        import trend

        page = trend.build(Path(opts.data), load_budgets(cfg["budgets"]), load_machines(cfg["machines"]), load_known_misses(cfg["known"]), load_gate(cfg["gate"]))
        _write(opts.out, page)
        print(f"wrote {opts.out}")
        return 0
    if opts.cmd == "machine-env":
        print("\n".join(machine_env(load_machines(cfg["machines"]), opts.machine)))
        return 0
    if opts.cmd == "validate":
        errs = validate(load_budgets(cfg["budgets"]), load_machines(cfg["machines"]), load_gate(cfg["gate"]), load_known_misses(cfg["known"]))
        for err in errs:
            print(f"bench-compare validate: {err}", file=sys.stderr)
        return 1 if errs else 0
    if opts.cmd == "preflight":
        errs = preflight(Path(opts.root), opts.electron, opts.playwright)
        for err in errs:
            print(f"::error title=PREFLIGHT::{escape_annotation(err)}")
        return 1 if errs else 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
