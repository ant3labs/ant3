"""Resolve the exact prebuilt archive for the native Rust host before Cargo runs."""
import gzip
import shutil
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
# v8 150.4.0 copies local paths unconditionally. Host build scripts and
# normal dependencies can then truncate the same library while rustc reads
# it. Populate its URL cache atomically before starting either compilation.
profile = os.environ.get("PROFILE", "release")
root = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / profile / "build/gn_out/obj"
root.mkdir(parents=True, exist_ok=True)
lib = root / ("rusty_v8.lib" if "windows" in target else "librusty_v8.a")
tmp = lib.with_suffix(".part")
with gzip.open(archive, "rb") as src, tmp.open("wb") as dst:
    shutil.copyfileobj(src, dst)
tmp.replace(lib)
lib.with_suffix(".sum").write_bytes(url.encode())
if "GITHUB_ENV" in os.environ:
    with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as out:
        print(f"RUSTY_V8_ARCHIVE={url}", file=out)
print(f"Verified {name} and prepared {lib}")
