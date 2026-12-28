import numpy as np
import pytest
from PIL import Image
from skimage import data

from pelagrade_auto import Edits, analyze, auto_edits, render
from pelagrade_auto.cli import fix
from pelagrade_auto.color import from_oklab, to_encoded, to_linear, to_oklab
from pelagrade_auto.files import load

SCENES = {"coffee": data.coffee, "cat": data.chelsea, "astronaut": data.astronaut}
WATER = {"blue": ((0.35, 0.07, 0.045), (0.01, 0.10, 0.19)),
         "green": ((0.40, 0.06, 0.14), (0.01, 0.13, 0.07))}


def submerge(rgb, kind, metres):
    """Simple water model: distance-based color loss plus a colored veil."""
    k, veil = (np.array(v, np.float32) for v in WATER[kind])
    lin = to_linear(rgb.astype(np.float32) / 255)
    t = np.exp(-k * metres)
    out = lin * t + veil * (1 - t)
    return to_linear(np.round(to_encoded(out) * 255).astype(np.float32) / 255)


def cast(img):
    lab = to_oklab(img)
    return float(np.hypot(lab[..., 1].mean(), lab[..., 2].mean()))


def chroma_error(img, truth, rows=slice(None)):
    t = to_oklab(to_linear(truth.astype(np.float32) / 255))[..., 1:]
    return float(np.linalg.norm(to_oklab(img)[..., 1:] - t, axis=2)[rows].mean())


@pytest.mark.parametrize("scene", SCENES)
@pytest.mark.parametrize("kind", WATER)
@pytest.mark.parametrize("metres", [4, 8])
@pytest.mark.parametrize("open_water", [False, True])
def test_color_moves_towards_truth(scene, kind, metres, open_water):
    truth = SCENES[scene]()
    wet = submerge(truth, kind, metres)
    rows = slice(None)
    if open_water:  # top third is water with nothing in it, as in most wide shots
        top = truth.shape[0] // 3
        rows = slice(top + 10, None)
        wet[:top] = submerge(truth, kind, 60)[:top]
    out = render(wet, auto_edits(analyze(wet)))
    before, after = chroma_error(wet, truth, rows), chroma_error(out, truth, rows)
    print(scene, kind, metres, open_water, round(before, 4), round(after, 4))
    assert after < 0.97 * before
    if open_water:
        lab = to_oklab(out)[: top - 10]
        assert min(lab[..., 1].mean(), lab[..., 2].mean()) < -0.03  # still blue or green


@pytest.mark.parametrize("scene", SCENES)
def test_dry_photo_is_not_wrecked(scene):
    lin = to_linear(SCENES[scene]().astype(np.float32) / 255)
    out = render(lin, auto_edits(analyze(lin)))
    assert cast(out) < cast(lin) + 0.03


def test_no_red_is_flagged():
    wet = submerge(data.coffee(), "blue", 25)
    wet[..., 0] = 0
    e = auto_edits(analyze(wet))
    assert e.check_this_one and e.cast <= 70


def test_strength_zero_is_identity():
    lin = submerge(data.coffee(), "blue", 5)
    assert np.array_equal(render(lin, auto_edits(analyze(lin), strength=0)), lin)


@pytest.mark.parametrize("img", [np.zeros((40, 60, 3)), np.ones((40, 60, 3)),
                                 np.full((40, 60, 3), (0.0, 0.2, 0.6)), np.full((1, 1, 3), 0.5)])
def test_flat_images_stay_finite(img):
    img = img.astype(np.float32)
    out = render(img, auto_edits(analyze(img)))
    assert np.isfinite(out).all() and out.min() >= 0 and out.max() <= 1


def test_color_round_trips():
    x = np.random.default_rng(0).random((32, 32, 3), np.float32)
    assert np.abs(to_encoded(to_linear(x)) - x).max() < 1e-4
    assert np.abs(from_oklab(to_oklab(x)) - x).max() < 1e-3


def test_edit_file_round_trip():
    e = auto_edits(analyze(submerge(data.coffee(), "blue", 5)), "vivid")
    assert Edits.from_json(e.to_json()) == e


def test_files_keep_size_metadata_and_rotation(tmp_path):
    src = tmp_path / "in.jpg"
    ex = Image.Exif()
    ex[0x0112], ex[0x0110] = 6, "TG-7"
    ex.get_ifd(0x8769)[0x9003] = "2026:12:28 10:00:00"
    Image.fromarray(data.coffee()).save(src, exif=ex, quality=95)
    out = tmp_path / "out"
    out.mkdir()
    fix(src, out)
    with Image.open(out / "in.jpg") as im:
        got = im.getexif()
        assert im.size == (400, 600)  # rotated upright
        assert got[0x0112] == 1 and got[0x0110] == "TG-7"
        assert got.get_ifd(0x8769)[0x9003] == "2026:12:28 10:00:00"
        assert im.info.get("icc_profile")
    fix(src, out, strength=0)
    assert (out / "in.jpg").read_bytes() == src.read_bytes()
    before = src.read_bytes()
    with pytest.raises(ValueError):
        fix(src, tmp_path)
    assert src.read_bytes() == before
    fix(src, out, tiff=True)
    assert load(src)[0].shape == (600, 400, 3)
