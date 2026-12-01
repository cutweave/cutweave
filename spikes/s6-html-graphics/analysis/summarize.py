# SPDX-License-Identifier: GPL-3.0-or-later
"""Summarises results/raw/bench-*.json into results/bench.json and prints Markdown tables.

    python -I analysis/summarize.py

Speed: capture fps (seek + capture, frames kept in memory), end-to-end fps (spawn to a finished
ProRes 4444 file), cold start (spawn to the first frame being seekable), peak memory of the
process tree. Determinism: PNG hashes of every frame compared across two processes and against
a third process that rendered the frames in a shuffled order. Cross-renderer: every 15th frame
compared pixel by pixel against chrome-headless-shell screenshot capture.
"""

import json
import pathlib
import sys

import numpy as np
from PIL import Image

SPIKE = pathlib.Path(__file__).resolve().parent.parent
RAW = SPIKE / "results" / "raw"
XR = SPIKE / "out" / "xr"
COMPS = ["lower-third", "chart", "heavy"]


def load(name):
    p = RAW / f"{name}.json"
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else None


def configs():
    seen = []
    for p in sorted(RAW.glob("bench-*-speed.json")):
        key = p.name[len("bench-"):-len("-speed.json")]
        seen.append(key)
    return seen


def split(key):
    # <r>-<mode>[-gpu]-<comp>-<size>
    parts = key.split("-")
    size = parts[-1]
    rest = parts[:-1]
    comp = None
    for c in COMPS:
        cp = c.split("-")
        if rest[-len(cp):] == cp:
            comp = c
            rest = rest[: -len(cp)]
            break
    gpu = rest[-1] == "gpu"
    if gpu:
        rest = rest[:-1]
    return rest[0], "-".join(rest[1:]), gpu, comp, size


def compare_hashes(a, b):
    if not a or not b or a.get("failure") or b.get("failure"):
        return None
    ha, hb = a["hashes"], b["hashes"]
    common = [k for k in ha if k in hb]
    diff = [int(k) for k in common if ha[k] != hb[k]]
    return {"frames": len(common), "differ": len(diff), "first": sorted(diff)[:8]}


def pixel_diff(dir_a, dir_b):
    rows = []
    for fa in sorted(dir_a.glob("f*.png")):
        fb = dir_b / fa.name
        if not fb.exists():
            continue
        a = np.asarray(Image.open(fa).convert("RGBA")).astype(np.int16)
        try:
            b = np.asarray(Image.open(fb).convert("RGBA")).astype(np.int16)
        except Exception:  # noqa: BLE001 - an empty or broken frame is a result, not a crash
            rows.append((fa.name, None, None))
            continue
        if a.shape != b.shape:
            rows.append((fa.name, None, None))
            continue
        d = np.abs(a - b).max(axis=2)
        rows.append((fa.name, int(d.max()), int((d > 0).sum())))
    if not rows:
        return None
    same = sum(1 for _, m, _ in rows if m == 0)
    broken = sum(1 for _, m, _ in rows if m is None)
    worst = max((m for _, m, _ in rows if m is not None), default=None)
    px = max((n for _, _, n in rows if n is not None), default=None)
    return {"frames": len(rows), "identical": same, "unreadable_or_wrong_size": broken, "max_channel_diff": worst, "max_pixels_differing": px}


def main():
    out = {"speed": [], "determinism": [], "cross": []}
    for key in configs():
        r, mode, gpu, comp, size = split(key)
        s = load(f"bench-{key}-speed")
        e = load(f"bench-{key}-e2e")
        again = load(f"bench-{key}-again")
        shuf = load(f"bench-{key}-shuffle")
        row = {
            "renderer": r, "mode": mode, "gpu": gpu, "comp": comp, "size": size,
            "failure": (s or {}).get("failure"),
            "capture_fps": (s or {}).get("captureFps"),
            "seek_ms_p50": ((s or {}).get("seekMs") or {}).get("p50"),
            "capture_ms_p50": ((s or {}).get("captureMs") or {}).get("p50"),
            "capture_ms_p95": ((s or {}).get("captureMs") or {}).get("p95"),
            "cold_start_ms": None,
            "peak_ws_mb": ((s or {}).get("memory") or {}).get("peak_ws_mb"),
            "peak_private_mb": ((s or {}).get("memory") or {}).get("peak_private_mb"),
            "e2e_fps": (e or {}).get("endToEndFps"),
            "e2e_ms": (e or {}).get("endToEndMs"),
            "e2e_bytes": (e or {}).get("encodeBytes"),
        }
        if s and s.get("coldStartMs"):
            cs = s["coldStartMs"]
            row["cold_start_ms"] = cs.get("spawnToReady") or cs.get("ready")
        out["speed"].append(row)
        out["determinism"].append({
            "renderer": r, "mode": mode, "gpu": gpu, "comp": comp, "size": size,
            "across_processes": compare_hashes(s, again),
            "shuffled_order": compare_hashes(s, shuf),
        })
        ref = XR / f"bench-chrome-screenshot-{comp}-{size}"
        mine = XR / f"bench-{key}"
        if mine.exists() and ref.exists() and mine != ref:
            out["cross"].append({"renderer": r, "mode": mode, "gpu": gpu, "comp": comp, "size": size,
                                 "vs_chrome_screenshot_sw": pixel_diff(ref, mine)})
    (SPIKE / "results" / "bench.json").write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8", newline="\n")

    def name(x):
        return f"{x['renderer']} {x['mode']}{' GPU' if x['gpu'] else ''}"

    print("| Renderer | Composition | Size | Capture fps | Seek p50 ms | Capture p50 / p95 ms | End-to-end fps | Cold start ms | Peak WS / private MB |")
    print("|---|---|---|---|---|---|---|---|---|")
    for x in out["speed"]:
        if x["failure"]:
            print(f"| {name(x)} | {x['comp']} | {x['size']} | failed: {x['failure'][:60]} | | | | | |")
            continue
        print(f"| {name(x)} | {x['comp']} | {x['size']} | {x['capture_fps']} | {x['seek_ms_p50']} | {x['capture_ms_p50']} / {x['capture_ms_p95']} | {x['e2e_fps'] or '-'} | {x['cold_start_ms']} | {x['peak_ws_mb']} / {x['peak_private_mb']} |")
    print()
    print("| Renderer | Composition | Size | Two processes (frames differing / compared) | Shuffled order (differing / compared) |")
    print("|---|---|---|---|---|")
    for x in out["determinism"]:
        def f(v):
            return "-" if not v else f"{v['differ']} / {v['frames']}" + (f" (first: {v['first']})" if v["differ"] else "")
        print(f"| {name(x)} | {x['comp']} | {x['size']} | {f(x['across_processes'])} | {f(x['shuffled_order'])} |")
    print()
    print("| Renderer | Composition | Size | Identical frames vs Chrome screenshot (software) | Max channel diff | Max pixels differing |")
    print("|---|---|---|---|---|---|")
    for x in out["cross"]:
        v = x["vs_chrome_screenshot_sw"]
        if v:
            bad = f" ({v['unreadable_or_wrong_size']} unreadable or wrong size)" if v["unreadable_or_wrong_size"] else ""
            print(f"| {name(x)} | {x['comp']} | {x['size']} | {v['identical']} / {v['frames']}{bad} | {v['max_channel_diff']} | {v['max_pixels_differing']} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
