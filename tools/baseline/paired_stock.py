"""Offline analysis for the two parts of the M3 Stock calibration."""

import json
import math
import re
import statistics
import sys
from pathlib import Path


LIMITS = dict(avg_fps=1, one_pct_low_fps=3, avg_gpu_w=1.5,
              joules_per_frame=2, avg_gpu_clock_mhz=1)
PAIRS = [(1, 2, 3), (6, 4, 5), (7, 8, 9), (12, 10, 11)]


def load(folder, number):
    log = (folder / "run.log").read_text(encoding="utf-8")
    match = re.search(rf"^{number} Some\(\((\d+), (true|false)\)\)", log, re.M)
    if not match:
        raise ValueError(f"No warm-up record for run {number}")
    run = json.loads((folder / f"run-{number}.json").read_text())
    samples = json.loads((folder / f"samples-{number}.json").read_text())
    usage = [s["gpu_usage_pct"] for s in samples if s["gpu_usage_pct"] is not None]
    valid = (match[2] == "true" and abs(run["duration_s"] - 45) <= 0.9
             and len(usage) >= 8 and sum(u < 85 for u in usage) <= len(usage) / 5
             and all(run.get(k) and math.isfinite(run[k]) and run[k] > 0 for k in LIMITS))
    return dict(valid=valid, warmup_ms=int(match[1]), metrics=run)


def report(root):
    runs = {i: load(root if i <= 3 else root / "continued", i) for i in range(1, 13)}
    pairs = []
    for single, a, b in PAIRS:
        row = dict(single=single, reference=[a, b], within_limits=None)
        if all(runs[i]["valid"] for i in (single, a, b)):
            errors = {}
            for key in LIMITS:
                reference = statistics.mean(runs[i]["metrics"][key] for i in (a, b))
                errors[key] = 100 * (runs[single]["metrics"][key] / reference - 1)
            row.update(error_pct=errors,
                       within_limits=all(abs(errors[k]) <= LIMITS[k] for k in LIMITS))
        pairs.append(row)
    valid = [r for r in runs.values() if r["valid"]]
    summary = {}
    if len(valid) >= 2:
        for key in LIMITS:
            values = [r["metrics"][key] for r in valid]
            avg = statistics.mean(values)
            summary[key] = dict(mean=avg, cv_pct=100 * statistics.stdev(values) / avg)
    return dict(valid=len(valid), summary=summary, pairs=pairs,
                warmup_ms=[r["warmup_ms"] for r in runs.values()])


if __name__ == "__main__":
    print(json.dumps(report(Path(sys.argv[1])), indent=2, allow_nan=False))
