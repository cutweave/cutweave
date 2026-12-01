# SPDX-License-Identifier: GPL-3.0-or-later
"""Checks HyperFrames CLI output (src/hf-reference.mjs) against this spike's own frames.

    python -I analysis/hf_check.py

For each output: does it carry alpha, and how far is frame N from the same frame captured by
chrome-headless-shell screenshot capture here (out/xr/...)? Lossy codecs differ by their
compression; the question is whether the picture and its transparency survive.
"""

import json
import pathlib
import subprocess
import sys

import numpy as np
from PIL import Image

SPIKE = pathlib.Path(__file__).resolve().parent.parent
FRAMES = {"lower-third": 60, "chart": 135, "heavy": 75}


def ffmpeg():
    return subprocess.run(["node", "-e", "import('./src/paths.mjs').then(m => console.log(m.ffmpegBin()))"],
                          cwd=SPIKE, capture_output=True, text=True, check=True).stdout.strip()


def decode(path, n, w=1920, h=1080):
    dec = ["-c:v", "libvpx-vp9"] if str(path).endswith(".webm") else []
    out = subprocess.run([ffmpeg(), "-hide_banner", "-loglevel", "error", *dec, "-i", str(path), "-vf", f"select=eq(n\\,{n})",
                          "-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo", "-"], capture_output=True, check=True).stdout
    return np.frombuffer(out, dtype=np.uint8).reshape(h, w, 4).astype(np.int16) if len(out) == w * h * 4 else None


def main():
    rows = [json.loads(p.read_text(encoding="utf-8")) for p in sorted((SPIKE / "results" / "raw").glob("hf-*-*-w*.json"))]
    order = {"lower-third": 0, "chart": 1, "heavy": 2}
    rows.sort(key=lambda r: (order.get(r["comp"], 9), r["format"], str(r["workers"])))
    for r in rows:
        if r["exit"] != 0:
            r["check"] = None
            continue
        n = FRAMES[r["comp"]]
        out = pathlib.Path(r["out"])
        if out.is_dir():
            pngs = sorted(out.glob("*.png"))
            img = np.asarray(Image.open(pngs[n]).convert("RGBA")).astype(np.int16) if len(pngs) > n else None
            r["frames"] = len(pngs)
        else:
            img = decode(out, n)
        ref = np.asarray(Image.open(SPIKE / "out" / "xr" / f"bench-chrome-screenshot-{r['comp']}-1080p" / f"f{n:04d}.png").convert("RGBA")).astype(np.int16)
        if img is None:
            r["check"] = {"decoded": False}
            continue
        d = np.abs(img - ref)
        a = img[..., 3]
        r["check"] = {
            "frame": n,
            "has_alpha": bool((a < 255).any()),
            "transparent_share": round(float((a == 0).mean()), 4),
            "reference_transparent_share": round(float((ref[..., 3] == 0).mean()), 4),
            "alpha_max_diff": int(d[..., 3].max()),
            "premul_rgb_max_diff": int(np.abs(img[..., :3] * a[..., None] // 255 - ref[..., :3] * ref[..., 3:4] // 255).max()),
            "px_differing_gt_8": int((d.max(axis=2) > 8).sum()),
        }
    (SPIKE / "results" / "hf-reference.json").write_text(json.dumps(rows, indent=2) + "\n", encoding="utf-8", newline="\n")
    print("| Composition | Format | Workers | Exit | Wall s | fps (150 frames) | Size MB | Alpha kept | Transparent share (ours) | Alpha max diff vs ours | Premult. RGB max diff |")
    print("|---|---|---|---|---|---|---|---|---|---|---|")
    for r in rows:
        c = r.get("check") or {}
        mb = round((r.get("bytes") or 0) / 1e6, 1)
        print(f"| {r['comp']} | {r['format']} | {r['workers']} | {r['exit']} | {r['seconds']} | {r['fps']} | {mb} | {c.get('has_alpha')} | "
              f"{c.get('transparent_share')} ({c.get('reference_transparent_share')}) | {c.get('alpha_max_diff')} | {c.get('premul_rgb_max_diff')} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
