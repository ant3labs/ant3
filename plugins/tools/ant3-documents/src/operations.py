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
