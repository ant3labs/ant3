"""Summarize native tool receipts locally without exporting arguments, output or run IDs.

Set ANT3_BIN to select the ant3 executable. It must support the tool-usage command.
"""
import argparse
import json
import os
import subprocess
import time
from pathlib import Path


def report(path, since):
    result = subprocess.run(
        [os.environ.get("ANT3_BIN", "ant3"), "tool-usage", str(path.resolve()), "--since-ms", str(since)],
        check=True,
        stdout=subprocess.PIPE,
        text=True,
    )
    stats = json.loads(result.stdout)
    return dict(sorted(stats.items(), key=lambda pair: -pair[1].get("starts", 0)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("db", type=Path)
    parser.add_argument("--hours", type=float, help="Limit events to this many hours before now")
    args = parser.parse_args()
    since = int((time.time() - args.hours * 3600) * 1000) if args.hours else 0
    print(json.dumps(report(args.db, since), indent=2))
