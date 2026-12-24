"""Summarize native tool receipts locally without exporting arguments, output or run IDs."""
import argparse
import hashlib
import json
import math
import sqlite3
import time
from collections import Counter, defaultdict
from pathlib import Path

def report(path, since):
    db = sqlite3.connect(path.resolve().as_uri() + "?mode=ro", uri=True)
    pending, seen = {}, set()
    stats, durations, runs = defaultdict(Counter), defaultdict(list), defaultdict(set)
    for run, kind, at, body in db.execute("""
        SELECT subject,kind,at,body FROM events
        WHERE kind IN ('execution.tool_started','execution.tool_completed') AND at>=?
        ORDER BY seq""", (since,)):
        event = json.loads(body)['data']
        started = kind == 'execution.tool_started'
        call = event.get('call', event)
        name = call['name']
        key = run, call['id']
        row = stats[name]
        runs[name].add(run)
        if started:
            if 'arguments' in call:
                args = json.dumps(call['arguments'], sort_keys=True).encode()
                fingerprint = run, name, hashlib.sha256(args).digest()
                row['same_args'] += fingerprint in seen
                seen.add(fingerprint)
            row['starts'] += 1
            pending[key] = at
            continue
        begin = pending.pop(key, None)
        row['receipts'] += 1
        metrics = event.get('metrics', {})
        output = event['output']['content']
        if not isinstance(output, dict):
            output = {}
        receipt = event.get('receipt') or {}
        failure = receipt.get('error') or {}
        error = failure.get('code', output.get('error'))
        if output.get('cancelled') or error == 'cancelled':
            state = 'cancelled'
        elif error is not None or output.get('success') is False or output.get('exit_code'):
            state = 'error'
        else:
            state = 'running' if output.get('running') else 'returned'
        outcome = receipt.get("outcome") or metrics.get("outcome", state)
        row[outcome] += 1
        if outcome == "error":
            details = failure.get("details", output.get("details"))
            status = details.get("status") if isinstance(details, dict) else None
            if error in ("web_http_error", "web_redirect_requires_review") and isinstance(status, int) and 100 <= status <= 599:
                row[f"http_{status}"] += 1
            # Never promote arbitrary messages, paths or URLs into report keys.
            if error in ("web_http_error", "web_redirect_requires_review", "web_timeout", "web_request_failed",
                         "web_text_required", "invalid_arguments", "browser_navigation_failed"):
                row["reason_" + error] += 1
            elif output.get("exit_code"):
                row["reason_exit_code"] += 1
            else:
                row["reason_other"] += 1
        if 'elapsed_ms' in metrics:
            durations[name].append(metrics['elapsed_ms'])
            row['timed'] += 1
        elif begin is not None and at >= begin:
            durations[name].append(at - begin)
            row['estimated'] += 1
    db.close()
    for name, counts in stats.items():
        times = sorted(durations[name])
        counts['runs'] = len(runs[name])
        if times:
            for percentile in (50, 95):
                counts[f'p{percentile}_ms'] = times[math.ceil(len(times)*percentile/100)-1]
    return dict(sorted(stats.items(), key=lambda pair: -pair[1]['starts']))

if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('db', type=Path)
    parser.add_argument('--hours', type=float, help='Limit events to this many hours before now')
    args = parser.parse_args()
    since = int((time.time()-args.hours*3600)*1000) if args.hours else 0
    print(json.dumps(report(args.db, since), indent=2))
