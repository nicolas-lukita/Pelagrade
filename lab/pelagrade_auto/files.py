"""Read and write photos without losing size, metadata or orientation."""
import io
import shutil

import cv2
import numpy as np
from PIL import Image, ImageCms, ImageOps

from .color import to_encoded, to_linear

ORIENTATION = 0x0112


def load(path):
    """Return (linear float32 RGB, metadata). Rotation is applied to the pixels."""
    with Image.open(path) as im:
        exif = im.getexif()
        icc = im.info.get("icc_profile")
        im = ImageOps.exif_transpose(im).convert("RGB")
        if icc:
            srgb = ImageCms.createProfile("sRGB")
            im = ImageCms.profileToProfile(im, ImageCms.ImageCmsProfile(io.BytesIO(icc)), srgb)
        px = np.asarray(im, np.float32) / 255
    exif[ORIENTATION] = 1
    return to_linear(px), {"exif": exif.tobytes()}


def _srgb_profile():
    return ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()


def save(path, lin, meta, source=None, edits=None):
    """JPEG 98 4:4:4 dithered, or 16-bit TIFF. No edit at all copies the file."""
    path = str(path)
    if source and edits is not None and edits.strength <= 0 \
            and path.lower().endswith((".jpg", ".jpeg")):
        shutil.copyfile(source, path)
        return
    v = to_encoded(np.clip(lin, 0, 1))
    if path.lower().endswith((".tif", ".tiff")):
        cv2.imwrite(path, cv2.cvtColor(np.round(v * 65535).astype(np.uint16), cv2.COLOR_RGB2BGR))
        return
    rng = np.random.default_rng(0)
    noise = rng.random(v.shape, np.float32) - 0.5
    px = np.clip(np.round(v * 255 + noise), 0, 255).astype(np.uint8)
    Image.fromarray(px).save(path, quality=98, subsampling=0, exif=meta["exif"],
                             icc_profile=_srgb_profile())
