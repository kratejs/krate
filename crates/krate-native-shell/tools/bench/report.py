#!/usr/bin/env python3
"""Tables of what bench.py wrote: report.py FILE...

A value is the median of the runs, with the smallest and largest run in
brackets. For lists inside a run (frames, clicks) a run's value is the
percentile of its own list.
"""
import collections
import json
import statistics
import sys


def percentile(values, p):
    v = sorted(values)
    return v[min(len(v) - 1, round(p / 100 * (len(v) - 1)))] if v else float("nan")


def rows(app, scale, result):
    """Names and values of one run."""
    for key, value in result.items():
        if key == "procs" or key == "inner":
            continue
        if isinstance(value, (int, float)) and not isinstance(value, bool):
            yield f"{app} {key}", value
        elif isinstance(value, list) and value and isinstance(value[0], dict):
            # The first time runs cold code in every engine.
            yield f"{app} {key} first total", value[0]["total"]
            for k in ("script", "layout", "frame", "total"):
                yield f"{app} {key} {k}", statistics.median(v[k] for v in value[1:] or value)
            yield f"{app} {key} failed checks", sum(not v["ok"] for v in value)
        elif isinstance(value, list) and value:
            yield f"{app} {key} p50", percentile(value, 50)
            yield f"{app} {key} p95", percentile(value, 95)
        elif isinstance(value, dict):
            for k, v in value.items():
                name = f"{app} {key} {k}" + (f" x{scale}" if scale != 1 else "")
                if isinstance(v, list):
                    if not v:
                        yield f"{name} frames", 0
                        continue
                    for p in (50, 95, 99):
                        yield f"{name} p{p}", percentile(v, p)
                    # A frame that took the time of more than one and a half.
                    lost = sum(max(0, round(t / (1000 / 60)) - 1) for t in v)
                    yield f"{name} dropped %", 100 * lost / (lost + len(v))
                    yield f"{name} fps", 1000 * len(v) / sum(v)
                else:
                    yield name, v


def main():
    found = collections.defaultdict(lambda: collections.defaultdict(list))
    loads = collections.defaultdict(list)
    errors = []
    for path in sys.argv[1:]:
        for line in open(path):
            r = json.loads(line)
            if "error" in r["result"]:
                errors.append(f"{r['suite']} {r['app']} {r['kind']} round {r['round']}: {r['result']['error']}")
                continue
            loads[r["suite"]] += r["load"]
            for name, value in rows(r["app"], r["scale"], r["result"]):
                found[(r["suite"], name)][r["kind"]].append(value)
    kinds = sorted({k for v in found.values() for k in v}, reverse=True)
    print("| suite | what | " + " | ".join(kinds) + " | runs |")
    print("| --- | --- |" + " ---: |" * (len(kinds) + 1))
    for (suite, name), by in found.items():
        cells = [f"{statistics.median(v):.1f} [{min(v):.1f}, {max(v):.1f}]" if (v := by.get(k)) else "-" for k in kinds]
        print(f"| {suite} | {name} | " + " | ".join(cells) + f" | {'/'.join(str(len(by.get(k, []))) for k in kinds)} |")
    for suite, v in loads.items():
        print(f"\nLoad average during {suite}: median {statistics.median(v):.1f}, {min(v):.1f} to {max(v):.1f}")
    for e in errors:
        print("\nFAILED " + e)


if __name__ == "__main__":
    main()
