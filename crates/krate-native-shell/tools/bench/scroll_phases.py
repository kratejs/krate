"""Collect CPU frame counters for a fresh list and after idle. No qualification verdict."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

import desktop
import paired


def main(folder, packages, out):
    out.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp") as root:
        program, manifest = paired.prepare(Path(root) / "candidate", folder, os.environ["CANDIDATE_SHA"], packages)
        manifest["hardware"] = desktop.hardware()
        manifest["trials"] = []
        for index, delay in enumerate((0, 5, 0)):
            with desktop.launch(*program, "/list/", True) as (shell, data):
                time.sleep(delay)
                sampler = None
                if index == 2 and sys.platform == "darwin":
                    sampler = subprocess.Popen(["/usr/bin/sample", str(shell.proc.pid), "4", "5",
                                                "-file", str(out / "child.sample")])
                trace = paired.paced_scroll(shell, 5 * paired.HZ)
                if sampler is not None:
                    data["sample_exit"] = sampler.wait(timeout=30)
                data.update(trace, delay_seconds=delay)
                manifest["trials"].append(data)
                name = out / f"trial-{index + 1}"
                name.with_suffix(".begin").write_text(str(trace["start_epoch_ms"]), encoding="utf-8")
                start, stop = trace["start_epoch_ms"], trace["paint_epoch_ms"][-1]
                rows = [r for r in desktop.content_frames(shell.log) if start <= r["ended"] <= stop]
                if [r["ended"] for r in rows] != trace["paint_epoch_ms"]:
                    raise RuntimeError("unexpected frames during capture")
                all_rows = [json.loads(line) for line in shell.log.read_bytes().split(b"\n")[:-1]]
                all_rows = [r for r in all_rows if "mark" not in r and start <= r["ended"] <= stop]
                name.with_suffix(".json").write_text(json.dumps(all_rows) + "\n", encoding="utf-8")
                name.with_suffix(".frames").write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
                print(name.name, "p95 ms", paired.p95(trace["frame_intervals_ms"]), "skipped", trace["skipped_slots"])
                (out / "profile.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(*map(Path, sys.argv[1:]))
