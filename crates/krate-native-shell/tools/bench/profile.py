#!/usr/bin/env python3
"""Samples the native shell while it does one of the things bench.py measures.

    profile.py <what> --apps DIR --bin DIR --scratch DIR --out PREFIX [--runs 3]

What: load-<app>, scroll-<app>, wheel-<app>, frames-moving, or an operation of page.js such as
clicks. --bin needs `krate-shell-native` with its symbols and sampler.so. Writes
PREFIX-<run>.samples for samples.py, and PREFIX-<run>.frames, the frame log of
the engine, for frames.py, with the time at which the thing began beside it.
"""
import argparse
import os
import signal
import time

import bench


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("what")
    ap.add_argument("--apps", required=True)
    ap.add_argument("--bin", required=True)
    ap.add_argument("--scratch", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--times", type=int, default=30)
    ap.add_argument("--rate", type=float, default=4000)
    ap.add_argument("--ms", type=int, default=5000)
    args = ap.parse_args()
    verb, _, app = args.what.partition("-")
    op = None
    if verb not in ("load", "scroll", "wheel", "frames"):
        op, app = verb, "docs" if verb in ("toggle", "theme") else "work"
    for run in range(args.runs):
        out = f"{args.out}-{run}"
        env = {"KRATE_SAMPLES": f"{out}.samples", "KRATE_FRAME_LOG": f"{out}.frames",
               "LD_PRELOAD": os.path.abspath(os.path.join(args.bin, "sampler.so"))}
        if verb == "load":
            env["KRATE_SAMPLE_START"] = "1"
        with bench.Shell(args, "native", app, env=env) as s:
            if verb == "load":
                open(f"{out}.begin", "w").write(str(s.t0))
                print(f"loaded after {s.loaded():.0f} ms")
                time.sleep(0.3)
            else:
                s.ready(4 if app == "docs" else 1.5)
                if not op:
                    # As in bench.py: what is under the pointer changes as the page moves.
                    s.x("move", 640, 400)
                    time.sleep(0.5)
                open(f"{out}.begin", "w").write(str(time.time() * 1000))
                os.kill(s.pid, signal.SIGUSR1)
                if op:
                    s.query(f"(krateBench.measure('{op}', {args.times}).then(r => krateBench.done = r), 1)")
                    while not s.query("!!krateBench.done"):
                        time.sleep(0.5)
                elif verb in ("scroll", "frames"):
                    s.query(f"krateBench.scroll({args.rate}, {args.ms})" if verb == "scroll" else f"(krateBench.frames({args.ms}), 1)")
                    time.sleep(args.ms / 1000)
                else:
                    s.x("wheel", args.ms, 30)
            os.kill(s.pid, signal.SIGUSR2)
            time.sleep(1)


if __name__ == "__main__":
    main()
