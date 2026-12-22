def analyze(a):
    import csv, statistics, math

    path = Path(a["path"])
    kind = path.suffix.lower()
    if kind == ".csv":
        with path.open(encoding="utf-8-sig", newline="") as f:
            rows = list(csv.DictReader(f))
    elif kind == ".json":
        rows = json.loads(path.read_text(encoding="utf-8-sig"))
    elif kind in (".sqlite", ".sqlite3", ".db"):
        rows = a["_snapshot_rows"]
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
