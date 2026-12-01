# SPDX-License-Identifier: GPL-3.0-or-later
"""Markdown tables from the results/raw/extra-*.json pieces written by src/extras.mjs.

    python analysis/extras_table.py      # also writes results/extras.json
"""

import json
import pathlib
import sys

SPIKE = pathlib.Path(__file__).resolve().parent.parent
RAW = SPIKE / "results" / "raw"
NAMES = {
    "chrome_screenshot": "chrome-headless-shell, `captureScreenshot`",
    "chrome_beginframe": "chrome-headless-shell, BeginFrame",
    "electron_CDP_screenshot": "Electron's Chromium, CDP `captureScreenshot`",
    "electron_capturePage": "Electron, `capturePage`",
}


def load(p):
    return json.loads(p.read_text(encoding="utf-8")) if p.exists() else None


def main():
    out = {"preview": [], "clock": [], "pool": [], "fastpng": [], "tile": []}
    for key, name in NAMES.items():
        for comp in ("lower-third", "heavy"):
            j = load(RAW / f"extra-preview-{key}-{comp}.json")
            full = None
            if j:
                out["preview"].append({"renderer": name, "comp": comp, "fps": j.get("captureFps"), "capture_ms_p50": (j.get("captureMs") or {}).get("p50"), "failure": j.get("failure")})
    for comp in ("clock-stateless", "clock-stateful"):
        h = {k: (load(RAW / f"extra-clock-{comp}-{k}.json") or {}).get("hashes") for k in ("a", "b", "shuffle", "reverse")}
        if all(h.values()):
            d = lambda x, y: sum(1 for f in x if x[f] != y.get(f))  # noqa: E731
            out["clock"].append({"comp": comp, "frames": len(h["a"]), "two_processes": d(h["a"], h["b"]), "shuffled": d(h["a"], h["shuffle"]), "reversed": d(h["a"], h["reverse"])})
    for key in ("chrome_screenshot", "electron_CDP_screenshot"):
        for comp in ("lower-third", "heavy"):
            for n in (1, 2, 4):
                j = load(RAW / f"extra-poolsum-{key}-{comp}-{n}.json")
                if j:
                    out["pool"].append({"renderer": NAMES[key], "comp": comp, "processes": n, "wall_s": j["wallS"], "fps": j["fps"]})
    for mode in ("screenshot", "beginframe"):
        for comp, scale in (("lower-third", 1), ("chart", 1), ("heavy", 1), ("lower-third", 2)):
            d = load(RAW / f"extra-fastpng-{mode}-{comp}-{scale}x-default.json")
            f = load(RAW / f"extra-fastpng-{mode}-{comp}-{scale}x-fast.json")
            if d and f:
                out["fastpng"].append({"mode": mode, "comp": comp, "size": "4K" if scale == 2 else "1080p", "default_fps": d.get("captureFps"), "fast_fps": f.get("captureFps"),
                                       "default_ms": (d.get("captureMs") or {}).get("p50"), "fast_ms": (f.get("captureMs") or {}).get("p50")})
    for key, name in NAMES.items():
        for comp in ("lower-third", "chart", "heavy"):
            fw = load(RAW / f"extra-tile-{key}-{comp}-forward.json")
            sh = load(RAW / f"extra-tile-{key}-{comp}-shuffle.json")
            if fw and sh and fw.get("hashes") and sh.get("hashes"):
                diff = sum(1 for k in fw["hashes"] if fw["hashes"][k] != sh["hashes"].get(k))
                base = load(RAW / f"bench-{ {'chrome_screenshot': 'chrome-screenshot', 'chrome_beginframe': 'chrome-beginframe', 'electron_CDP_screenshot': 'electroncdp-screenshot', 'electron_capturePage': 'electron-capture'}[key] }-{comp}-1080p-speed.json")
                bsh = load(RAW / f"bench-{ {'chrome_screenshot': 'chrome-screenshot', 'chrome_beginframe': 'chrome-beginframe', 'electron_CDP_screenshot': 'electroncdp-screenshot', 'electron_capturePage': 'electron-capture'}[key] }-{comp}-1080p-shuffle.json")
                before = sum(1 for k in base["hashes"] if base["hashes"][k] != bsh["hashes"].get(k)) if base and bsh else None
                out["tile"].append({"renderer": name, "comp": comp, "frames": len(fw["hashes"]), "shuffled_differ_partial_raster": before,
                                    "shuffled_differ_whole_tile": diff, "fps_partial": base.get("captureFps") if base else None, "fps_whole_tile": fw.get("captureFps")})
    (SPIKE / "results" / "extras.json").write_text(json.dumps(out, indent=2) + "\n", encoding="utf-8", newline="\n")

    print("| Renderer | Lower third, 960 x 540 | Heavy, 960 x 540 |")
    print("|---|---|---|")
    for name in NAMES.values():
        cells = [next((f"{x['fps']} fps ({x['capture_ms_p50']:.0f} ms)" for x in out["preview"] if x["renderer"] == name and x["comp"] == c), "-") for c in ("lower-third", "heavy")]
        print(f"| {name} | {cells[0]} | {cells[1]} |")
    print()
    print("| Composition | Frames | Two processes differ | Shuffled order differ | Reversed order differ |")
    print("|---|---|---|---|---|")
    for x in out["clock"]:
        print(f"| `{x['comp']}` | {x['frames']} | {x['two_processes']} | {x['shuffled']} | {x['reversed']} |")
    print()
    print("| Renderer | Composition | 1 process | 2 processes | 4 processes |")
    print("|---|---|---|---|---|")
    for key in ("chrome_screenshot", "electron_CDP_screenshot"):
        for comp in ("lower-third", "heavy"):
            cells = [next((f"{x['fps']} fps ({x['wall_s']} s)" for x in out["pool"] if x["renderer"] == NAMES[key] and x["comp"] == comp and x["processes"] == n), "-") for n in (1, 2, 4)]
            print(f"| {NAMES[key]} | {comp} | " + " | ".join(cells) + " |")
    print()
    print("| Capture | Composition | Size | Default PNG fps (p50 ms) | `optimizeForSpeed` PNG fps (p50 ms) |")
    print("|---|---|---|---|---|")
    for x in out["fastpng"]:
        print(f"| {x['mode']} | {x['comp']} | {x['size']} | {x['default_fps']} ({x['default_ms']:.0f}) | {x['fast_fps']} ({x['fast_ms']:.0f}) |")
    print()
    print("| Renderer | Composition | Shuffled frames that differ: partial raster (default) | Whole-tile raster | Capture fps: partial / whole tile |")
    print("|---|---|---|---|---|")
    for x in out["tile"]:
        print(f"| {x['renderer']} | {x['comp']} | {x['shuffled_differ_partial_raster']} / {x['frames']} | {x['shuffled_differ_whole_tile']} / {x['frames']} | {x['fps_partial']} / {x['fps_whole_tile']} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
