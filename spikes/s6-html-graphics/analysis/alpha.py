# SPDX-License-Identifier: GPL-3.0-or-later
"""Alpha correctness: straight vs premultiplied, dark fringes, composite over real video.

    python -I analysis/alpha.py [--render] [--gpu]

--render renders what it needs first in software; --render --gpu renders only the GPU variants
of the calibration page (run that through scripts/gpu-lock.py): the static calibration page (compositions/alpha-test) with every renderer, the
sample compositions as transparent frames and as the browser's own composite over a video
frame (--underlay), and the video frame itself (Sintel trailer from the test corpus, scaled to
the output size with the repo's FFmpeg). Then it measures and writes results/alpha.json plus a
few small crops in results/crops/.
"""

import argparse
import json
import pathlib
import subprocess
import sys

import numpy as np
from PIL import Image

SPIKE = pathlib.Path(__file__).resolve().parent.parent
OUT = SPIKE / "out" / "alpha"
CROPS = SPIKE / "results" / "crops"
NODE = "node"


def ffmpeg():
    return subprocess.run([NODE, "-e", "import('./src/paths.mjs').then(m => console.log(m.ffmpegBin()))"],
                          cwd=SPIKE, capture_output=True, text=True, check=True).stdout.strip()


def corpus(name):
    return subprocess.run([NODE, "-e", f"import('./src/paths.mjs').then(m => console.log(m.corpusFile('{name}')))"],
                          cwd=SPIKE, capture_output=True, text=True, check=True).stdout.strip()


RENDERERS = {
    "chrome-screenshot": ("render-chrome.mjs", "screenshot", []),
    "chrome-beginframe": ("render-chrome.mjs", "beginframe", []),
    "chrome-screenshot-fastpng": ("render-chrome.mjs", "screenshot", ["--fast-png"]),
    "chrome-beginframe-fastpng": ("render-chrome.mjs", "beginframe", ["--fast-png"]),
    "electroncdp-screenshot": ("render-chrome.mjs", "screenshot", ["--binary", "electron"]),
    "electron-capture": ("render-electron.mjs", "capture", []),
    "electron-paint": ("render-electron.mjs", "paint", []),
}
SAMPLES = {"lower-third": 60, "chart": 140, "heavy": 75, "alpha-test": 0}


def render(cfg, comp, frame, scale, gpu=False, underlay=None, raw=False):
    script, mode, extra = RENDERERS[cfg]
    tag = f"{cfg}{'-gpu' if gpu else ''}-{comp}-{scale}x{'-over' if underlay else ''}"
    out = OUT / tag
    args = [NODE, str(SPIKE / "src" / script), "--comp", comp, "--mode", mode, "--scale", str(scale),
            "--frames", str(frame), "--out", str(out), *extra]
    if gpu:
        args.append("--gpu")
    if underlay:
        args += ["--underlay", str(underlay)]
    if raw:
        args += ["--raw-frame", str(frame)]
    r = subprocess.run(args, cwd=SPIKE, capture_output=True, text=True)
    print(f"render {tag}: exit {r.returncode}", flush=True)
    return out / f"f{frame:04d}.png"


def underlay(scale):
    p = OUT / f"underlay-{scale}x.png"
    if not p.exists():
        OUT.mkdir(parents=True, exist_ok=True)
        subprocess.run([ffmpeg(), "-hide_banner", "-loglevel", "error", "-y", "-ss", "38", "-i", corpus("sintel_trailer_480p.mp4"),
                        "-frames:v", "1", "-vf", f"scale={1920 * scale}:{1080 * scale}:flags=lanczos,format=rgb24", str(p)], check=True)
    return p


def do_render(gpu):
    """Software renders (no GPU lock needed), or with gpu=True only the GPU variants."""
    if gpu:
        for cfg in RENDERERS:
            render(cfg, "alpha-test", 0, 1, True, raw=cfg.startswith("electron-"))
        return
    for s in (1, 2):
        underlay(s)
    for cfg in RENDERERS:
        render(cfg, "alpha-test", 0, 1, False, raw=cfg.startswith("electron-"))
    for cfg in ("chrome-screenshot", "electron-capture"):
        render(cfg, "alpha-test", 0, 2)
        for comp, f in SAMPLES.items():
            for s in (1, 2):
                render(cfg, comp, f, s)
                render(cfg, comp, f, s, underlay=underlay(s))


def rgba(p):
    return np.asarray(Image.open(p).convert("RGBA")).astype(np.float64)


# ---- calibration page ---------------------------------------------------------------------
ALPHAS = [1, 2, 4, 8, 16, 32, 64, 96, 128, 160, 192, 224, 255]
COLOURS = [(255, 128, 0), (255, 255, 255), (0, 160, 255)]


def patches(img, scale):
    rows = []
    for k, col in enumerate(COLOURS):
        for i, a in enumerate(ALPHAS):
            x = int((100 + i * 130 + 45) * scale)
            y = int((100 + k * 140 + 45) * scale)
            px = img[y, x]
            rows.append({"colour": col, "alpha": a, "got": [int(v) for v in px]})
    return rows


def classify(rows):
    """Straight alpha keeps the colour at every alpha; premultiplied scales it by alpha."""
    straight_err, premul_err, alpha_err, comp_err = [], [], [], []
    for r in rows:
        a = r["alpha"]
        got = np.array(r["got"][:3], dtype=float)
        col = np.array(r["colour"], dtype=float)
        alpha_err.append(abs(r["got"][3] - a))
        if r["got"][3] == 0:
            continue
        straight_err.append(np.abs(got - col).max())
        premul_err.append(np.abs(got - col * a / 255).max())
        comp_err.append((np.abs(got - col) * r["got"][3] / 255).max())  # error after compositing
    hi = [e for r, e in zip([r for r in rows if r["got"][3]], straight_err) if r["alpha"] >= 32]
    return {
        "verdict": "no alpha (opaque)" if max(alpha_err) > 200 else "straight" if np.median(straight_err) < np.median(premul_err) else "premultiplied",
        "alpha_max_err": max(alpha_err),
        "straight_colour_err_max_all": float(max(straight_err)),
        "straight_colour_err_max_alpha_ge_32": float(max(hi)) if hi else None,
        "error_after_compositing_max_levels": round(float(max(comp_err)), 2),
    }


def fringe(img, scale):
    """White text and a white soft disc on nothing: straight alpha keeps edge RGB at 255."""
    out = {}
    for name, (x0, y0, x1, y1) in {"text-96px": (100, 560, 1250, 690), "text-28px": (100, 700, 1250, 745),
                                     "disc": (1300, 560, 1600, 860), "ramp": (100, 900, 1820, 980)}.items():
        reg = img[int(y0 * scale):int(y1 * scale), int(x0 * scale):int(x1 * scale)]
        a = reg[..., 3]
        edge = (a > 0) & (a < 255)
        if not edge.any():
            out[name] = None
            continue
        rgb = reg[..., :3][edge]
        lum = rgb.min(axis=1)
        out[name] = {
            "edge_pixels": int(edge.sum()),
            "edge_rgb_min": int(lum.min()),
            "edge_rgb_mean": round(float(lum.mean()), 2),
            "edge_share_below_250": round(float((lum < 250).mean()), 4),
        }
    return out


def premul_check(raw_path, scale):
    """Electron's in-memory bitmap (toBitmap, BGRA): premultiplied or not."""
    meta = json.loads((raw_path.parent / (raw_path.name + ".json")).read_text())
    buf = np.frombuffer(raw_path.read_bytes(), dtype=np.uint8)
    img = buf.reshape(meta["height"], meta["width"], 4)[..., [2, 1, 0, 3]].astype(float)
    return classify(patches(img, scale))


# ---- composites ---------------------------------------------------------------------------
def srgb_to_lin(c):
    c = c / 255
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def lin_to_srgb(c):
    c = np.clip(c, 0, 1)
    return 255 * np.where(c <= 0.0031308, c * 12.92, 1.055 * c ** (1 / 2.4) - 0.055)


def composites(over_png, under_png, tag):
    ff = ffmpeg()
    res = {}
    dst = OUT / f"{tag}-ffmpeg-straight.png"
    subprocess.run([ff, "-hide_banner", "-loglevel", "error", "-y", "-i", str(under_png), "-i", str(over_png),
                    "-filter_complex", "[0:v][1:v]overlay=format=gbrp:alpha=straight,format=rgb24", "-frames:v", "1", str(dst)], check=True)
    res["ffmpeg-overlay-straight"] = np.asarray(Image.open(dst).convert("RGB")).astype(np.float64)
    o = rgba(over_png)
    u = np.asarray(Image.open(under_png).convert("RGB")).astype(np.float64)
    a = o[..., 3:4] / 255
    res["numpy-srgb-straight"] = np.round(o[..., :3] * a + u * (1 - a))
    # The two classic mistakes: straight data read as premultiplied (edges too bright), and
    # premultiplied data (what Electron's toBitmap holds) read as straight (dark fringes).
    res["straight-read-as-premultiplied"] = np.round(np.clip(o[..., :3] + u * (1 - a), 0, 255))
    res["premultiplied-read-as-straight"] = np.round((o[..., :3] * a) * a + u * (1 - a))
    res["numpy-linear-light"] = np.round(lin_to_srgb(srgb_to_lin(o[..., :3]) * a + srgb_to_lin(u) * (1 - a)))
    return res


def compare(x, ref):
    d = np.abs(x - ref)
    mse = (d ** 2).mean()
    return {
        "max": int(d.max()),
        "mean": round(float(d.mean()), 4),
        "psnr_db": round(float(10 * np.log10(255 ** 2 / mse)), 2) if mse > 0 else "inf",
        "px_gt_2": int((d.max(axis=2) > 2).sum()),
        "px_gt_8": int((d.max(axis=2) > 8).sum()),
    }


def crop_pair(imgs, box, name, zoom=3):
    x0, y0, x1, y1 = box
    tiles = [Image.fromarray(np.clip(i[y0:y1, x0:x1], 0, 255).astype(np.uint8), "RGB") for i in imgs]
    w, h = tiles[0].size
    sheet = Image.new("RGB", (w * len(tiles) * zoom + 4 * (len(tiles) - 1), h * zoom), (255, 255, 255))
    for k, t in enumerate(tiles):
        sheet.paste(t.resize((w * zoom, h * zoom), Image.NEAREST), (k * (w * zoom + 4), 0))
    CROPS.mkdir(parents=True, exist_ok=True)
    sheet.save(CROPS / name, optimize=True)


def analyse():
    res = {"calibration": {}, "fringes": {}, "in_memory": {}, "composites": {}}
    for d in sorted(OUT.glob("*-alpha-test-*x")):
        p = d / "f0000.png"
        if not p.exists():
            continue
        scale = 2 if d.name.endswith("2x") else 1
        try:
            img = rgba(p)
        except Exception:  # noqa: BLE001 - an empty frame (Electron's GPU paint path) is a result
            res["calibration"][d.name] = {"verdict": "empty file", "alpha_max_err": None, "straight_colour_err_max_all": None,
                                          "straight_colour_err_max_alpha_ge_32": None, "error_after_compositing_max_levels": None}
            res["fringes"][d.name] = {}
            continue
        res["calibration"][d.name] = classify(patches(img, scale))
        res["fringes"][d.name] = fringe(img, scale)
        raw = d / "f0000.bgra"
        if raw.exists():
            res["in_memory"][d.name] = premul_check(raw, scale)
    # The browser's own composite is taken from chrome-headless-shell only: in the Electron
    # harness the underlay (a CSS background on <html>) did not cover the whole window, so its
    # "browser composite" is not a valid reference. Electron's transparent frames are compared
    # with Chrome's pixel by pixel in the benchmark's cross-renderer table instead.
    for cfg in ("chrome-screenshot",):
        for comp in SAMPLES:
            for s in (1, 2):
                f = SAMPLES[comp]
                over = OUT / f"{cfg}-{comp}-{s}x" / f"f{f:04d}.png"
                browser = OUT / f"{cfg}-{comp}-{s}x-over" / f"f{f:04d}.png"
                if not over.exists() or not browser.exists():
                    continue
                ref = np.asarray(Image.open(browser).convert("RGB")).astype(np.float64)
                comps = composites(over, underlay(s), f"{cfg}-{comp}-{s}x")
                res["composites"][f"{cfg}-{comp}-{s}x"] = {k: compare(v, ref) for k, v in comps.items()}
                if cfg == "chrome-screenshot" and s == 1 and comp in ("lower-third", "alpha-test"):
                    box = (150, 860, 390, 925) if comp == "lower-third" else (100, 700, 340, 745)
                    crop_pair([ref, comps["ffmpeg-overlay-straight"], comps["premultiplied-read-as-straight"], comps["numpy-linear-light"]],
                              box, f"composite-{comp}.png", zoom=2)
    (SPIKE / "results" / "alpha.json").write_text(json.dumps(res, indent=2) + "\n", encoding="utf-8", newline="\n")
    print("| Renderer (alpha-test) | Alpha in PNG | Alpha max err | Colour err (all / alpha>=32) | Err after compositing | 28px text edge: min RGB, share <250 |")
    print("|---|---|---|---|---|---|")
    for k, v in res["calibration"].items():
        fr = res["fringes"][k].get("text-28px") or {}
        print(f"| {k} | {v['verdict']} | {v['alpha_max_err']} | {v['straight_colour_err_max_all'] if v['straight_colour_err_max_all'] is None else round(v['straight_colour_err_max_all'])} / {v['straight_colour_err_max_alpha_ge_32']} | {v['error_after_compositing_max_levels']} | {fr.get('edge_rgb_min')}, {fr.get('edge_share_below_250')} |")
    print()
    for k, v in res["in_memory"].items():
        print(f"in memory {k}: {v}")
    print()
    print("| Overlay | Composite method | vs browser composite: max / mean / PSNR dB / px>2 / px>8 |")
    print("|---|---|---|")
    for k, v in res["composites"].items():
        for m, c in v.items():
            print(f"| {k} | {m} | {c['max']} / {c['mean']} / {c['psnr_db']} / {c['px_gt_2']} / {c['px_gt_8']} |")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--render", action="store_true")
    ap.add_argument("--gpu", action="store_true")
    a = ap.parse_args()
    if a.render:
        do_render(a.gpu)
    analyse()
    return 0


if __name__ == "__main__":
    sys.exit(main())
