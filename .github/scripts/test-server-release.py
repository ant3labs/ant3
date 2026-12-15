"""Exercise the promotion gate locally without GitHub or a cross compiler."""
from pathlib import Path
import json
import runpy
import tempfile
import unittest

release = runpy.run_path(str(Path(__file__).with_name("server-release.py")))
gate = release["gate"]


class Promotion(unittest.TestCase):
    def test_requires_exactly_the_verified_set(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory)
            gate.__globals__["OUT"] = out
            with self.assertRaises(FileNotFoundError):
                gate()
            for target in release["TARGETS"]:
                package = release["asset"](target)
                package.write_bytes(target.encode())
                manifest = out / f"{target}.json"
                record = dict(target=target, revision=release["REV"], name=package.name,
                              sha256=release["digest"](package))
                manifest.write_text(json.dumps(record))
            self.assertEqual(len(set(gate())), 7)
            self.assertEqual(len((out / "SHA256SUMS").read_text().splitlines()), 6)
            manifest.write_text(json.dumps(dict(record, revision="different")))
            with self.assertRaises(RuntimeError):
                gate()
            manifest.write_text(json.dumps(record))
            package.write_bytes(b"tampered")
            with self.assertRaises(RuntimeError):
                gate()


if __name__ == "__main__":
    unittest.main()
