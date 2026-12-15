"""Offline smoke checks for the isolated worker runtime."""

import base64
import runpy
import sqlite3
from pathlib import Path
from tempfile import TemporaryDirectory

tools = runpy.run_path(
    str(
        Path(__file__).resolve().parents[1]
        / "crates/ant3-worker/src/interaction/files.py"
    )
)
with TemporaryDirectory() as directory:
    root = Path(directory)
    for ext in ["docx", "xlsx", "pptx", "pdf"]:
        output = root / ("test." + ext)
        result = tools["document"](
            dict(
                output=str(output),
                sections=[dict(name="Test", rows=[["Hello 123"], ["42"]])],
            )
        )
        output.write_bytes(base64.b64decode(result["artifact"]))
        read = tools["document"](dict(path=str(output)))
        assert "Hello" in str(read), read
        if ext == "pdf":
            assert tools["render"](dict(path=output))["pages"] == 1
        print(ext, "ok")
    (root / "test.json").write_text('[{"x":3},{"x":5}]')
    (root / "test.csv").write_text("x\n3\n5\n")
    db = sqlite3.connect(root / "test.db")
    db.executescript("create table sample(x); insert into sample values (3),(5);")
    db.close()
    for ext in ["json", "csv", "db"]:
        data = tools["analyze"](
            dict(
                path=root / ("test." + ext),
                sql="select * from sample",
                column="x",
                chart=True,
            )
        )
        assert data["mean"] == 4 and data["frame"]
        print(ext, "ok")
    try:
        tools["analyze"](dict(path=root / "test.db", sql="delete from sample"))
        raise AssertionError("query allowed writing")
    except sqlite3.DatabaseError:
        pass
    from PIL import Image
    import subprocess

    still = root / "still.png"
    still.write_bytes(
        base64.b64decode(
            tools["create"](
                dict(output="still.png", width=128, height=128, background="white")
            )["artifact"]
        )
    )
    import json
    from unittest.mock import patch

    with (
        patch.dict("os.environ", ANT3_LOCAL_IMAGE_PORT="7860"),
        patch("http.client.HTTPConnection") as connect,
    ):
        server = connect.return_value
        reply = server.getresponse.return_value
        reply.status = 200
        reply.read.return_value = json.dumps(
            dict(images=[base64.b64encode(still.read_bytes()).decode()])
        )
        result = tools["create"](
            dict(output="model.png", prompt="blue sky", width=128, height=128)
        )
        connect.assert_called_once_with("127.0.0.1", 7860, timeout=50)
        method, path, payload, _ = server.request.call_args.args
        assert (method, path) == ("POST", "/sdapi/v1/txt2img")
        assert json.loads(payload) == dict(
            prompt="blue sky", width=128, height=128, steps=20
        )
        assert result["dimensions"] == (128, 128)
    changed = root / "changed.png"
    changed.write_bytes(
        base64.b64decode(
            tools["create"](
                dict(
                    output="changed.png",
                    path=still,
                    shapes=[dict(region=[10, 10, 20, 20], color="blue")],
                )
            )["artifact"]
        )
    )
    delta = tools["inspect"](
        dict(path=still, compare=changed, crop=[0, 0, 50, 50], zoom=2)
    )
    assert delta["difference"]["changed_pixels"] == 400
    source = root / "sample.mp4"
    subprocess.run(
        [
            "ffmpeg",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=160x120:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=2",
            "-shortest",
            str(source),
        ],
        check=True,
    )
    assert tools["media"](dict(path=source, action="audio"))["rms"] > 0
    for name in ["frame.png", "clip.mp4", "audio.wav"]:
        out = root / name
        out.write_bytes(
            base64.b64decode(
                tools["media"](dict(path=source, output=name, start=0.5, duration=1))[
                    "artifact"
                ]
            )
        )
        if name == "frame.png":
            assert Image.open(out).size == (160, 120)
        else:
            assert (
                abs(float(tools["media"](dict(path=out))["format"]["duration"]) - 1)
                < 0.1
            )
    print("images and media ok")
