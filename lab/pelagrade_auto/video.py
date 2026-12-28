"""Video Auto: measure the whole clip first, smooth over time, then render.

FFmpeg does all decoding and encoding and runs as a separate program.
"""
import json
import subprocess
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass

import cv2
import numpy as np

from .analyze import SMALL, Analysis, analyze
from .color import to_encoded, to_linear
from .edits import ENGINE, FORMAT, auto_edits
from .render import render

SAMPLES_PER_SECOND = 2
SMOOTH_SECONDS = 5


@dataclass
class Clip:
    width: int
    height: int
    rate: str
    fps: float
    frames: int
    bits: int
    bitrate: int
    tags: dict


def probe(path):
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_streams", "-show_format",
         "-of", "json", str(path)], capture_output=True, text=True, check=True).stdout
    d = json.loads(out)
    if not d.get("streams"):
        raise ValueError("no video stream")
    v = d["streams"][0]
    n, m = map(int, v["r_frame_rate"].split("/"))
    w, h = v["width"], v["height"]
    turn = next((x["rotation"] for x in v.get("side_data_list", []) if "rotation" in x), 0)
    if turn % 180:
        w, h = h, w
    seconds = float(v.get("duration") or d["format"].get("duration") or 0)
    frames = int(v.get("nb_frames") or round(seconds * n / m))
    return Clip(w, h, v["r_frame_rate"], n / m, frames,
                10 if "10" in v.get("pix_fmt", "") else 8,
                int(v.get("bit_rate") or d["format"].get("bit_rate") or 0),
                {k: v[k] for k in ("color_primaries", "color_transfer", "color_space") if k in v})


def read_frames(path, clip, size=None):
    """Yield frames in order. Small ones are 8-bit, full-size ones 16-bit."""
    w, h = size or (clip.width, clip.height)
    fmt, dtype, step = ("rgb24", np.uint8, 3) if size else ("rgb48le", np.uint16, 6)
    cmd = ["ffmpeg", "-v", "error", "-i", str(path), "-map", "0:v:0", "-fps_mode", "cfr", "-r", clip.rate]
    cmd += ["-vf", f"scale={w}:{h}:flags=area"] if size else []
    p = subprocess.Popen(cmd + ["-f", "rawvideo", "-pix_fmt", fmt, "-"], stdout=subprocess.PIPE)
    try:
        while len(buf := p.stdout.read(w * h * step)) == w * h * step:
            yield np.frombuffer(buf, dtype).reshape(h, w, 3)
    finally:
        p.stdout.close()
        stopped_early = p.poll() is None and p.wait() != 0
        if not stopped_early and p.returncode:
            raise RuntimeError("ffmpeg could not decode the clip")


def find_cuts(diffs, fps):
    """A cut is one frame-to-frame change far above everything around it."""
    d = np.asarray(diffs, np.float32)
    r = max(3, round(fps / 2))
    cuts = []
    for i in range(1, len(d)):
        near = np.r_[d[max(1, i - r):i], d[i + 1:i + 1 + r]]
        if d[i] > 0.08 and len(near) and d[i] > 5 * np.median(near) and d[i] > 2 * near.max():
            cuts.append(i)
    return cuts


def scan(path, clip):
    """One pass over the clip at small size: measurements and scene cuts."""
    s = min(1, SMALL / max(clip.width, clip.height))
    size = (max(2, round(clip.width * s)), max(2, round(clip.height * s)))
    step = max(1, round(clip.fps / SAMPLES_PER_SECOND))
    diffs, samples, last, n = [], [], None, 0
    for n, f in enumerate(read_frames(path, clip, size), 1):
        tiny = cv2.resize(f, (64, 36), interpolation=cv2.INTER_AREA).astype(np.float32) / 255
        diffs.append(0.0 if last is None else float(np.abs(tiny - last).mean()))
        last = tiny
        if (n - 1) % step == 0:
            samples.append((n - 1, analyze(to_linear(f.astype(np.float32) / 255))))
    if not n:
        raise ValueError("clip has no frames")
    return n, samples, find_cuts(diffs, clip.fps)


FIELDS = [k for k in Analysis.__dataclass_fields__ if k != "reasons"]


def _pack(a):
    v = np.concatenate([np.atleast_1d(np.asarray(getattr(a, k), np.float64)) for k in FIELDS])
    return v


def _unpack(v, like, reasons):
    out, i = {}, 0
    for k in FIELDS:
        ref = getattr(like, k)
        n = len(ref) if isinstance(ref, list) else 1
        out[k] = [float(x) for x in v[i:i + n]] if isinstance(ref, list) else float(v[i])
        i += n
    return Analysis(**out, reasons=reasons)


def smooth(times, values, fps):
    """Drop outliers with a running median, then average with a soft window."""
    v = np.asarray(values)
    n = len(v)
    med = np.stack([np.median(v[max(0, i - 2):i + 3], axis=0) for i in range(n)])
    t = np.asarray(times) / fps
    w = np.exp(-0.5 * ((t[:, None] - t[None]) / (SMOOTH_SECONDS / 4)) ** 2)
    return (w / w.sum(1, keepdims=True)) @ med


def plan_clip(path, look="auto", strength=80):
    """Return (clip info, one Edits per frame, summary for the edit file)."""
    clip = probe(path)
    total, samples, cuts = scan(path, clip)
    edges = [0, *cuts, total]
    edits, scenes = [], []
    for lo, hi in zip(edges, edges[1:]):
        inside = [(i, a) for i, a in samples if lo <= i < hi]
        if not inside:  # very short scene between two samples
            inside = [min(samples, key=lambda x: abs(x[0] - lo))]
        times = [i for i, _ in inside]
        track = smooth(times, [_pack(a) for _, a in inside], clip.fps)
        like = inside[0][1]
        reasons = sorted({r for _, a in inside for r in a.reasons if a.confidence < 0.5})
        flash = float(np.median([a.flash_share for _, a in inside]))
        chosen = ("macro" if flash > 0.6 else "natural") if look == "auto" else look
        for f in range(lo, hi):
            v = np.array([np.interp(f, times, track[:, c]) for c in range(track.shape[1])])
            edits.append(auto_edits(_unpack(v, like, reasons), chosen, strength, digits=None))
        unsure = float(np.mean([a.confidence < 0.5 for _, a in inside])) > 0.5
        scenes.append({"start": lo, "end": hi, "look": chosen, "check_this_one": unsure,
                       "reasons": reasons if unsure else [],
                       "samples": [{"frame": t, "measured": asdict(_unpack(r, like, []))}
                                   for t, r in zip(times, track)]})
    summary = {"format": FORMAT, "engine": ENGINE, "strength": strength, "fps": clip.rate, "scenes": scenes}
    return clip, edits, summary


def _encode_cmd(src, dst, clip, crf):
    space = clip.tags.get("color_space", "bt709")
    if space in ("unknown", "gbr", "reserved"):
        space = "bt709"
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb48le",
           "-s", f"{clip.width}x{clip.height}", "-r", clip.rate, "-i", "-", "-i", str(src),
           "-map", "0:v", "-map", "1:a?", "-map_metadata", "1", "-c:a", "copy",
           "-vf", f"scale=out_color_matrix={space}:out_range=tv,format=yuv420p10le",
           "-c:v", "libx265", "-preset", "medium", "-crf", str(crf), "-tag:v", "hvc1",
           "-x265-params", "log-level=error", "-colorspace", space]
    for flag, key in (("-color_primaries", "color_primaries"), ("-color_trc", "color_transfer")):
        cmd += [flag, clip.tags.get(key, "bt709")]
    return cmd + [str(dst)]


def fix_clip(src, dst, look="auto", strength=80, crf=16, workers=4, progress=None):
    """Correct a clip. Output keeps size, frame rate, frame count and audio; always 10-bit."""
    clip, edits, summary = plan_clip(src, look, strength)
    threads = cv2.getNumThreads()
    cv2.setNumThreads(1)

    def work(job):
        frame, e = job
        out = render(to_linear(frame.astype(np.float32) / 65535), e)
        return np.round(to_encoded(out) * 65535).astype("<u2").tobytes()

    enc = subprocess.Popen(_encode_cmd(src, dst, clip, crf), stdin=subprocess.PIPE)
    done = 0
    try:
        with ThreadPoolExecutor(workers) as pool:
            queue = deque()

            def flush():
                nonlocal done
                enc.stdin.write(queue.popleft().result())
                done += 1
                if progress:
                    progress(done, len(edits))

            for i, frame in enumerate(read_frames(src, clip)):
                queue.append(pool.submit(work, (frame, edits[min(i, len(edits) - 1)])))
                if len(queue) >= workers + 2:
                    flush()
            while queue:
                flush()
    finally:
        cv2.setNumThreads(threads)
        enc.stdin.close()
        code = enc.wait()
    if code:
        raise RuntimeError("ffmpeg could not write the clip")
    return clip, summary
