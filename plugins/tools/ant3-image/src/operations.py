def ocr(im):
    if sys.platform == "darwin":
        import Vision, Foundation

        request = Vision.VNRecognizeTextRequest.alloc().init()
        request.setRecognitionLanguages_(["zh-Hans", "en-US"])
        handler = Vision.VNImageRequestHandler.alloc().initWithData_options_(
            Foundation.NSData.dataWithData_(png(im)),
            Foundation.NSDictionary.dictionary(),
        )
        ok, _ = handler.performRequests_error_([request], None)
        check(ok, "ocr_failed")
        return [
            str(c.string()) for r in request.results() for c in r.topCandidates_(1)
        ][:500]
    import subprocess

    return (
        subprocess.check_output(
            ["tesseract", "stdin", "stdout"], input=png(im), timeout=25
        )
        .decode()
        .splitlines()[:500]
    )


def region(im, crop):
    if not crop:
        return im
    x, y, w, h = crop
    check(
        min(x, y) >= 0 and min(w, h) > 0 and x + w <= im.width and y + h <= im.height,
        "invalid_image_region",
    )
    return im.crop((x, y, x + w, y + h))


def inspect(a):
    original = image(a["path"])
    im = region(original, a.get("crop"))
    result = {"original": original.size, "region": im.size}
    if a.get("compare"):
        result["difference"] = difference(
            im, region(image(a["compare"]), a.get("crop"))
        )
    if a.get("ocr"):
        result["lines"] = ocr(im)
    if "zoom" in a:
        factor = a["zoom"]
        check(
            0.1 <= factor <= 8 and im.width * im.height * factor**2 <= 20000000,
            "zoom_out_of_range",
        )
        im = im.resize(tuple(max(1, round(n * factor)) for n in im.size))
    return dict(result, frame=frame(im))


def create(a):
    from PIL import ImageDraw

    check(Path(a["output"]).suffix.lower() == ".png", "png_output_required")
    w, h = a.get("width", 768), a.get("height", 768)
    check(16 <= w <= 2048 and 16 <= h <= 2048, "invalid_dimensions")
    if a.get("prompt"):
        # Only a local, explicitly configured image service. No inherited proxies or redirects.
        import os, http.client

        port = os.environ.get("ANT3_LOCAL_IMAGE_PORT")
        check(port and port.isnumeric(), "local_image_model_required")
        server = http.client.HTTPConnection("127.0.0.1", int(port), timeout=50)
        server.request(
            "POST",
            "/sdapi/v1/txt2img",
            json.dumps(dict(prompt=a["prompt"], width=w, height=h, steps=20)),
            {"Content-Type": "application/json"},
        )
        reply = server.getresponse()
        check(reply.status == 200, "local_image_service_error")
        im = image(
            io.BytesIO(base64.b64decode(json.loads(reply.read(16000000))["images"][0]))
        )
    elif "path" in a:
        im = region(image(a["path"]), a.get("crop"))
    else:
        im = Image.new("RGBA", (w, h), a.get("background", "transparent"))
    draw = ImageDraw.Draw(im)
    for item in a.get("shapes", []):
        x, y, width, height = item["region"]
        check(
            x >= 0
            and y >= 0
            and width > 0
            and height > 0
            and x + width <= im.width
            and y + height <= im.height,
            "invalid_region",
        )
        bounds = (x, y, x + width - 1, y + height - 1)
        if item.get("kind") == "ellipse":
            draw.ellipse(bounds, fill=item["color"])
        else:
            draw.rectangle(bounds, fill=item["color"])
    return artifact(png(im), dimensions=im.size)
