#!/usr/bin/env python3
"""The parts of the frames in a log of KRATE_FRAME_LOG: frames.py FILE...

Milliseconds at p50, p95 and p99, and what they add up to. Counts what comes
after the time in the file FILE with the ending `.begin`, when there is one. `script` has the style and layout that
its layout reads ask for, and `other` is the rest of the time between two
pictures: waiting, and scripts outside of a tick.
"""
import json
import os
import sys

COUNTS = ("resolves", "flushes", "commands", "rasters", "exposed")


def main():
    frames = []
    for path in sys.argv[1:]:
        lines = open(path).read().split("\n")
        begin = os.path.splitext(path)[0] + ".begin"
        begin = float(open(begin).read()) if os.path.exists(begin) else 0
        last = None
        for line in filter(None, lines):
            f = json.loads(line)
            if "mark" in f:
                continue
            ended = f.pop("ended")
            if ended < begin:
                continue
            f["interval"] = ended - last if last else None
            last = ended
            frames.append(f)
    frames = [f for f in frames if f["interval"] is not None]
    for f in frames:
        work = sum(v for k, v in f.items() if k not in COUNTS and k != "interval")
        f["work"], f["other"] = work, max(0, f["interval"] - work)
    print(f"{len(frames)} frames")
    print(f"{'':10} {'p50':>8} {'p95':>8} {'p99':>8} {'sum':>10}")
    for key in frames[0] if frames else ():
        v = sorted(f[key] for f in frames)
        at = lambda p: v[round(p / 100 * (len(v) - 1))]
        print(f"{key:10} {at(50):8.2f} {at(95):8.2f} {at(99):8.2f} {sum(v):10.0f}")


if __name__ == "__main__":
    main()
