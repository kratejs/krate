"""Diagnose update pacing independent of the release verdict on one Intel desktop."""

import json
import os
from pathlib import Path
import sys
import tempfile
import time

import desktop
import paired


def measurement(shell, name):
    if name == "clock":
        trace = shell.query("krateBench.pacedScroll(60, 300, 0)")
        times = shell.query("""new Promise(done => {
            const samples = [];
            function tick() {
                samples.push(performance.now());
                if (samples.at(-1) - samples[0] < 5000) requestAnimationFrame(tick);
                else done(samples);
            }
            requestAnimationFrame(tick);
        })""")
        assert shell.query("scrollY") == 0
        return dict(updates=trace["updates"], animation_ms=times,
                    p95_animation_ms=paired.p95(paired.intervals(times)))
    if "link" in name:
        shell.query("""(() => {
            window.controlFrames = [];
            function tick() {
                window.controlFrames.push(performance.now());
                if (window.controlFrames.at(-1) - window.controlFrames[0] < 9000)
                    requestAnimationFrame(tick);
            }
            requestAnimationFrame(tick);
            return true;
        })()""")
    trace = paired.paced_scroll(shell, 5 * paired.HZ)
    if "link" in name:
        trace["animation_ms"] = shell.query("window.controlFrames")
    start, stop = trace["start_epoch_ms"], trace["paint_epoch_ms"][-1]
    frames = [json.loads(line) for line in shell.log.read_bytes().split(b"\n")[:-1]]
    trace["frames"] = [r for r in frames if "mark" not in r and start <= r["ended"] <= stop]
    trace["p95_frame_ms"] = paired.p95(trace["frame_intervals_ms"])
    return trace


def main(folder, packages, out):
    out.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp") as root:
        program, report = paired.prepare(Path(root) / "candidate", folder, os.environ["CANDIDATE_SHA"], packages)
        report.update(hardware=desktop.hardware(), trials=[])
        order = ["standard", "serial", "link", "link-serial"]
        trials = [("/list/", "clock"), ("/work/", "clock")]
        trials.extend(("/list/", name) for name in order + order[::-1])
        for index, (route, name) in enumerate(trials, start=1):
            if "serial" in name:
                os.environ["KRATE_RENDER_THREADS"] = "1"
            else:
                os.environ.pop("KRATE_RENDER_THREADS", None)
            with desktop.launch(*program, route, True) as (shell, data):
                time.sleep(3)
                data.update(name=name, index=index, mode=os.environ.get("KRATE_RENDER_THREADS", "default"))
                data.update(measurement(shell, name))
                data["p95_update_ms"] = paired.p95(paired.intervals([v for _, v in data["updates"]]))
                report["trials"].append(data)
                print(index, route, name, len(data["updates"]), data["p95_update_ms"],
                      data.get("p95_frame_ms"), data.get("p95_animation_ms"), flush=True)
                (out / "controls.json").write_text(json.dumps(report) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
