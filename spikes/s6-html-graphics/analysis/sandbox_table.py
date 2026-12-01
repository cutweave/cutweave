# SPDX-License-Identifier: GPL-3.0-or-later
"""Markdown tables from results/sandbox.json (src/sandbox.mjs).

    python -I analysis/sandbox_table.py

Per probe case: what the page saw under the full configuration, per renderer. Per layer
configuration: what reached the canary (the ground truth for the network cases) and what the
host logged. Watchdogs: how a runaway page ended and when.
"""

import json
import pathlib
import sys

SPIKE = pathlib.Path(__file__).resolve().parent.parent


def main():
    s = json.loads((SPIKE / "results" / "sandbox.json").read_text(encoding="utf-8"))
    probes = s["probes"]
    renderers = list(dict.fromkeys(p["renderer"] for p in probes))
    full = {p["renderer"]: p for p in probes if p["variant"] == "full" and p["pass"] == 1}
    names = [c["name"] for c in full[renderers[0]]["cases"]]
    label = {"chrome": "chrome-headless-shell (CDP)", "electron": "Electron harness (protocol.handle)", "electroncdp": "Electron (CDP driver)"}
    print("| Case | " + " | ".join(label.get(r, r) for r in renderers) + " |")
    print("|---|" + "---|" * len(renderers))
    for n in names:
        cells = []
        for r in renderers:
            c = next((c for c in full[r]["cases"] if c["name"] == n), None)
            if not c:
                cells.append("not run")
                continue
            d = c["detail"].replace("|", "/").replace("\n", " ")[:70]
            cells.append(f"{c['outcome']}: {d}")
        print(f"| `{n}` | " + " | ".join(cells) + " |")
    print()
    print("| Renderer | Layers | Reached the canary | Requests refused and logged | Dialogs dismissed | Windows refused | Permission prompts refused | Downloads refused | CSP reports |")
    print("|---|---|---|---|---|---|---|---|---|")
    for p in probes:
        hits = {}
        for h in p["canary"]:
            hits[h["proto"]] = hits.get(h["proto"], 0) + 1
        hit = ", ".join(f"{k} x{v}" for k, v in hits.items()) or "nothing"
        win = sum(1 for t in p["targets"] if t["type"] in ("page", "window.open"))
        print(f"| {label.get(p['renderer'], p['renderer'])} | {p['variant']}{' (2nd run)' if p['pass'] == 2 else ''} | {hit} | {len(p['blocked'])} | {len(p['dialogs'])} | {win} | {len(p['permissions'])} | {len(p['downloads'])} | {p['csp']} |")
    print()
    print("| Renderer | Page | Ended by | After (ms) | Peak private MB | Notes |")
    print("|---|---|---|---|---|---|")
    for w in s["watchdogs"]:
        wd = w["watchdog"] or {}
        gone = w["rendererGone"]
        if gone:
            how, at = "renderer crashed (V8 heap limit, 512 MB)", gone["at"]
        elif wd.get("kind") == "memory":
            how, at = f"memory watchdog (tree private bytes > 2048 MB, read {wd.get('private_mb')} MB)", wd.get("at_ms")
        elif wd.get("kind") == "time":
            how, at = "frame-time watchdog", wd.get("at")
        elif wd.get("kind") == "load-time":
            how, at = "load-time watchdog", wd.get("at")
        else:
            how, at = "?", None
        mem = (w["memory"] or {}).get("peak_private_mb")
        print(f"| {label.get(w['renderer'], w['renderer'])} | {w['comp']} | {how} | {at} | {mem} | {w['failure'][:80]} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
