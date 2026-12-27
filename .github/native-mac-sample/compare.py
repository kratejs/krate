"""Test changed content handoffs against the installed dry package."""
from pathlib import Path
import gzip
import json
import os
import sys
import tempfile
import time

sys.path.insert(0, "crates/krate-native-shell/tools/bench")
import desktop
import paired

out = Path("evidence/scroll.json")
order = ["dry", "grace", "due", "due", "grace", "dry",
         "due", "dry", "grace", "grace", "dry", "due"]
with tempfile.TemporaryDirectory(prefix="ab-", dir="/tmp") as tmp:
    programs = {}
    records = {}
    for name in ("dry", "grace", "due"):
        folder = Path("candidate/core-darwin-x64/bin" if name == "dry" else name)
        sha = os.environ["CANDIDATE_SHA" if name == "dry" else "GITHUB_SHA"]
        programs[name], records[name] = paired.prepare(Path(tmp)/name, folder, sha, Path("release-src/packages"))
    assert len({i["build"]["shell_sha256"] for i in records.values()}) == 3
    assert len({i["build"]["cli_sha256"] for i in records.values()}) == 1
    assert all(i["fixture"] == records["dry"]["fixture"] for i in records.values())
    report = dict(scope="Diagnostic only. Dry is the sole release package.", order=order,
                  hardware=desktop.hardware(), records=records, trials=[])
    for index, name in enumerate(order):
        with desktop.launch(*programs[name], "/list/", True) as (shell, sample):
            sample["name"] = name
            sample["idle_s"] = 0 if index < 6 else 5
            time.sleep(sample["idle_s"])
            sample.update(paired.paced_scroll(shell, 300))
            first, last = sample["start_epoch_ms"], sample["paint_epoch_ms"][-1]
            sample["frames"] = [f for f in desktop.content_frames(shell.log) if first <= f["ended"] <= last]
            assert [f["ended"] for f in sample["frames"]] == sample["paint_epoch_ms"]
            sample["final"] = shell.query("[scrollY,document.getElementById('rows').children.length]")
            assert sample["final"] == [20000, 10000]
            assert shell.query("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))") is True
            Path(f"evidence/frame-{index}-{name}.jsonl.gz").write_bytes(gzip.compress(shell.log.read_bytes()))
            sample["p95_ms"] = paired.p95(sample["frame_intervals_ms"])
            sample["frame_limit_pass"] = sample["p95_ms"] <= 33
            report["trials"].append(sample)
            out.write_text(json.dumps(report) + "\n")
            print(name, sample["idle_s"], sample["p95_ms"], len(sample["frames"]), sample["skipped_slots"], flush=True)
assert all(s["viewport"] == report["trials"][0]["viewport"] for s in report["trials"])
