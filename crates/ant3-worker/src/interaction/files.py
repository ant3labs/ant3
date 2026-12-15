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


def render(a):
    path = Path(a["path"])
    kind = path.suffix.lower()
    if kind == ".pdf":
        import pypdfium2 as pdf

        doc = pdf.PdfDocument(str(path))
        n = a.get("page", 1)
        check(1 <= n <= len(doc), "invalid_pdf_page")
        page = doc[n - 1]
        scale = min(2, 1920 / max(page.get_size()))
        return dict(
            pages=len(doc), page=n, frame=frame(page.render(scale=scale).to_pil())
        )
    check(
        kind in (".html", ".htm", ".svg") and path.stat().st_size <= 8000000,
        "invalid_render_input",
    )
    from playwright.sync_api import sync_playwright

    times = a.get("times_ms", [0])
    check(
        1 <= len(times) <= 8
        and times == sorted(times)
        and 0 <= times[0] <= times[-1] <= 30000,
        "invalid_times",
    )
    w, h = a.get("width", 1000), a.get("height", 720)
    check(100 <= w <= 1920 and 100 <= h <= 1600, "invalid_viewport")
    chrome = Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
    frames, errors = [], []
    with sync_playwright() as pw:
        browser = pw.chromium.launch(
            executable_path=str(chrome) if chrome.exists() else None,
            chromium_sandbox=True,
        )
        page = browser.new_page(
            viewport={"width": w, "height": h},
            offline=True,
            service_workers="block",
            accept_downloads=False,
        )
        page.route("**/*", lambda route: route.abort())
        page.on("pageerror", lambda error: errors.append(str(error)[:250]))
        page.set_default_timeout(5000)
        page.clock.install(time=1700000000000)
        page.clock.pause_at(1700000001000)
        page.set_content(
            path.read_text(encoding="utf-8-sig"), wait_until="domcontentloaded"
        )
        prev = 0
        for ms in times:
            if ms > prev:
                page.clock.run_for(ms - prev)
            page.evaluate(
                """t => {
                document.querySelectorAll('svg').forEach(s=>{s.pauseAnimations();s.setCurrentTime(t/1000)});
                document.getAnimations().forEach(a=>{a.pause();a.currentTime=t});
            }""",
                ms,
            )
            frames.append(Image.open(io.BytesIO(page.screenshot())).convert("RGBA"))
            prev = ms
        extent = page.evaluate(
            "() => [document.documentElement.scrollWidth,document.documentElement.scrollHeight]"
        )
        browser.close()
    deltas = [difference(x, y) for x, y in zip(frames, frames[1:])]
    for im in frames:
        im.thumbnail((800, 520) if len(frames) > 1 else (1920, 1600))
    cols = min(len(frames), 2)
    w2, h2 = frames[0].size
    sheet = Image.new(
        "RGB", (w2 * cols, h2 * ((len(frames) + cols - 1) // cols)), "white"
    )
    for i, im in enumerate(frames):
        sheet.paste(im, (i % cols * w2, i // cols * h2))
    return dict(
        times_ms=times,
        differences=deltas,
        viewport=[w, h],
        extent=extent,
        errors=errors[:10],
        frame=frame(sheet),
    )


def read_document(path):
    path = Path(path)
    kind = path.suffix.lower()
    if kind in (".xlsx", ".docx", ".pptx"):
        from zipfile import ZipFile

        with ZipFile(path) as archive:
            check(
                sum(x.file_size for x in archive.infolist()) < 64000000,
                "archive_too_large",
            )
    if kind == ".pdf":
        import pypdfium2 as pdf

        doc = pdf.PdfDocument(str(path))
        check(len(doc) <= 500, "too_many_pages")
        return [
            {"name": str(i + 1), "rows": [[page.get_textpage().get_text_bounded()]]}
            for i, page in enumerate(doc)
        ]
    if kind == ".docx":
        import docx

        doc = docx.Document(path)
        return [{"name": "document", "rows": [[p.text] for p in doc.paragraphs]}] + [
            {
                "name": f"table{i + 1}",
                "rows": [[cell.text for cell in row.cells] for row in t.rows],
            }
            for i, t in enumerate(doc.tables)
        ]
    if kind == ".xlsx":
        import openpyxl

        book = openpyxl.load_workbook(path, read_only=True, keep_links=False)
        check(
            sum((sheet.max_row or 0) * (sheet.max_column or 0) for sheet in book)
            < 500000,
            "too_many_cells",
        )
        return [{"name": s.title, "rows": list(s.values)} for s in book]
    if kind == ".pptx":
        import pptx

        doc = pptx.Presentation(path)
        return [
            {
                "name": str(i + 1),
                "rows": [[s.text] for s in slide.shapes if s.has_text_frame]
                + [
                    [cell.text for cell in row.cells]
                    for s in slide.shapes
                    if s.has_table
                    for row in s.table.rows
                ],
            }
            for i, slide in enumerate(doc.slides)
        ]
    raise ValueError("unsupported_document")


def document(a):
    sections = read_document(a["path"]) if "path" in a else a["sections"]
    if "output" not in a:
        index = a.get("section", 1) - 1
        check(0 <= index < len(sections), "section_out_of_range")
        off = a.get("offset", 0)
        selected = sections[index]
        return dict(
            sections=len(sections),
            name=selected["name"],
            rows=selected["rows"][off : off + 100],
            total=len(selected["rows"]),
        )
    stream = io.BytesIO()
    kind = Path(a["output"]).suffix.lower()

    def lines(section):
        return [
            "\t".join("" if x is None else str(x) for x in row)
            for row in section["rows"]
        ]

    if kind == ".docx":
        import docx

        doc = docx.Document()
        for section in sections:
            for line in lines(section):
                doc.add_paragraph(line)
        doc.save(stream)
    elif kind == ".xlsx":
        import openpyxl
        from openpyxl.cell import WriteOnlyCell

        doc = openpyxl.Workbook(write_only=True)
        for section in sections:
            sheet = doc.create_sheet(section["name"])
            for row in section["rows"]:
                cells = [WriteOnlyCell(sheet, value=v) for v in row]
                for cell in cells:
                    if cell.data_type == "f":
                        cell.data_type = "s"
                sheet.append(cells)
        doc.save(stream)
    elif kind == ".pptx":
        import pptx

        doc = pptx.Presentation()
        for section in sections:
            slide = doc.slides.add_slide(doc.slide_layouts[6])
            frame = slide.shapes.add_textbox(
                400000, 400000, 8300000, 6000000
            ).text_frame
            frame.word_wrap = True
            frame.text = "\n".join(lines(section))
        doc.save(stream)
    elif kind == ".pdf":
        from reportlab.pdfgen.canvas import Canvas
        from reportlab.pdfbase import pdfmetrics
        from reportlab.pdfbase.cidfonts import UnicodeCIDFont

        pdfmetrics.registerFont(UnicodeCIDFont("STSong-Light"))
        doc = Canvas(stream, pagesize=(600, 840))
        for section in sections:
            y = 800
            for line in "\n".join(lines(section)).expandtabs(4).split("\n"):
                for i in range(0, max(1, len(line)), 42):
                    if y < 40:
                        doc.showPage()
                        y = 800
                    doc.setFont("STSong-Light", 12)
                    doc.drawString(36, y, line[i : i + 42])
                    y -= 18
            doc.showPage()
        doc.save()
    else:
        raise ValueError("unsupported_document")
    return artifact(
        stream.getvalue(), sections=len(sections), conversion="text_and_values"
    )


def artifact(data, **meta):
    check(0 < len(data) <= 32000000, "invalid_output_size")
    return dict(meta, artifact=base64.b64encode(data).decode())


def analyze(a):
    import csv, statistics, sqlite3, math

    path = Path(a["path"])
    kind = path.suffix.lower()
    if kind == ".csv":
        with path.open(encoding="utf-8-sig", newline="") as f:
            rows = list(csv.DictReader(f))
    elif kind == ".json":
        rows = json.loads(path.read_text(encoding="utf-8-sig"))
    elif kind in (".sqlite", ".sqlite3", ".db"):
        db = sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)
        db.execute("PRAGMA query_only=ON")
        db.execute("PRAGMA trusted_schema=OFF")
        db.set_authorizer(
            lambda op, *args: (
                sqlite3.SQLITE_OK
                if op
                in (
                    sqlite3.SQLITE_READ,
                    sqlite3.SQLITE_SELECT,
                    sqlite3.SQLITE_FUNCTION,
                    sqlite3.SQLITE_RECURSIVE,
                )
                else sqlite3.SQLITE_DENY
            )
        )
        db.setlimit(sqlite3.SQLITE_LIMIT_LENGTH, 1000000)
        db.row_factory = sqlite3.Row
        rows = [dict(r) for r in db.execute(a["sql"]).fetchmany(100001)]
    else:
        raise ValueError("unsupported_data")
    check(
        isinstance(rows, list)
        and len(rows) <= 100000
        and all(isinstance(row, dict) for row in rows),
        "expected_records",
    )
    field = a.get("column")
    summary = dict(count=len(rows), sample=rows[:20])
    if not field:
        return summary
    values = [float(r[field]) for r in rows if r.get(field) not in (None, "")]
    check(values and all(map(math.isfinite, values)), "invalid_numeric_data")
    summary.update(
        valid=len(values),
        minimum=min(values),
        maximum=max(values),
        total=math.fsum(values),
        mean=statistics.mean(values),
        median=statistics.median(values),
    )
    if a.get("chart"):
        from PIL import ImageDraw

        im = Image.new("RGB", (960, 480), "white")
        draw = ImageDraw.Draw(im)
        lo, hi = min(0, min(values)), max(0, max(values))

        def y(v):
            return 440 - 384 * (v - lo) / (hi - lo or 1)

        draw.text(
            (42, 12),
            f"{field}    [{lo:g}, {hi:g}]   n={len(values)}",
            fill="black",
            font_size=20,
        )
        draw.line((42, y(0), 928, y(0)), fill="#aaaaaa")
        points = [
            (42 + 880 * i / max(1, len(values) - 1), y(v)) for i, v in enumerate(values)
        ]
        if len(points) == 1:
            draw.ellipse((39, y(values[0]) - 3, 45, y(values[0]) + 3), fill="#1866ab")
        else:
            draw.line(points, fill="#1866ab", width=3)
        summary["frame"] = frame(im)
    return summary


def media(a):
    import subprocess, tempfile, math

    path = Path(a["path"])
    check(
        path.suffix.lower()
        in (
            ".wav",
            ".mp3",
            ".mp4",
            ".m4a",
            ".aiff",
            ".flac",
            ".ogg",
            ".webm",
            ".mkv",
            ".mov",
            ".m4v",
            ".aac",
        ),
        "unsupported_media",
    )
    limits = [
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        "mov,mp4,m4a,3gp,3g2,mj2,wav,mp3,flac,ogg,aac,aiff,matroska,webm",
    ]
    cmd = [
        "ffmpeg",
        "-nostdin",
        "-loglevel",
        "error",
        *limits,
        "-ss",
        str(float(a.get("start", 0))),
        "-i",
        str(path),
        "-t",
        str(min(600, float(a.get("duration", 600)))),
    ]
    if "output" in a:
        ext = Path(a["output"]).suffix.lower()
        check(
            ext in (".mp4", ".webm", ".wav", ".mp3", ".m4a", ".flac", ".png", ".jpg"),
            "unsupported_output",
        )
        options = ["-frames:v", "1"] if ext in (".png", ".jpg") else []
        with tempfile.TemporaryDirectory() as folder:
            target = Path(folder) / ("out" + ext)
            subprocess.run(
                cmd + options + ["-fs", "33000000", str(target)], check=True, timeout=50
            )
            return artifact(target.read_bytes())
    info = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            *limits,
            "-of",
            "json",
            "-show_entries",
            "format=duration:stream=codec_name,codec_type,width,height,sample_rate,channels",
            str(path),
        ],
        timeout=8,
    )
    result = json.loads(info)
    if a.get("action") in ("audio", "transcribe"):
        import numpy as np

        data = subprocess.check_output(
            cmd + ["-vn", "-ar", "16000", "-ac", "1", "-f", "f32le", "pipe:1"],
            timeout=30,
        )
        samples = np.frombuffer(data, dtype="<f4")
        check(samples.size > 0, "empty_audio")
        result.update(
            peak=float(np.abs(samples).max()), rms=float(np.sqrt(np.mean(samples**2)))
        )
        if a["action"] == "transcribe":
            from pywhispercpp.model import Model

            model = Path(sys.prefix) / "ggml-tiny.bin"
            check(model.is_file(), "missing_whisper_model")
            asr = Model(
                str(model),
                n_threads=4,
                print_realtime=False,
                print_progress=False,
                language=a.get("language", "auto"),
            )
            result["segments"] = [
                dict(start_ms=r.t0 * 10, end_ms=r.t1 * 10, text=r.text)
                for r in asr.transcribe(samples)
            ]
    return result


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


if __name__ == "__main__":
    try:
        result = {
            "visual_inspect": inspect,
            "render_preview": render,
            "document_read": document,
            "document_export": document,
            "data_analysis": analyze,
            "media_inspect": media,
            "media_export": media,
            "image_create": create,
        }[sys.argv[1]](json.load(sys.stdin))
        payload = json.dumps(result, allow_nan=False, default=str)
        check(
            len(payload) < (45000000 if "artifact" in result else 10000000),
            "output_too_large",
        )
        print(payload)
    except (ImportError, FileNotFoundError):
        print(json.dumps({"error": "file_backend_unavailable"}))
    except Exception as exc:
        code = (
            str(exc)
            if type(exc) is ValueError and str(exc).replace("_", "").isalpha()
            else "file_processing_failed"
        )
        print(json.dumps({"error": code[:80]}))
