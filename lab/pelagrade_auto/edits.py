"""The edit file: every value Auto picks is a slider the user can see."""
import json
from dataclasses import asdict, dataclass, field

from .analyze import Analysis

FORMAT = 1
ENGINE = "0.1"

# Offsets added to the sliders after correction.
LOOKS = {
    "natural": {},
    "vivid": {"contrast": 18, "saturation": 16, "reds": 22},
    "deep_blue": {"exposure": -8, "contrast": 14, "saturation": 4, "water": 30},
    "macro": {"contrast": 14, "saturation": 6, "definition": 25},
}


@dataclass
class Edits:
    look: str = "natural"
    strength: float = 80      # 0..100, scales everything below
    levels: float = 100       # 0..100, black and white point stretch
    cast: float = 100         # 0..100
    red: float = 100          # 0..100
    haze: float = 50          # 0..100
    noise: float = 0          # 0..100
    exposure: float = 0       # the rest are -100..100
    highlights: float = 0
    shadows: float = 0
    contrast: float = 0
    saturation: float = 0
    warmth: float = 0
    tint: float = 0
    reds: float = 0
    water: float = 0
    definition: float = 0
    check_this_one: bool = False
    reasons: list = field(default_factory=list)
    measured: dict = field(default_factory=dict)

    def to_json(self):
        return json.dumps({"format": FORMAT, "engine": ENGINE, **asdict(self)}, indent=2)

    @classmethod
    def from_json(cls, text):
        d = json.loads(text)
        if d.pop("format") != FORMAT:
            raise ValueError("unsupported edit file format")
        d.pop("engine", None)
        return cls(**d)


def auto_edits(a: Analysis, look="auto", strength=80, digits=0):
    """Turn measurements into slider values. Video passes digits=None: whole steps
    would show as tiny jumps."""
    rnd = (lambda v: round(v, digits)) if digits is not None else (lambda v: v)
    if look == "auto":
        look = "macro" if a.flash_share > 0.6 else "natural"
    if look not in LOOKS:
        raise ValueError(f"unknown look: {look}")
    e = Edits(look=look, strength=strength, measured=asdict(a))
    # Unsure: do less, and say so.
    e.check_this_one = a.confidence < 0.5
    e.reasons = list(a.reasons)
    trust = 0.7 + 0.3 * a.confidence
    # Strobe-lit photos are usually right already: touch them less.
    room = 1 - 0.85 * min(a.flash_share / 0.7, 1)
    e.cast = rnd(100 * trust * (0.4 + 0.6 * room) * (1 - 0.75 * a.backlit))
    e.red = rnd(100 * (1 - 0.75 * a.backlit))  # borrowed from green, so it adds no noise even when red is gone
    red_lift = max(a.gains[0] / max(a.gains[1], 1e-3) - 1, 0)
    e.noise = rnd(min(100, 30 * red_lift))
    # Move the median part of the way towards a normal mid-tone.
    span = max(a.white - a.black, 0.15)
    mid = min(max((a.mid - a.black) / span, 0.02), 1)
    e.exposure = rnd(max(-20, min(35, (0.42 - mid) * 90)) * room)
    e.shadows = rnd(max(0, min(30, (0.30 - mid) * 120)) * room)
    e.levels = rnd(100 * room)
    e.contrast = rnd(8 * room)
    e.saturation = rnd(8 * room)
    for k, v in LOOKS[look].items():
        setattr(e, k, getattr(e, k) + v)
    return e
