# SPDX-License-Identifier: GPL-3.0-or-later
"""The static trend page (WP-2J.04): one self-contained HTML file, no scripts, no network.

It is read by a person deciding whether a change is acceptable, so it leads with the answer
(how many metrics are over budget or regressed, how many are known misses), then one card per
machine with the metrics that need a decision first, each with its trend and, where it has one,
its budget line. Metrics that are fine are collapsed under the card.

Input is a checkout of the `bench-data` branch (`history/{series}/{date}-{commit}.{suite}.json`
written by `bench_compare.py store`). `build` is a pure function of that tree, so it is tested
from fixture data.
"""

from __future__ import annotations

import html
import statistics
from pathlib import Path

import bench_compare as bc

WINDOW = 5  # previous points a latest value is compared with (their median)

# Severity: lower sorts first and is louder.
RED, AMBER, GOOD, QUIET = 0, 1, 2, 3


def load_history(data: Path) -> dict[str, list[dict]]:
    series: dict[str, list[dict]] = {}
    root = data / "history"
    if not root.is_dir():
        return series
    for d in sorted(p for p in root.iterdir() if p.is_dir()):
        results = [r for r in bc.load_results([d])]
        results.sort(key=lambda r: (r["date"], Path(r["_path"]).name))
        if results:
            series[d.name] = results
    return series


def metric_points(results: list[dict]) -> dict[str, list[dict]]:
    pts: dict[str, list[dict]] = {}
    for r in results:
        for m in r["metrics"]:
            if isinstance(m["value"], (int, float)):
                pts.setdefault(m["id"], []).append({"date": r["date"], "commit": str(r["commit"])[:7], "value": float(m["value"]), "unit": m["unit"], "suite": r.get("suite")})
    return pts


def judge(mid: str, pts: list[dict], machine: str, budgets: dict, known: list[dict], gate: dict, machines: dict) -> dict:
    """Status of the latest point of one metric: budget (reference machines) and trend."""
    latest, unit = pts[-1], pts[-1]["unit"]
    row = budgets.get(mid)
    entry = bc.gate_entry(mid, gate)
    in_scope = row is not None and machine in machines and ("any" in row["machine_scope"] or machine in row["machine_scope"]) and row["unit"] == unit
    lower = bc.lower_is_better(mid, unit, budgets, entry)
    out = {"id": mid, "unit": unit, "latest": latest, "pts": pts, "budget": None, "severity": QUIET, "chip": "info", "chip_class": "quiet", "delta": None, "known": None}
    prev = [p["value"] for p in pts[-1 - WINDOW:-1]]
    alarmed = in_scope or entry is not None
    if prev:
        base = statistics.median(prev)
        tol = float((entry or {}).get("tolerance", gate["tolerance"]))
        status, frac = bc.classify(base, latest["value"], lower=lower, tol=tol, floor=float(gate["floor"].get(unit, 0.0)))
        out["delta"] = (base, frac)
        if alarmed and status == bc.REGRESSED:
            out.update(severity=RED, chip=f"REGRESSED {bc.percent(frac)}", chip_class="red")
        elif alarmed and status == bc.IMPROVED:
            out.update(severity=GOOD, chip=f"improved {bc.percent(frac)}", chip_class="green")
    if in_scope:
        out["budget"] = {"op": row["op"], "value": float(row["value"]), "text": f"{row['op']} {bc.fmt(row['value'])} {row['unit']}"}
        if bc.op_holds(row["op"], latest["value"], float(row["value"])):
            if out["severity"] > GOOD:
                out.update(severity=GOOD, chip="within budget", chip_class="green")
        else:
            kn = bc.known_miss_for(known, mid, machine)
            if kn is None:
                out.update(severity=RED, chip="OVER BUDGET", chip_class="red")
            else:
                ceiling = float(kn["ceiling"])
                beyond = latest["value"] > ceiling if lower else latest["value"] < ceiling
                out["known"] = kn
                if beyond:
                    out.update(severity=RED, chip=f"WORSE THAN KNOWN MISS #{kn['issue']}", chip_class="red")
                elif out["severity"] > AMBER:
                    out.update(severity=AMBER, chip=f"KNOWN MISS #{kn['issue']}", chip_class="amber")
    elif entry is not None and out["severity"] > GOOD:
        out.update(severity=GOOD, chip="steady" if len(pts) > 1 else "first run", chip_class="green")
    return out


def sparkline(j: dict) -> str:
    w, h, pad = 170, 34, 4
    vals = [p["value"] for p in j["pts"]][-40:]
    lo, hi = min(vals), max(vals)
    if j["budget"]:
        lo, hi = min(lo, j["budget"]["value"]), max(hi, j["budget"]["value"])
    span = (hi - lo) or 1.0

    def y(v: float) -> float:
        return h - pad - (v - lo) / span * (h - 2 * pad) if hi != lo else h / 2

    def x(i: int) -> float:
        return pad + (w - 2 * pad) * (i / (len(vals) - 1) if len(vals) > 1 else 0.5)

    parts = [f'<svg class="spark" viewBox="0 0 {w} {h}" width="{w}" height="{h}" role="img" aria-label="trend of {html.escape(j["id"])}">']
    if j["budget"]:
        by = y(j["budget"]["value"])
        parts.append(f'<line class="budget" x1="0" x2="{w}" y1="{by:.1f}" y2="{by:.1f}"/>')
    if len(vals) > 1:
        pts = " ".join(f"{x(i):.1f},{y(v):.1f}" for i, v in enumerate(vals))
        parts.append(f'<polyline class="line" points="{pts}"/>')
    parts.append(f'<circle class="dot {j["chip_class"]}" cx="{x(len(vals) - 1):.1f}" cy="{y(vals[-1]):.1f}" r="3.2"/>')
    parts.append("</svg>")
    return "".join(parts)


def row_html(j: dict) -> str:
    latest = j["latest"]
    delta = "-"
    if j["delta"]:
        base, frac = j["delta"]
        delta = f"{bc.percent(frac)} vs median {bc.fmt(base)}" if frac is not None else "-"
    kn = j["known"]
    chip = html.escape(j["chip"])
    if kn:
        chip += f'<span class="why">{html.escape(kn.get("note", ""))}</span>'
    return (
        f'<tr class="{j["chip_class"]}"><th scope="row">{html.escape(j["id"])}</th>'
        f'<td class="num">{bc.fmt(latest["value"])} <span class="unit">{html.escape(j["unit"])}</span></td>'
        f'<td class="num">{html.escape(j["budget"]["text"]) if j["budget"] else "-"}</td>'
        f'<td class="num">{html.escape(delta)}</td>'
        f"<td>{sparkline(j)}</td>"
        f'<td><span class="chip {j["chip_class"]}">{chip}</span></td></tr>'
    )


TABLE_HEAD = '<table><thead><tr><th>Metric</th><th class="num">Latest</th><th class="num">Budget</th><th class="num">Change</th><th>Trend</th><th>Status</th></tr></thead><tbody>'


def machine_line(results: list[dict]) -> str:
    for r in reversed(results):
        g = bc.gpu_details(r)
        if g and isinstance(g.get("adapter"), dict):
            a = g["adapter"]
            req = g.get("requested")
            return f"Adapter that ran: {a.get('name')} ({a.get('backend')}, {a.get('device_type')}); CUTWEAVE_GPU={req or 'unset'}"
    os_name = bc.runner_os(results[-1])
    return f"Hosted runner{f' ({os_name})' if os_name else ''}, software rendering" if results[-1]["machine"].startswith("ci-") else "No adapter recorded by these suites"


def card(name: str, results: list[dict], budgets: dict, known: list[dict], gate: dict, machines: dict) -> tuple[str, dict]:
    machine = results[-1]["machine"]
    problems = []
    for suite in sorted({r.get("suite") for r in results if r.get("suite")}):
        latest = [r for r in results if r.get("suite") == suite][-1]
        problems += [f"{suite}: {p}" for p in bc.verify_machine(latest, machines, gate)] if machine in machines else []
    # A result that cannot be proven to come from its machine is shown as such and not judged.
    metrics = {} if problems else metric_points(results)
    judged = sorted((judge(mid, pts, machine, budgets, known, gate, machines) for mid, pts in metrics.items()), key=lambda j: (j["severity"], j["id"]))
    attention = [j for j in judged if j["severity"] <= AMBER]
    rest = [j for j in judged if j["severity"] > AMBER]
    counts = {"red": sum(j["severity"] == RED for j in judged), "amber": sum(j["severity"] == AMBER for j in judged), "ok": len(rest), "problems": len(problems)}
    last = results[-1]
    out = [f'<section class="card"><header><h2>{html.escape(name)}</h2><p class="meta">{html.escape(machine_line(results))}</p>',
           f'<p class="meta">Latest run {html.escape(last["date"])}, commit {html.escape(str(last["commit"])[:7])}; {len(results)} run(s) kept.</p></header>']
    for p in problems:
        out.append(f'<p class="banner red"><strong>Not proven to be this machine.</strong> {html.escape(p)}. Its figures are not judged.</p>')
    if attention:
        out.append(f'<h3>Needs a decision ({len(attention)})</h3>{TABLE_HEAD}' + "".join(row_html(j) for j in attention) + "</tbody></table>")
    elif not problems:
        out.append('<p class="calm">Nothing here is over budget or worse than its recent runs.</p>')
    if rest:
        out.append(f'<details><summary>{len(rest)} other metric(s)</summary>{TABLE_HEAD}' + "".join(row_html(j) for j in rest) + "</tbody></table></details>")
    out.append("</section>")
    return "".join(out), counts


CSS = """
:root{--bg:#e7e7e7;--card:#f4f4f4;--ink:#161616;--mute:#555;--line:#cfcfcf;--red:#c2332b;--amber:#a8560f;--green:#1f7f4a;--accent:#8a5800;--chip:#e3e3e3}
@media (prefers-color-scheme:dark){:root:not([data-theme="light"]){--bg:#111;--card:#181818;--ink:#ececec;--mute:#a0a0a0;--line:#2f2f2f;--red:#f0625a;--amber:#f0903f;--green:#58c08b;--accent:#f2b33d;--chip:#2a2a2a}}
:root[data-theme="dark"]{--bg:#111;--card:#181818;--ink:#ececec;--mute:#a0a0a0;--line:#2f2f2f;--red:#f0625a;--amber:#f0903f;--green:#58c08b;--accent:#f2b33d;--chip:#2a2a2a}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}
main{max-width:1100px;margin:0 auto;padding:24px 16px 64px}
h1{margin:0 0 4px;font-size:1.5rem}h2{margin:0;font-size:1.15rem}h3{margin:20px 0 8px;font-size:.95rem}
.lede{margin:0 0 20px;color:var(--mute)}
.verdict{border-left:6px solid var(--green);background:var(--card);padding:14px 16px;margin:0 0 24px;border-radius:6px}
.verdict.red{border-color:var(--red)}.verdict.amber{border-color:var(--amber)}
.verdict strong{font-size:1.1rem}.verdict ul{margin:6px 0 0;padding-left:20px}
.card{background:var(--card);border:1px solid var(--line);border-radius:8px;padding:16px;margin:0 0 20px;overflow-x:auto}
.meta{margin:2px 0;color:var(--mute);font-size:.85rem}
table{border-collapse:collapse;width:100%;min-width:760px}th,td{padding:7px 8px;border-top:1px solid var(--line);text-align:left;vertical-align:middle}
thead th{border-top:0;font-size:.75rem;text-transform:uppercase;letter-spacing:.04em;color:var(--mute)}
tbody th{font-weight:600;font-family:ui-monospace,Consolas,monospace;font-size:.82rem}
.num{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}.unit{color:var(--mute)}
.chip{display:inline-block;padding:2px 8px;border-radius:999px;background:var(--chip);font-size:.78rem;font-weight:600;color:var(--ink)}
.chip.red{background:var(--red);color:#fff}.chip.amber{background:var(--amber);color:#fff}.chip.green{color:var(--green)}
.why{display:block;font-weight:400;font-size:.75rem;opacity:.9;max-width:34ch;white-space:normal}
tr.red th{box-shadow:inset 4px 0 var(--red)}tr.amber th{box-shadow:inset 4px 0 var(--amber)}
.spark{display:block;overflow:visible}.spark .line{fill:none;stroke:var(--mute);stroke-width:1.6}
.spark .budget{stroke:var(--accent);stroke-dasharray:4 3;stroke-width:1}
.spark .dot{fill:var(--mute)}.spark .dot.red{fill:var(--red)}.spark .dot.amber{fill:var(--amber)}.spark .dot.green{fill:var(--green)}
.banner{padding:8px 12px;border-radius:6px;border:1px solid var(--red);color:var(--red)}
.calm{color:var(--green);font-weight:600}details{margin-top:14px}summary{cursor:pointer;color:var(--mute)}
footer{color:var(--mute);font-size:.8rem;margin-top:28px}
"""


def build(data: Path, budgets: dict, machines: dict, known: list[dict], gate: dict) -> str:
    history = load_history(data)
    cards, totals = [], {"red": 0, "amber": 0, "ok": 0, "problems": 0}
    lines_red: list[str] = []
    for name, results in sorted(history.items()):
        html_card, counts = card(name, results, budgets, known, gate, machines)
        cards.append((counts, html_card))
        for k in totals:
            totals[k] += counts[k]
    cards.sort(key=lambda c: (-(c[0]["red"] + c[0]["problems"]), -c[0]["amber"]))
    newest = max((r["date"] for rs in history.values() for r in rs), default="no data")
    if not history:
        verdict = '<div class="verdict amber"><strong>No benchmark results stored yet.</strong><br>The first run on main creates the baseline.</div>'
    else:
        cls = "red" if (totals["red"] or totals["problems"]) else ("amber" if totals["amber"] else "")
        head = (f"{totals['red']} metric(s) over budget or worse than their recent runs" if totals["red"]
                else "No metric is over budget or has regressed")
        extra = []
        if totals["problems"]:
            extra.append(f"{totals['problems']} result(s) could not be proven to come from the machine they are labelled with")
        if totals["amber"]:
            extra.append(f"{totals['amber']} known miss(es), tracked in their issues and not counted as failures")
        verdict = f'<div class="verdict {cls}"><strong>{html.escape(head)}.</strong>' + ("<ul>" + "".join(f"<li>{html.escape(e)}</li>" for e in extra) + "</ul>" if extra else "") + "</div>"
    return (
        '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
        "<title>Cutweave benchmarks</title><style>" + CSS + "</style></head><body><main>"
        f'<h1>Cutweave benchmarks</h1><p class="lede">Latest data {html.escape(newest)}. Red needs a decision; amber is a known, tracked miss.</p>'
        + verdict + "".join(c[1] for c in cards)
        + "<footer>Budgets: bench/budgets.toml. Known misses: bench/known-misses.toml. A pull request fails when a gated metric is more than "
        f"{float(gate['tolerance']) * 100:g}% worse than main. The dashed line in a trend is the budget; the dot is the latest run, "
        "and is coloured when that run needs a decision.</footer></main></body></html>\n"
    )
