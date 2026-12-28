import subprocess

import cv2
import numpy as np
import pytest
from skimage import data

from pelagrade_auto.color import to_encoded, to_linear, to_oklab
from pelagrade_auto.video import find_cuts, fix_clip, plan_clip, probe, read_frames
from test_auto import submerge

W, H, FPS = 320, 180, 30


def write_clip(path, frames, audio=True):
    cmd = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}",
           "-r", str(FPS), "-i", "-"]
    if audio:
        cmd += ["-f", "lavfi", "-i", "sine=440:r=48000", "-shortest", "-c:a", "aac"]
    cmd += ["-c:v", "libx265", "-crf", "14", "-pix_fmt", "yuv420p10le", "-x265-params", "log-level=error",
            "-vf", "scale=out_color_matrix=bt709", "-colorspace", "bt709", "-color_primaries", "bt709",
            "-color_trc", "bt709", str(path)]
    subprocess.run(cmd, input=b"".join(f.tobytes() for f in frames), check=True)


def view(photo, x, metres, kind="blue"):
    """A moving window on a photo with open water above, seen through some water."""
    s = cv2.resize(photo, (420, 280), interpolation=cv2.INTER_AREA)[60:60 + H - 60, x:x + W]
    top = submerge(np.zeros((60, W, 3), np.uint8), kind, 60)
    lin = np.vstack([top, submerge(s, kind, metres)])
    return np.round(to_encoded(lin) * 255).astype(np.uint8)


def mean_lab(frames):
    return np.array([to_oklab(to_linear(f.astype(np.float32) / 65535)).mean((0, 1)) for f in frames])


@pytest.fixture(scope="module")
def descent(tmp_path_factory):
    d = tmp_path_factory.mktemp("clip")
    photo = data.chelsea()
    frames = [view(photo, i // 3, 3 + 6 * i / 240) for i in range(240)]
    # A torch sweeps through for a third of a second.
    for i in range(120, 130):
        frames[i][90:170, 100:220, 0] = np.maximum(frames[i][90:170, 100:220, 0], 235)
    write_clip(d / "in.mp4", frames)
    fix_clip(d / "in.mp4", d / "out.mp4")
    return d


def test_format_is_kept(descent):
    a, b = probe(descent / "in.mp4"), probe(descent / "out.mp4")
    assert (a.width, a.height, a.rate, a.frames) == (b.width, b.height, b.rate, b.frames) == (W, H, "30/1", 240)
    assert b.bits == 10


def test_audio_is_copied_unchanged(descent):
    def md5(p):
        return subprocess.run(["ffmpeg", "-v", "error", "-i", str(p), "-map", "0:a", "-c", "copy", "-f", "md5", "-"],
                              capture_output=True, text=True, check=True).stdout
    assert md5(descent / "in.mp4") == md5(descent / "out.mp4")


def test_correction_does_not_jump(descent):
    """Outside the torch, Auto must not add frame-to-frame jumps of its own."""
    src = mean_lab(read_frames(descent / "in.mp4", probe(descent / "in.mp4")))
    out = mean_lab(read_frames(descent / "out.mp4", probe(descent / "out.mp4")))
    step = lambda x: np.linalg.norm(np.diff(x, axis=0), axis=1) * 100
    quiet = np.r_[0:118, 131:239]
    print("largest step, source", step(src)[quiet].max(), "output", step(out)[quiet].max())
    assert step(out)[quiet].max() < 1


def test_torch_does_not_move_the_settings(descent):
    _, e, _ = plan_clip(descent / "in.mp4")
    red = np.array([x.measured["gains"][0] for x in e])
    assert np.abs(np.diff(red)).max() < 0.02 * red.mean()


def test_still_scene_stays_still(tmp_path):
    write_clip(tmp_path / "a.mp4", [view(data.chelsea(), 10, 6)] * 90, audio=False)
    clip, _ = fix_clip(tmp_path / "a.mp4", tmp_path / "b.mp4")
    lab = mean_lab(read_frames(tmp_path / "b.mp4", clip))
    assert np.ptp(lab, axis=0).max() * 100 < 1


def test_cut_is_found_and_scenes_are_separate(tmp_path):
    a = [view(data.chelsea(), i // 3, 4) for i in range(75)]
    b = [view(data.astronaut(), i // 3, 9, "green") for i in range(75)]
    write_clip(tmp_path / "a.mp4", a + b, audio=False)
    _, edits, s = plan_clip(tmp_path / "a.mp4")
    assert [c["start"] for c in s["scenes"]] == [0, 75] and len(edits) == 150
    assert edits[74].measured["gains"] != edits[75].measured["gains"]


def test_fast_motion_is_not_a_cut():
    d = np.abs(np.random.default_rng(1).normal(0.10, 0.02, 200))
    assert find_cuts(d, 30) == []
