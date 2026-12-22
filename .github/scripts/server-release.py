"""Build host packages, smoke-test the extracted executable and gate release assets."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile

OUT = Path("target/server-dist").resolve()
VERSION = re.search(r'\[workspace.package\]\s+version = "(\d+\.\d+\.\d+)"', Path("Cargo.toml").read_text())[1]
REV = subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip()
TARGETS = [f"{arch}-{system}" for arch in ("x86_64", "aarch64")
           for system in ("unknown-linux-gnu", "apple-darwin", "pc-windows-msvc")]


def asset(target):
    arch = target.split("-")[0]
    system = "windows" if "windows" in target else "linux" if "linux" in target else "macos"
    return OUT / f"ant3-v{VERSION}-{system}-{arch}.{'zip' if system == 'windows' else 'tar.gz'}"


def digest(path):
    with path.open("rb") as src:
        h = hashlib.sha256()
        for chunk in iter(lambda: src.read(1024 * 1024), b""):
            h.update(chunk)
        return h.hexdigest()


def notices(target, out):
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target]))
    files = {}
    with out.open("w", encoding="utf-8") as f:
        for pkg in sorted(metadata["packages"], key=lambda p: p["name"]):
            root = Path(pkg["manifest_path"]).parent
            if root.parent == Path("crates").resolve():
                continue
            label = f'{pkg["name"]} {pkg["version"]}'
            print(label, pkg["license"] or "see package", pkg["repository"] or "", file=f)
            for path in sorted(root.iterdir()):
                if path.name.upper().startswith(("LICENSE", "COPYING", "NOTICE")) and path.is_file():
                    files.setdefault(path.read_text(encoding="utf-8", errors="replace"), []).append(label)
        for label, path in [("Obscura", Path("plugins/tools/ant3-browser/vendor/obscura/LICENSE")),
                            ("V8", Path(__file__).with_name("V8-LICENSE"))]:
            files.setdefault(path.read_text(encoding="utf-8"), []).append(label)
        for body, names in files.items():
            print("\n", ", ".join(names), "\n", body, file=f)


def smoke(archive, target, exe, tmp):
    data, dest = tmp / "data", tmp / "install dir"
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith(
        ("ANT3_", "OPENAI_", "ANTHROPIC_", "CODEX_", "GH_", "GITHUB_"))}
    env.update(HOME=str(tmp), USERPROFILE=str(tmp), NO_PROXY="127.0.0.1,localhost")
    common = dict(cwd=tmp, env=env)
    binary = tmp / exe
    version = f"ant3 {VERSION} {target} {REV}"

    def run(*args, reject=False):
        cmd = [binary, "--data-dir", data, "--json", *args]
        result = subprocess.run(cmd, capture_output=True, timeout=90, **common)
        if reject:
            if not result.returncode or b"SHA256 mismatch" not in result.stderr:
                raise RuntimeError(result)
            return
        if result.returncode:
            raise RuntimeError(result)
        return json.loads(result.stdout)

    def verify():
        actual = subprocess.check_output([binary, "--version"], **common).decode().strip()
        if actual != version:
            raise RuntimeError((actual, version))

    verify()
    run("install", "--bin-dir", dest)
    binary = dest / exe
    verify()
    run("doctor", "--harness")
    if run("status")["state"] != "stopped":
        raise RuntimeError("unexpected live server")
    with subprocess.Popen([binary, "--data-dir", data, "up", "--port", "0"],
                          stdout=subprocess.DEVNULL, **common) as server:
        try:
            deadline = time.monotonic() + 60
            while time.monotonic() < deadline and server.poll() is None:
                state = run("status")
                if state["state"] == "running":
                    break
                time.sleep(0.25)
            else:
                raise RuntimeError("server failed to start")
            run("doctor", "--port", str(state["port"]))
            token = (data / "token").read_bytes()
            state = run("restart")
            run("doctor", "--port", str(state["port"]))
            run("stop")
            if server.wait(timeout=30) or run("status")["state"] != "stopped":
                raise RuntimeError("shutdown failed")
        finally:
            if server.poll() is None:
                server.kill()
    run("update", "--from", archive, "--sha256", "0" * 64, reject=True)
    verify()
    run("update", "--from", archive, "--sha256", digest(archive))
    verify()
    run("uninstall", "--bin-dir", dest)
    # Windows cannot delete a mapped image until the process exits. Allow
    # the cleanup helper to finish before removing the temporary directory.
    if os.name == "nt":
        deadline = time.monotonic() + 30
        while any(dest.glob(".ant3-*.old")):
            if time.monotonic() >= deadline:
                raise RuntimeError("pending executable cleanup")
            time.sleep(0.25)
    if binary.exists() or not (data / "ant3.db").is_file() or (data / "token").read_bytes() != token:
        raise RuntimeError("uninstall or data retention failed")
    print("Verified installation, Harness, health, restart, stop, checksum rejection, update and uninstall")


def package(target):
    if target not in TARGETS:
        raise ValueError(target)
    archive = asset(target)
    exe = "ant3.exe" if archive.suffix == ".zip" else "ant3"
    binary = Path("target/release") / exe
    OUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        notice = tmp / "THIRD-PARTY-NOTICES.txt"
        notices(target, notice)
        files = [binary, notice, Path("LICENSE"), Path("docs/server-install.md")]
        if exe.endswith(".exe"):
            with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=3) as z:
                for path in files:
                    z.write(path, path.name)
            with zipfile.ZipFile(archive) as z:
                z.extract(exe, tmp)
        else:
            with tarfile.open(archive, "w:gz", compresslevel=3) as t:
                for path in files:
                    t.add(path, arcname=path.name)
            with tarfile.open(archive) as t, (tmp / exe).open("wb") as dst:
                shutil.copyfileobj(t.extractfile(exe), dst)
                (tmp / exe).chmod(t.getmember(exe).mode)
        smoke(archive, target, exe, tmp)
    (OUT / f"{target}.json").write_text(json.dumps(
        dict(target=target, revision=REV, name=archive.name, sha256=digest(archive))))


def gate():
    sums = []
    for target in TARGETS:
        path = asset(target)
        record = json.loads((OUT / f"{target}.json").read_bytes())
        if record != dict(target=target, revision=REV, name=path.name, sha256=digest(path)):
            raise RuntimeError(f"Invalid release artifact for {target}")
        sums.append(f"{record['sha256']}  {path.name}\n")
    (OUT / "SHA256SUMS").write_bytes("".join(sorted(sums)).encode())
    return [str(asset(t)) for t in TARGETS] + [str(OUT / "SHA256SUMS")]


if __name__ == "__main__":
    if sys.argv[1] == "package":
        package(os.environ["TARGET"])
    elif sys.argv[1] == "verify":
        gate()
    elif sys.argv[1] == "publish":
        paths = gate()
        tag = f"v{VERSION}"
        if REV != os.environ["GITHUB_SHA"] or os.environ["GITHUB_REF"] != "refs/heads/main":
            raise SystemExit("Release requires the checked-out main commit")
        subprocess.run(["gh", "release", "create", tag, "--target", REV,
                        "--title", f"Ant³ Server {tag}", "--notes-file", "docs/server-install.md",
                        *paths], check=True)
    else:
        raise SystemExit("expected package, verify or publish")
