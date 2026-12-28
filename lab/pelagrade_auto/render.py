"""Apply an edit to a linear image. The order of steps is fixed."""
import cv2
import numpy as np

from .analyze import full_size_weights, recover_red, remove_haze
from .color import from_oklab, luma, smoothstep, to_encoded, to_linear, to_oklab


def denoise_red(lin, amount):
    """Smooth red where green has no matching detail; red is what gets amplified."""
    if amount <= 0:
        return lin
    r_px = max(2, round(max(lin.shape[:2]) / 1000))
    k = (2 * r_px + 1,) * 2
    r, g, b = cv2.split(to_encoded(lin))
    box = lambda x: cv2.blur(x, k)
    mg, mr = box(g), box(r)
    a = (box(g * r) - mg * mr) / (box(g * g) - mg * mg + 2e-4)
    smooth = box(a) * g + box(mr - a * mg)
    r = r + amount * (smooth - r)
    return cv2.merge([to_linear(np.clip(r, 0, 1)), lin[..., 1], lin[..., 2]])


def tone(lin, m, s, e):
    """Levels, exposure, shadows, highlights and contrast on luminance only."""
    y = luma(lin)
    v = to_encoded(y)
    n = s * e.levels / 100
    lo = n * min(m["black"], 0.20) * 0.9
    hi = 1 + n * (max(m["white"], 0.55) - 1) * 0.9
    t = np.clip((v - lo) / (hi - lo), 0, None)
    t = np.where(t > 0.9, 0.9 + 0.1 * np.tanh((t - 0.9) / 0.1), t)  # soft shoulder
    t = np.power(np.clip(t, 0, 1), 2.0 ** (-s * e.exposure / 60))
    t = t + s * e.shadows / 100 * 0.6 * t * (1 - t) ** 3
    t = t + s * e.highlights / 100 * 0.6 * t ** 3 * (1 - t)
    c = s * e.contrast / 100
    t = t + c * (smoothstep(0, 1, t) - t)
    ratio = to_linear(np.clip(t, 0, 1)) / np.maximum(y, 1e-4)
    # Vivid colors run out of room before white does. Brighten them less, so
    # orange stays orange instead of washing out to pink.
    top = lin.max(2)
    room = np.maximum(1 / np.maximum(top, 1e-4), 1)
    over = ratio > 1
    ratio = np.where(over, 1 + (room - 1) * (1 - np.exp(-np.maximum(ratio - 1, 0) / np.maximum(room - 1, 1e-4))), ratio)
    return lin * np.minimum(ratio, 8)[..., None]


def color(lin, s, e):
    lab = to_oklab(lin)
    L, a, b = cv2.split(lab)
    a = a + s * e.tint / 100 * 0.05 * L
    b = b + s * e.warmth / 100 * 0.05 * L
    chroma = np.sqrt(a * a + b * b)
    hue = np.arctan2(b, a)
    near = lambda deg, width: smoothstep(np.cos(np.radians(width)), 1, np.cos(hue - np.radians(deg)))
    # Weak colors move more than strong ones, so nothing turns neon.
    mult = 1 + s * e.saturation / 100 * (1.4 - np.clip(chroma / 0.25, 0, 1))
    mult = mult * (1 + s * e.reds / 100 * near(35, 60))
    blue = near(240, 70) * smoothstep(0.02, 0.08, chroma)
    mult = mult * (1 + s * e.water / 100 * 0.5 * blue)
    L = L * (1 - s * e.water / 100 * 0.35 * blue)
    return from_oklab(cv2.merge([L, a * mult, b * mult]))


def fit_gamut(lin):
    """Pull out-of-range colors towards gray at the same brightness."""
    y = np.clip(luma(lin), 0, 1)[..., None]
    d = lin - y
    hi = np.where(d > 1e-6, (1 - y) / np.maximum(d, 1e-6), 1).min(2, keepdims=True)
    lo = np.where(d < -1e-6, -y / np.minimum(d, -1e-6), 1).min(2, keepdims=True)
    return np.clip(y + d * np.clip(np.minimum(hi, lo), 0, 1), 0, 1)


def render(lin, e, encoded_red=False):
    """Linear in, linear out. Strength 0 returns the input unchanged."""
    s = e.strength / 100
    if s <= 0:
        return lin.copy()
    m = e.measured
    w = full_size_weights(lin, m["water_ref"])[..., None]
    x = denoise_red(lin, s * e.noise / 100)
    fixed = remove_haze(x, m["veil"], s * e.haze / 100)
    fixed = recover_red(fixed, m["red_gap"], m["blue_gap"], s * e.red / 100, encoded_red)
    fixed = fixed * np.power(np.asarray(m["gains"], np.float32), s * e.cast / 100)
    x = x + w * (fixed - x)
    x = tone(x, m, s, e)
    x = color(x, s, e)
    if e.definition:
        L = to_encoded(np.clip(luma(x), 0, 1))
        blur = cv2.GaussianBlur(L, (0, 0), max(x.shape[:2]) / 200)
        gain = to_linear(np.clip(L + s * e.definition / 100 * 0.5 * (L - blur), 0, 1)) / np.maximum(to_linear(L), 1e-4)
        x = x * np.clip(gain, 0.5, 2)[..., None]
    return fit_gamut(x.astype(np.float32))
