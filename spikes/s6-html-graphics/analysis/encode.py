# SPDX-License-Identifier: GPL-3.0-or-later
"""The intermediate the engine would cache: PNG sequence vs ProRes 4444 vs VP9 alpha WebM (plus
two lossless codecs for reference), with the repo's FFmpeg bundle.

    python -I analysis/encode.py [--render]

--render first writes each sample composition as a full PNG sequence (chrome-headless-shell,
screenshot capture, software) at 1080p and 4K under out/seq/. Then, per sequence and codec:
size per minute, encode time and fps (FFmpeg wall clock, PNG decode included; the PNG-decode-only
time is reported as the baseline), decode fps (to RGBA, the codec's alpha-capable decoder), and
fidelity against the source frames on every 5th frame: alpha error, premultiplied-colour PSNR
and the PSNR of the frame composited over a video frame (what a viewer sees).
"""

import argparse
import json
import pathlib
import subprocess
import sys
import time

import numpy as np
from PIL import Image

SPIKE = pathlib.Path(__file__).resolve().parent.parent
SEQ = SPIKE / "out" / "seq"
ENC = SPIKE / "out" / "enc"
FPS = 30
COMPS = ["lower-third", "chart", "heavy"]


def node_path(expr):
    return subprocess.run(["node", "-e", f"import('./src/paths.mjs').then(m => console.log({expr}))"],
                          cwd=SPIKE, capture_output=True, text=True, check=True).stdout.strip()


FF = None

CODECS = {
    "prores4444": ("mov", ["-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le", "-vendor", "apl0"], []),
    "vp9-alpha": ("webm", ["-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p", "-crf", "24", "-b:v", "0", "-deadline", "good",
                           "-cpu-used", "4", "-row-mt", "1", "-auto-alt-ref", "0"], ["-c:v", "libvpx-vp9"]),
    "png-ffmpeg": ("mkv", ["-c:v", "png", "-pix_fmt", "rgba"], []),
    "ffv1": ("mkv", ["-c:v", "ffv1", "-level", "3", "-pix_fmt", "bgra", "-slices", "16", "-g", "1"], []),
    "utvideo": ("mkv", ["-c:v", "utvideo", "-pix_fmt", "gbrap", "-pred", "median"], []),
}


def run(args):
    t0 = time.perf_counter()
    subprocess.run(args, check=True, capture_output=True)
    return time.perf_counter() - t0


def render(comp, scale):
    out = SEQ / f"{comp}-{scale}x"
    if (out / "f0149.png").exists():
        return
    r = subprocess.run(["node", str(SPIKE / "src" / "render-chrome.mjs"), "--comp", comp, "--mode", "screenshot", "--scale", str(scale),
                        "--out", str(out), "--frame-timeout-ms", "60000"], cwd=SPIKE, capture_output=True, text=True)
    print(f"render {comp} {scale}x: exit {r.returncode}", flush=True)


def underlay(w, h):
    p = SPIKE / "out" / "alpha" / f"underlay-{w}.png"
    if not p.exists():
        p.parent.mkdir(parents=True, exist_ok=True)
        src = node_path("m.corpusFile('sintel_trailer_480p.mp4')")
        subprocess.run([FF, "-hide_banner", "-loglevel", "error", "-y", "-ss", "38", "-i", src, "-frames:v", "1",
                        "-vf", f"scale={w}:{h}:flags=lanczos,format=rgb24", str(p)], check=True)
    return np.asarray(Image.open(p).convert("RGB")).astype(np.float64)


def decode_frames(path, dec_args, w, h, every=5):
    """Decoded RGBA frames (every Nth) from an encoded file."""
    p = subprocess.Popen([FF, "-hide_banner", "-loglevel", "error", *dec_args, "-i", str(path),
                          "-vf", f"select=not(mod(n\\,{every}))", "-fps_mode", "passthrough",
                          "-pix_fmt", "rgba", "-f", "rawvideo", "-"], stdout=subprocess.PIPE)
    size = w * h * 4
    while True:
        b = p.stdout.read(size)
        if len(b) < size:
            break
        yield np.frombuffer(b, dtype=np.uint8).reshape(h, w, 4).astype(np.float64)
    p.wait()


def psnr(a, b):
    mse = ((a - b) ** 2).mean()
    return round(float(10 * np.log10(255 ** 2 / mse)), 2) if mse > 0 else 99.0


def fidelity(src_dir, path, dec_args, w, h, under):
    srcs = sorted(src_dir.glob("f*.png"))[::5]
    a_err, a_ps, pm_ps, pm_max, cp_ps = [], [], [], [], []
    for src_png, dec in zip(srcs, decode_frames(path, dec_args, w, h)):
        s = np.asarray(Image.open(src_png).convert("RGBA")).astype(np.float64)
        sa, da = s[..., 3:4] / 255, dec[..., 3:4] / 255
        a_err.append(np.abs(s[..., 3] - dec[..., 3]).max())
        a_ps.append(psnr(s[..., 3], dec[..., 3]))
        sp, dp = s[..., :3] * sa, dec[..., :3] * da
        pm_ps.append(psnr(sp, dp))
        pm_max.append(np.abs(sp - dp).max())
        cp_ps.append(psnr(sp + under * (1 - sa), dp + under * (1 - da)))
    if not a_err:
        return None
    return {
        "frames_compared": len(a_err),
        "alpha_max_err": int(max(a_err)),
        "alpha_psnr_min_db": min(a_ps),
        "premul_rgb_psnr_min_db": min(pm_ps),
        "premul_rgb_max_err": round(float(max(pm_max)), 1),
        "over_video_psnr_min_db": min(cp_ps),
    }


def main():
    global FF
    ap = argparse.ArgumentParser()
    ap.add_argument("--render", action="store_true")
    a = ap.parse_args()
    FF = node_path("m.ffmpegBin()")
    ENC.mkdir(parents=True, exist_ok=True)
    if a.render:
        for scale in (1, 2):
            for comp in COMPS:
                render(comp, scale)
    results = []
    for scale in (1, 2):
        w, h = 1920 * scale, 1080 * scale
        under = underlay(w, h)
        for comp in COMPS:
            src = SEQ / f"{comp}-{scale}x"
            frames = sorted(src.glob("f*.png"))
            if len(frames) != 150:
                print(f"skip {comp} {scale}x: {len(frames)} frames")
                continue
            pattern = str(src / "f%04d.png")
            png_bytes = sum(f.stat().st_size for f in frames)
            dur = len(frames) / FPS
            base = run([FF, "-hide_banner", "-loglevel", "error", "-framerate", str(FPS), "-i", pattern, "-f", "null", "-"])
            results.append({"comp": comp, "size": f"{h}p", "codec": "png-sequence (Chrome's PNGs)", "bytes": png_bytes,
                            "mb_per_min": round(png_bytes / dur * 60 / 1e6, 1), "encode_s": 0, "encode_fps": None,
                            "decode_fps": round(len(frames) / base, 1), "png_decode_baseline_s": round(base, 2),
                            "fidelity": {"lossless": True}})
            for codec, (ext, enc_args, dec_args) in CODECS.items():
                dst = ENC / f"{comp}-{scale}x-{codec}.{ext}"
                t = run([FF, "-hide_banner", "-loglevel", "error", "-y", "-framerate", str(FPS), "-i", pattern, *enc_args, str(dst)])
                dec_t = run([FF, "-hide_banner", "-loglevel", "error", *dec_args, "-i", str(dst), "-pix_fmt", "rgba", "-f", "null", "-"])
                size = dst.stat().st_size
                fid = fidelity(src, dst, dec_args, w, h, under)
                row = {"comp": comp, "size": f"{h}p", "codec": codec, "bytes": size, "mb_per_min": round(size / dur * 60 / 1e6, 1),
                       "encode_s": round(t, 2), "encode_fps": round(len(frames) / t, 1), "decode_fps": round(len(frames) / dec_t, 1),
                       "png_decode_baseline_s": round(base, 2), "fidelity": fid}
                results.append(row)
                print(json.dumps(row), flush=True)
                dst.unlink()
    (SPIKE / "results" / "encode.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8", newline="\n")
    print("| Composition | Size | Intermediate | MB per minute | Encode fps | Decode fps | Alpha max err | Premult. RGB PSNR min dB | Over video PSNR min dB |")
    print("|---|---|---|---|---|---|---|---|---|")
    for r in results:
        f = r["fidelity"] or {}
        lossless = f.get("lossless")
        print(f"| {r['comp']} | {r['size']} | {r['codec']} | {r['mb_per_min']} | {r['encode_fps'] or '-'} | {r['decode_fps']} | "
              f"{'0' if lossless else f.get('alpha_max_err')} | {'lossless' if lossless else f.get('premul_rgb_psnr_min_db')} | "
              f"{'lossless' if lossless else f.get('over_video_psnr_min_db')} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
