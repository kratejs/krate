import argparse
import datetime
import json
import os
import re
import shlex
import subprocess as sp
import sys
import time
import uuid
from pathlib import Path

from status import render, save

ap = argparse.ArgumentParser()
ap.add_argument("--diagnose", action="store_true")
ap.add_argument("--smoke", action="store_true")
ap.add_argument("--resume", metavar="ID")
ap.add_argument("--no-open", action="store_true")
ap.add_argument(
    "--host", required=True, help="Configured OpenSSH alias for the Intel Mac"
)
ap.add_argument(
    "--folder", required=True, help="Directory in the remote home containing kit/"
)
ap.add_argument("--output", type=Path, required=True)
a = ap.parse_args()
server, folder = a.host, a.folder
if not all(
    re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*", part) for part in [server, folder]
):
    ap.error("use a simple SSH alias and a single directory name")
out = a.output.resolve()
out.mkdir(mode=0o700, parents=True, exist_ok=True)

os.umask(0o077)
id = (
    a.resume
    or datetime.datetime.now().strftime("%Y%m%d-%H%M%S-") + uuid.uuid4().hex[:6]
)
if not re.fullmatch("[0-9a-f-]+", id):
    ap.error("invalid run ID")


def ssh(c):
    return sp.check_output(
        ["ssh", "-T", "-oBatchMode=yes", "-oStrictHostKeyChecking=yes", server, c],
        timeout=30,
        text=True,
    )


statefile = out / "latest"
target = out / "Intel-Mac-Progress.html"
remote = folder + "/Results/" + id
if not a.resume:
    print("Checking the Intel desktop…", flush=True)
    ssh(
        'set -e; test "$(uname -m)" = x86_64; test "$(id -un)" = "$(stat -f %Su /dev/console)"; cd '
        + folder
        + "/kit; test -x tools/node; test -f run.py"
    )
    mode = " --diagnose" if a.diagnose else " --smoke" if a.smoke else ""
    line = (
        "cd "
        + folder
        + "/kit || exit 1; umask 077; nohup ./Run\\ Intel\\ Tests.command --run-id "
        + id
        + " --no-open"
        + mode
        + " </dev/null >../"
        + id
        + ".log 2>&1 & echo $!"
    )
    pid = ssh("/bin/sh -c " + shlex.quote(line)).strip()
    print("Started remote process", pid, flush=True)
    time.sleep(2)
print("Run", id, "· reconnect with --resume", id, flush=True)
prev = None
errors = 0
last_update = None
last_change = time.monotonic()
while True:
    try:
        d = json.loads(ssh("cat " + remote + "/report.json"))
        if d["id"] != id:
            raise RuntimeError("Unexpected run ID")
        errors = 0
    except (sp.SubprocessError, OSError, json.JSONDecodeError):
        errors += 1
        if a.resume is None and prev is None and errors == 2:
            status = ssh("tail -c 1500 " + folder + "/" + id + ".log")
            if "Another run is in progress" in status:
                sys.exit(
                    "A run is already active. Use --resume with the active run ID."
                )
        if errors >= 6:
            sys.exit("Missing report. Reconnect using --resume " + id)
        time.sleep(5)
        continue
    if d["elapsed_s"] != last_update:
        last_change = time.monotonic()
    last_update = d["elapsed_s"]
    if time.monotonic() - last_change > 150:
        sys.exit("No new status in 150 seconds.")
    save(target, render(d))
    if prev is None:
        save(statefile, id)
        if not a.no_open:
            sp.run(["open", target], check=False)
    finished = [s for s in d["steps"] if s["state"] not in ("queued", "running")]
    current = next((s for s in d["steps"] if s["state"] == "running"), None)
    title = (
        "Intel "
        + d["mode"].lower()
        + " · "
        + str(len(finished))
        + "/"
        + str(len(d["steps"]))
        + " · "
        + (current["name"] if current else d["state"])
    )
    if prev != title:
        event = None
        if finished:
            last = finished[-1]
            event = (
                "iMac · "
                + last["name"]
                + " · "
                + last["state"]
                + " · "
                + last.get("note", "")
            )
        note = event or "Measuring on the physical Intel iMac."
        if d["state"] != "running":
            note = (
                " · ".join(
                    s["name"] + " " + s["state"]
                    for s in finished
                    if s["state"] in ("blocked", "failed")
                )
                or note
            )
        print(title, note, flush=True)
        prev = title
    if d["state"] != "running":
        break
    time.sleep(4)
dest = out / id
dest.mkdir(exist_ok=True, parents=True)
sp.run(
    [
        "rsync",
        "-rt",
        "-e",
        "ssh -oBatchMode=yes -oStrictHostKeyChecking=yes",
        server + ":" + remote + "/",
        str(dest) + "/",
    ],
    check=True,
)
if json.loads((dest / "report.json").read_text()) != d:
    sys.exit("Result mismatch")
print("Results", dest, flush=True)
sys.exit(d["exit"])
