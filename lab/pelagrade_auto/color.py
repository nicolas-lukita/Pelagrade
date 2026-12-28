"""Color conversions. Images are float32 RGB, sRGB primaries, 0..1."""
import cv2
import numpy as np

LUMA = np.array([0.2126, 0.7152, 0.0722], np.float32)

_M1 = np.array([[0.4122214708, 0.5363325363, 0.0514459929],
                [0.2119034982, 0.6806995451, 0.1073969566],
                [0.0883024619, 0.2817188376, 0.6299787005]], np.float32)
_M2 = np.array([[0.2104542553, 0.7936177850, -0.0040720468],
                [1.9779984951, -2.4285922050, 0.4505937099],
                [0.0259040371, 0.7827717662, -0.8086757660]], np.float32)
_M1_INV = np.linalg.inv(_M1).astype(np.float32)
_M2_INV = np.linalg.inv(_M2).astype(np.float32)


def to_linear(v):
    return np.where(v <= 0.04045, v / 12.92,
                    ((np.maximum(v, 0) + 0.055) / 1.055) ** 2.4).astype(np.float32)


def to_encoded(v):
    v = np.maximum(v, 0)
    return np.where(v <= 0.0031308, v * 12.92,
                    1.055 * v ** (1 / 2.4) - 0.055).astype(np.float32)


def luma(img):
    return cv2.transform(img, LUMA.reshape(1, 3))


def to_oklab(lin):
    return cv2.transform(np.cbrt(np.maximum(cv2.transform(lin, _M1), 0)), _M2)


def from_oklab(lab):
    return cv2.transform(cv2.transform(lab, _M2_INV) ** 3, _M1_INV)


def smoothstep(lo, hi, x):
    t = np.clip((x - lo) / (hi - lo), 0, 1)
    return t * t * (3 - 2 * t)
