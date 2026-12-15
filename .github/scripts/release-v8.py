"""Resolve the exact prebuilt archive for the native Rust host before Cargo runs."""
import hashlib
import os
from pathlib import Path
import re
import subprocess

target = os.environ["TARGET"]
host = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]
if host != target:
    raise SystemExit(f"Expected native {target}, got {host}")
version = re.search(r'name = "v8"\s+version = "([0-9.]+)"', Path("Cargo.lock").read_text())[1]
digest, name = next(line.split() for line in Path(__file__).with_name("v8.sha256").read_text().splitlines()
                    if f"_{target}." in line)
archive = Path(".release-v8", name).absolute()
archive.parent.mkdir(exist_ok=True)
url = f"https://github.com/denoland/rusty_v8/releases/download/v{version}/{name}"
for attempt in range(2):
    if not archive.exists():
        subprocess.run(["curl", "--fail", "--location", "--retry", "5", "--retry-all-errors",
                        "--output", str(archive), url], check=True)
    if hashlib.sha256(archive.read_bytes()).hexdigest() == digest:
        break
    archive.unlink()
else:
    raise SystemExit("V8 checksum mismatch")
with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as out:
    print(f"RUSTY_V8_ARCHIVE={archive}", file=out)
