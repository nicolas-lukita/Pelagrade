"""Read a small copy of the photo and measure what the water did to it.

Everything here comes from the small copy, so full-size and tiled renders
of the same photo always use identical numbers and masks.
"""
from dataclasses import dataclass, field

import cv2
import numpy as np

from .color import LUMA, luma, smoothstep, to_encoded

SMALL = 512          # long edge of the analysis copy, px
MAX_RED_GAIN = 4.0   # cap from the plan: beyond this, red is mostly noise


@dataclass
class Analysis:
    water_ref: list       # open water: hue, brightness, scene red ratio, presence
    veil: list            # haze color, linear RGB
    red_gap: float        # mean green - mean red, after haze removal
    blue_gap: float       # mean green - mean blue, after haze removal
    gains: list           # white balance gains, linear RGB
    black: float          # encoded luminance that should become black
    white: float          # encoded luminance that should become white
    mid: float            # encoded median luminance after correction
    water_share: float
    flash_share: float
    backlit: float        # 0..1, dark subject against bright water
    confidence: float     # 0..1
    reasons: list = field(default_factory=list)


def shrink(lin, long_edge=SMALL):
    h, w = lin.shape[:2]
    s = long_edge / max(h, w)
    if s >= 1:
        return lin
    return cv2.resize(lin, (max(1, round(w * s)), max(1, round(h * s))),
                      interpolation=cv2.INTER_AREA)


def red_ratio(lin):
    """Red relative to the strongest other channel, lightly blurred."""
    b = cv2.GaussianBlur(lin, (0, 0), 2)
    return b[..., 0] / (np.maximum(b[..., 1], b[..., 2]) + 0.004)


def _texture(small):
    enc = to_encoded(luma(small))
    mean = cv2.GaussianBlur(enc, (0, 0), 4)
    var = np.maximum(cv2.GaussianBlur(enc * enc, (0, 0), 4) - mean * mean, 0)
    return np.sqrt(var) / (mean + 0.05), mean


def _water_colors(small):
    px = cv2.GaussianBlur(small, (0, 0), 1)
    return px, np.log((px[..., 1] + 0.004) / (px[..., 2] + 0.004)), to_encoded(luma(px))


def _low_red(rr, scene_rr):
    return 1 - smoothstep(0.45, 0.85, rr / (scene_rr + 1e-4))


def find_water(small):
    """Sample open water: [hue, brightness, scene red ratio, presence 0..1].

    Texture is only used here, to find the sample. masks() then compares colors,
    so the mask follows a subject's outline without a halo, and stays steady in
    video as long as these four numbers do.
    """
    rr = red_ratio(small)
    texture, mean = _texture(small)
    textured = texture > np.percentile(texture, 60)
    scene_rr = float(np.percentile(rr[textured], 60)) if textured.any() else float(np.median(rr))
    _, hue, bright = _water_colors(small)
    sample = (texture <= np.percentile(texture, 35)) & (texture < 0.05) \
        & (_low_red(rr, scene_rr) > 0.5) & (mean > 0.05)
    if not sample.any():
        return [0.0, 0.0, scene_rr, 0.0]
    return [float(np.median(hue[sample])), float(np.percentile(bright[sample], 75)),
            scene_rr, float(smoothstep(0.005, 0.02, sample.mean()))]


def masks(small, ref):
    """Soft masks (0..1) for open water and for strobe-lit areas."""
    w_hue, w_bright, scene_rr, presence = ref
    rr = red_ratio(small)
    px, hue, bright = _water_colors(small)
    # A clipped blue channel makes bright water look greener than it is.
    off = np.abs(hue - w_hue) * (1 - smoothstep(0.85, 0.97, px[..., 2]))
    water = presence * _low_red(rr, scene_rr) * (1 - smoothstep(0.12, 0.40, off)) \
        * (1 - smoothstep(0.06, 0.18, bright - w_bright))
    # Fully neutral or warm pixels in an underwater photo were lit from close by.
    flash = smoothstep(0.55, 0.95, rr)
    return cv2.GaussianBlur(water.astype(np.float32), (0, 0), 1), flash.astype(np.float32)


def remove_haze(lin, veil, amount):
    v = np.asarray(veil, np.float32) * amount
    return np.maximum((lin - v) / (1 - v), 0)


def recover_red(lin, red_gap, blue_gap, amount, encoded=False):
    """Ancuti et al. channel compensation; also lifts blue in green water."""
    x = to_encoded(np.clip(lin, 0, 1)) if encoded else lin
    r, g, b = cv2.split(x)
    r = r + amount * max(red_gap, 0) * (1 - np.clip(r, 0, 1)) * g
    b = b + amount * max(blue_gap, 0) * (1 - np.clip(b, 0, 1)) * g
    out = cv2.merge([r, g, b])
    if encoded:
        from .color import to_linear
        out = to_linear(out)
    return out


def _wmean(img, w):
    return (img * w[..., None]).sum((0, 1)) / max(float(w.sum()), 1e-6)


def analyze(lin, haze=0.5, red=1.0, encoded=False):
    small = shrink(lin)
    ref = find_water(small)
    water, flash = masks(small, ref)
    y = luma(small)

    dark = y <= np.percentile(y, 1)
    veil = np.minimum(small[dark].mean(0), 0.25)

    usable = ((y > 0.004) & (small.max(2) < 0.97)).astype(np.float32)
    ambient = usable * (1 - water) * (1 - flash)
    reasons = []
    if ambient.mean() < 0.03:
        ambient = usable * (1 - water)
        if ambient.mean() < 0.03:
            ambient = usable + 1e-3
            reasons.append("mostly open water, nothing neutral to measure")

    clear = remove_haze(small, veil, haze)
    m = _wmean(to_encoded(np.clip(clear, 0, 1)) if encoded else clear, ambient)
    red_gap, blue_gap = float(m[1] - m[0]), float(m[1] - m[2])
    fixed = recover_red(clear, red_gap, blue_gap, red, encoded)

    m = np.maximum(_wmean(fixed, ambient), 1e-4)
    wanted = m[1] / m
    gains = np.array([np.clip(wanted[0], 0.6, MAX_RED_GAIN), 1.0,
                      np.clip(wanted[2], 0.35, 2.5)], np.float32)
    gains *= float(m @ LUMA) / float((m * gains) @ LUMA)  # keep brightness

    # How trustworthy is the red signal in the area we have to fix?
    raw = np.maximum(_wmean(small, ambient), 1e-5)
    left = float(raw[0] / max(raw[1], raw[2]))
    red_codes = to_encoded(small[..., 0]) * 255
    dead = float(((red_codes < 4) * ambient).sum() / max(ambient.sum(), 1e-6))
    confidence = float(smoothstep(0.01, 0.10, left) * (1 - 0.7 * smoothstep(0.3, 0.8, dead)))
    if confidence < 0.5:
        reasons.append("almost no red left")
    if any("open water" in r for r in reasons):
        confidence = min(confidence, 0.4)

    # Against bright water the subject is a silhouette with no usable color, and the
    # blue is the photo. Correcting it would only turn the water green.
    ey = to_encoded(y)[..., None]
    gap = float((_wmean(ey, water + 1e-6) - _wmean(ey, ambient)).item())
    backlit = float(smoothstep(0.10, 0.28, gap) * smoothstep(0.05, 0.15, water.mean()))

    keep = weight_map(water, flash)[..., None]
    done = small * (1 - keep) + fixed * gains * keep
    ey = to_encoded(luma(done))
    return Analysis(
        water_ref=ref,
        veil=[float(v) for v in veil], red_gap=red_gap, blue_gap=blue_gap,
        gains=[float(g) for g in gains],
        black=float(np.percentile(ey, 0.5)), white=float(np.percentile(ey, 99.5)),
        mid=float(np.median(ey)),
        water_share=float(water.mean()), flash_share=float(flash.mean()),
        backlit=backlit, confidence=confidence, reasons=reasons)


def weight_map(water, flash, protect_water=0.6, protect_flash=1.0):
    """How much of the cast correction each area receives."""
    return (1 - np.maximum(water * protect_water, flash * protect_flash)).astype(np.float32)


def full_size_weights(lin, ref):
    """Weight map at full size, snapped to edges with a fast guided filter."""
    small = shrink(lin)
    guide = to_encoded(luma(small))
    p = weight_map(*masks(small, ref))
    k = (9, 9)
    box = lambda a: cv2.blur(a, k)
    mg, mp = box(guide), box(p)
    a = (box(guide * p) - mg * mp) / (box(guide * guide) - mg * mg + 1e-3)
    b = mp - a * mg
    h, w = lin.shape[:2]
    up = lambda m: cv2.resize(box(m), (w, h), interpolation=cv2.INTER_LINEAR)
    return np.clip(up(a) * to_encoded(luma(lin)) + up(b), 0, 1)
