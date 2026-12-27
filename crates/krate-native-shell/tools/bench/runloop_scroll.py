"""Compare the unchanged dry shell with and without an independent windowless timing probe."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import desktop
import paired


def observe(clock, operation, *options):
    if clock is None:
        return operation(), None
    with subprocess.Popen([clock, *options], stdout=subprocess.PIPE) as process:
        try:
            if process.stdout.readline() != b"ready\n":
                raise RuntimeError("independent run loop did not start")
            result = operation()
            record = json.loads(process.communicate(timeout=12)[0])
            if process.returncode:
                raise RuntimeError("independent run loop failed")
            return result, record
        finally:
            if process.poll() is None:
                process.kill()


def main(folder, packages, clock, out):
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp") as root:
        program, build = paired.prepare(Path(root) / "dry", folder, os.environ["CANDIDATE_SHA"], packages)
        report = dict(hardware=desktop.hardware(), build=build, trials=[])
        _, report["quiet_before"] = observe(clock, lambda: None)
        _, report["queue_before"] = observe(clock, lambda: None, "--main-queue")
        for idle in (0, 5):
            for enabled in (False, True, True, False):
                with desktop.launch(*program, "/list/", True) as (shell, trial):
                    time.sleep(idle)
                    trace, reference = observe(clock if enabled else None,
                                               lambda: paired.paced_scroll(shell, 5 * paired.HZ))
                    trial.update(trace)
                    start, stop = trace["start_epoch_ms"], trace["paint_epoch_ms"][-1]
                    rows = [json.loads(line) for line in shell.log.read_bytes().split(b"\n")[:-1]]
                    frames = [r for r in rows if "ended" in r and start <= r["ended"] <= stop]
                    state = shell.query("[scrollY, document.getElementById('rows').children.length]")
                    if state != [20000, 10000]:
                        raise RuntimeError("wrong final list state")
                    trial.update(idle_seconds=idle, reference=reference, final_state=state, all_frames=frames)
                    report["trials"].append(trial)
                    print(idle, enabled, paired.p95(trace["frame_intervals_ms"]), trace["skipped_slots"], flush=True)
                    out.write_text(json.dumps(report) + "\n", encoding="utf-8")
        _, report["queue_after"] = observe(clock, lambda: None, "--main-queue")
        _, report["quiet_after"] = observe(clock, lambda: None)
        out.write_text(json.dumps(report) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
