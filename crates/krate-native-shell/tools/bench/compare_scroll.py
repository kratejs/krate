"""Compare an experimental shell with the frozen package on one Intel runner."""

import json
import os
from pathlib import Path
import sys
import tempfile
import time

import desktop
import paired


def main(dry, experiment, packages, out):
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp") as root:
        programs = {}
        records = {}
        for name, folder, sha in (("dry", dry, "CANDIDATE_SHA"), ("experiment", experiment, "GITHUB_SHA")):
            programs[name], records[name] = paired.prepare(Path(root) / name, folder, os.environ[sha], packages)
        original, updated = records["dry"], records["experiment"]
        assert original["fixture"] == updated["fixture"]
        assert original["build"]["cli_sha256"] == updated["build"]["cli_sha256"]
        assert original["build"]["shell_sha256"] != updated["build"]["shell_sha256"]
        report = dict(hardware=desktop.hardware(), records=records, trials=[])
        for name in ["dry", "experiment", "experiment", "dry"] * 2:
            with desktop.launch(*programs[name], "/list/", True) as (shell, data):
                data["name"] = name
                data["idle_seconds"] = 0 if len(report["trials"]) < 4 else 5
                time.sleep(data["idle_seconds"])
                trace = paired.paced_scroll(shell, paired.HZ * 5)
                data.update(trace)
                start, stop = trace["start_epoch_ms"], trace["paint_epoch_ms"][-1]
                frames = [r for r in desktop.content_frames(shell.log) if start <= r["ended"] <= stop]
                assert [r["ended"] for r in frames] == trace["paint_epoch_ms"]
                data["frames"] = frames
                rows = [json.loads(line) for line in shell.log.read_bytes().split(b"\n")[:-1]]
                data["overdue_marks"] = [row["at"] for row in rows
                                         if row.get("mark") == "overdue visible paint" and start <= row["at"] <= stop]
                data["all_frames"] = [row for row in rows if "mark" not in row and start <= row["ended"] <= stop]
                data["final_state"] = shell.query("[scrollY, document.getElementById('rows').children.length]")
                assert data["final_state"] == [20000, 10000]
                data["p95_frame_ms"] = paired.p95(trace["frame_intervals_ms"])
                data["p95_update_ms"] = paired.p95(trace["update_intervals_ms"])
                report["trials"].append(data)
                print(name, data["idle_seconds"], paired.p95(trace["frame_intervals_ms"]),
                      trace["skipped_slots"], flush=True)
                out.write_text(json.dumps(report) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
