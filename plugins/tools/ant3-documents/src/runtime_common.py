"""Isolated file adapters. Only the Rust caller resolves workspace paths."""

import base64
import io
import json
import sys
from pathlib import Path
from PIL import Image, ImageOps, ImageChops

Image.MAX_IMAGE_PIXELS = 20_000_000


def check(condition, code):
    if not condition:
        raise ValueError(code)


def image(path):
    with Image.open(path) as source:
        check(source.width * source.height <= Image.MAX_IMAGE_PIXELS, "image_too_large")
        return ImageOps.exif_transpose(source).convert("RGBA")


def png(im):
    stream = io.BytesIO()
    im.save(stream, format="PNG")
    return stream.getvalue()


def frame(im):
    im.thumbnail((1920, 1920))
    return base64.b64encode(png(im)).decode()


def difference(first, second):
    check(first.size == second.size, "image_size_mismatch")
    diff = ImageChops.difference(first, second)
    bands = diff.split()
    mask = bands[0]
    for band in bands[1:]:
        mask = ImageChops.lighter(mask, band)
    return {
        "changed_pixels": first.width * first.height - mask.histogram()[0],
        "bounds": mask.getbbox(),
    }


def artifact(data, **meta):
    check(0 < len(data) <= 32000000, "invalid_output_size")
    return dict(meta, artifact=base64.b64encode(data).decode())
