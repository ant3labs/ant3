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
