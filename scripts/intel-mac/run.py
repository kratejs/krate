import argparse
import ctypes
import datetime
import fcntl
import hashlib
import itertools
import json
import math
import os
import platform
import shutil
import signal
import statistics
import subprocess as sp
import sys
import time
import traceback
import uuid
from pathlib import Path

from pressure_report import phases
from status import Progress, save

K = Path(__file__).resolve().parent
T = K / "tools"
B = K / "crates/krate-native-shell/tools/bench"
D = K / "crates/krate-doc/tools/boxdiff"
C = K / "core-darwin-x64"
P = K / "packages"
A = K / "alpha"
V = K / "visual"
py = sys.executable
node = T / "node"


def read(p):
    return json.loads(p.read_bytes())


pin = read(K / "pin.json")
ap = argparse.ArgumentParser()
ap.add_argument(
    "--smoke", action="store_true", help="Short harness check, no performance verdict"
)
ap.add_argument(
    "--diagnose",
    action="store_true",
    help="Keyboard and targeted 0/64 MiB comparisons only",
)
ap.add_argument("--no-open", action="store_true")
ap.add_argument(
    "--run-id",
    default=datetime.datetime.now().strftime("%Y%m%d-%H%M%S-") + uuid.uuid4().hex[:6],
)
args = ap.parse_args()
if not all(c in "0123456789abcdef-" for c in args.run_id) or not args.run_id:
    ap.error("invalid run ID")
lock = (K.parent / ".intel.lock").open("a")
try:
    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
except BlockingIOError:
    sys.exit("Another run is in progress.")
smoke = args.smoke or args.diagnose
if pin.get("source_build") and not smoke:
    ap.error("Use --smoke or --diagnose with a locally built candidate")
out = K.parent / "Results" / args.run_id
out.mkdir(parents=True)
print(out, flush=True)


def require(cond, why):
    if not cond:
        raise ValueError(why)


class Blocked(Exception):
    pass


def system(*cmd):
    return sp.check_output(cmd, timeout=12, text=True).strip()


def record(p, x):
    save(out / p, json.dumps(x, indent=2))


def stop(*_):
    raise KeyboardInterrupt()


signal.signal(signal.SIGTERM, stop)


def cmd(*args, timeout=300, cwd=K, env=None, progress=None):
    with log.open("ab") as f:
        f.write(("$ " + " ".join(str(i) for i in args) + "\n").encode())
        f.flush()
        start = time.monotonic()
        proc = sp.Popen(
            args,
            cwd=cwd,
            stdout=f,
            stderr=sp.STDOUT,
            stdin=sp.DEVNULL,
            start_new_session=True,
            env={**os.environ, **(env or {})},
        )
        try:
            while True:
                try:
                    result = proc.wait(timeout=4)
                    if result:
                        raise RuntimeError(f"Exit {result} · see {log.name}")
                    break
                except sp.TimeoutExpired:
                    elapsed = int(time.monotonic() - start)
                    if elapsed >= timeout:
                        raise TimeoutError(str(timeout) + "s timeout · " + log.name)
                    step["note"] = progress() if progress else f"{elapsed}s elapsed"
                    ui.update()
        finally:
            if proc.poll() is None:
                try:
                    os.killpg(proc.pid, signal.SIGTERM)
                    try:
                        proc.wait(timeout=6)
                    except sp.TimeoutExpired:
                        os.killpg(proc.pid, signal.SIGKILL)
                        proc.wait()
                except ProcessLookupError:
                    pass


def host():
    for role, folder in [("alpha", A), ("candidate", C)]:
        for name, key in [
            ("krate", "cli_sha256"),
            ("krate-shell-native", "shell_sha256"),
        ]:
            require(
                hashlib.sha256((folder / "bin" / name).read_bytes()).hexdigest()
                == pin["hashes"][role][key],
                role + " binary mismatch",
            )
    cpu = system("sysctl", "-n", "machdep.cpu.brand_string")
    native = (
        platform.machine() == "x86_64"
        and "Intel" in cpu
        and system("sysctl", "-in", "sysctl.proc_translated") != "1"
    )
    info = {
        "cpu": cpu,
        "native_intel": native,
        "macos": system("sw_vers", "-productVersion"),
        "model": system("sysctl", "-n", "hw.model"),
        "ram": int(system("sysctl", "-n", "hw.memsize")),
        "free": shutil.disk_usage(out).free,
        "desktop": os.stat("/dev/console").st_uid == os.getuid(),
    }
    ui.data["host"] = info
    record("identity.json", {"host": info, "pin": pin})
    require(native or smoke, "Full runs require native Intel hardware")
    require(info["desktop"], "Sign in as the desktop user")
    require(
        int(info["macos"].split(".")[0]) >= 14,
        "macOS 14 or newer required by display probe",
    )
    require(info["free"] > 4 * 1024**3, "Less than 4 GiB free")
    return (
        info["model"]
        + " · macOS "
        + info["macos"]
        + " · "
        + ("Intel" if native else "translated diagnostic")
    )


def clock():
    modes = json.loads(system(T / "modes"))
    record("modes.json", modes)
    d = json.loads(system(T / "clock"))
    record("display.json", d)
    samples = [x[0] for x in d["samples_s"]]
    require(len(samples) > 1, "No live display samples")
    gaps = sorted((b - a) * 1000 for a, b in itertools.pairwise(samples))
    hz = 1000 / statistics.median(gaps)
    ui.data["display"] = {
        "active": modes["active"],
        "scale": modes["scale"],
        "maximum": d["maximum_fps"],
        "median_hz": hz,
        "p95_gap_ms": gaps[math.ceil(len(gaps) * 0.95) - 1],
    }
    require(
        hz >= 59 and d["maximum_fps"] >= 60,
        "Display below 60 Hz · inspect display.json",
    )
    return f"{hz:.1f} Hz median · {len(samples)} callbacks · {modes['scale']}×"


def pair(i):
    p = out / f"pair-{i}.json"
    cmd(
        py,
        B / "paired.py",
        "--alpha-bin",
        A / "bin",
        "--alpha-packages",
        A / "packages",
        "--alpha-sha",
        pin["alpha"],
        "--bin",
        C / "bin",
        "--packages",
        P,
        "--sha",
        pin["sha"],
        "--out",
        p,
        *(["--smoke"] if smoke else []),
        timeout=1200,
    )
    v = read(p)
    for role, r in v["runs"].items():
        require(
            r["target"] == "darwin-amd64"
            and all(r["build"][k] == h for k, h in pin["hashes"][role].items()),
            "Incorrect release binary",
        )
    s = v["summary"]["candidate"]
    step.update(metrics=v["summary"], limits=v["proposed_limits"])
    note = f"p95 frame {s['p95_frame_ms']:.1f} ms · input {s['p95_input_ms']:.1f} ms · startup {s['median_startup_ms']:.0f} ms · idle {s['median_idle_bytes'] / 2**20:.1f} MiB"
    if not smoke:
        require(
            v["pass"] is True,
            note
            + " · failed "
            + ", ".join(k for k, vv in v["proposed_limits"].items() if not vv["pass"]),
        )
    return note


def install():
    w = out / "install"
    (w / "evidence").mkdir(parents=True)
    (w / "release-src").mkdir()
    shutil.copyfile(K / "alpha-pin.json", w / "evidence/alpha.json")
    (w / "scripts").symlink_to(K / "scripts")
    (w / "release-src/packages").symlink_to(P)
    try:
        cmd(py, K / "scripts/native-install.py", C, A, cwd=w, timeout=600)
    finally:
        (w / "scripts").unlink()
        (w / "release-src/packages").unlink()
    return "Private native and WebView install, reopen, fallback and recovery"


def keyboard():
    lib = ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics")
    lib.CGPreflightPostEventAccess.restype = ctypes.c_bool
    ok = lib.CGPreflightPostEventAccess()
    cmd(
        node,
        "scripts/native-keyboard-note.mjs",
        C,
        out / "keyboard",
        env={
            "KRATE_KEYBOARD_ENGINE": "both",
            "KRATE_KEYBOARD_TOOLS": str(T),
            "KRATE_KEYBOARD_APPKIT": "0" if ok else "1",
        },
        timeout=480,
    )
    if not ok:
        raise Blocked(
            "Chromium and in-process AppKit passed · macOS denied direct release key posting"
        )
    return "Native and Chromium note fixtures"


def reliability():
    p = out / "reliability"
    path = K / "scripts/native-reliability.py"
    ev = p / "events.jsonl"

    def tick():
        return f"{int((time.monotonic() - begin) / 60)} min · " + (
            f"{ev.stat().st_size // 1024} KiB of events" if ev.exists() else "starting"
        )

    begin = time.monotonic()
    cmd(
        py,
        path,
        "--bin",
        C / "bin",
        "--packages",
        P,
        "--sha",
        pin["sha"],
        "--out",
        p,
        *(["--cycles", "1"] if smoke else []),
        timeout=300 if smoke else 8100,
        progress=tick,
    )
    if not smoke:
        cmd(py, path, "--verify", p, "--sha", pin["sha"])
    s = read(p / "summary.json")
    return f"{s['reopens']} reopens · {s['view_switches']} view switches · {s['loop_seconds']:.0f}s"


def pressure():
    p = out / "pressure"
    p.mkdir()
    tags = (
        ["candidate-0-1", "candidate-64-1"]
        if smoke
        else [
            "alpha-0-1",
            "candidate-0-1",
            "candidate-64-1",
            "alpha-64-1",
            "alpha-128-1",
            "candidate-128-1",
            "candidate-128-2",
            "alpha-128-2",
            "alpha-128-3",
            "candidate-128-3",
            "candidate-256-1",
            "alpha-256-1",
        ]
    )
    if args.diagnose:
        tags = ["candidate-0-1", "candidate-64-1", "candidate-64-2"]
    cmd(
        py,
        K / "pressure.py",
        p,
        *tags,
        timeout=1200,
        progress=lambda: f"{len(list(p.glob('*.json')))} / {len(tags)} trials",
    )
    rows = []
    for tag in tags:
        d = read(p / (tag + ".json"))
        ready = all(
            d[k]["active"]
            and d[k]["onScreen"]
            and not d[k]["asleep"]
            and d[k]["maxOverlap"] < 0.05
            for k in ["ready", "after"]
        )
        visible = ready and all(act[2] for act in d["activity"])
        require(
            d["end_state"] == [44000, 10000] and (not d["pressure"] or d["on_stop"][2]),
            "Incomplete workload " + tag,
        )
        rows.append(
            {
                "tag": tag,
                "foreground": visible,
                "max_ms": max(d["frame_intervals_ms"]),
                "skipped": d["skipped_slots"],
                "missed_deadlines": phases(d),
                "cpu_speed_limit": d["cpu_speed_limit"],
                "peak_rss": max(r[1] for r in d["time_ms_rss_B_footprint_B"]),
            }
        )
    record("pressure.json", rows)
    if not all(r["foreground"] for r in rows):
        raise Blocked("Focus or visibility lost · timings retained for diagnosis")
    checked = [
        r for r in rows
        if r["tag"].startswith("candidate-") and "-256-" not in r["tag"]
    ]
    misses = sum(r["skipped"] for r in checked)
    counts = {
        key: sum(r["missed_deadlines"].get(key, 0) for r in checked)
        for key in ("control", "before", "during", "after")
    }
    step["missed_deadlines"] = counts
    detail = " · ".join(f"{value} {key}" for key, value in counts.items())
    limit = 64 if smoke else 128
    require(
        not misses,
        f"{misses} candidate skips through {limit} MiB · {detail}",
    )
    return f"{len(rows)} trials · no candidate skips through {limit} MiB"


def strict():
    cmd(
        node,
        D / "strict.mjs",
        "--bin",
        T / "krate-doc",
        "--out",
        out / "strict",
        timeout=480,
    )
    return "6 exact Chromium renders · one-pixel negative control detected"


def simple(*args, env=None):
    cmd(node, *args, env=env, timeout=600)
    return "Completed · " + log.name


def visual():
    import visuals

    return visuals.run(cmd, out, V, T, D, smoke, step)


tasks = [("Host and build identity", host), ("Display timing", clock)]
for i in range(1, 2 if smoke else 4):
    tasks.append((f"Alpha vs candidate · {i}", lambda i=i: pair(i)))
tasks.extend(
    [
        (
            "Window and system fonts",
            lambda: simple(
                "crates/krate-native-shell/tests/app.mjs", C / "bin/krate-shell-native"
            ),
        ),
        ("Runtime and saved data", lambda: simple("scripts/native-runtime.mjs", C, P)),
        ("Install and recovery", install),
        (
            "Updates and rollback",
            lambda: simple(
                "scripts/native-pilot-health.mjs",
                C,
                P,
                env={"KRATE_NATIVE_GUI": "1", "KRATE_PILOT_FEED": "1"},
            ),
        ),
        ("Keyboard and focus", keyboard),
        ("Chromium exact checks", strict),
        ("CSS tiles and page rendering", visual),
        ("Scroll under memory pressure", pressure),
        ("Note reopen" if smoke else "Two-hour reliability", reliability),
    ]
)
if args.diagnose:
    tasks = [(n, t) for n, t in tasks if t in (host, clock, keyboard, pressure)]
ui = Progress(
    out,
    "Diagnostics" if args.diagnose else "Smoke test" if smoke else "Full suite",
    [n for n, _ in tasks],
    pin["sha"][:9]
    + (" · local build" if pin.get("source_build") else "")
    + " · "
    + (
        "Short samples only. No performance verdict."
        if smoke
        else "CPU renderer · paired performance and stability"
    ),
)
ui.data["pin"] = pin
ui.update()
if not args.no_open:
    sp.run(["open", out / "Status.html"], check=False)
try:
    for idx, ((name, test), step) in enumerate(zip(tasks, ui.data["steps"]), 1):
        log = out / f"{idx:02}.log"
        step.update(state="running", note="Starting")
        ui.update()
        start = time.monotonic()
        print(idx, name, flush=True)
        try:
            msg = test()
            step.update(
                state="measured"
                if test is visual or (smoke and name.startswith("Alpha"))
                else "passed",
                note=msg,
            )
        except Blocked as e:
            step.update(state="blocked", note=str(e))
        except Exception as e:  # noqa: BLE001 - log a stage failure and continue independent tests
            with log.open("a") as f:
                traceback.print_exc(file=f)
            step.update(state="failed", note=str(e)[:200] or log.name)
        step["seconds"] = round(time.monotonic() - start, 1)
        print(step["state"], step["note"], flush=True)
        if test is host and step["state"] != "passed":
            for row in ui.data["steps"][1:]:
                row.update(state="blocked", note="Preflight failed")
            break
        ui.update()
    states = [s["state"] for s in ui.data["steps"]]
    code = 1 if "failed" in states else 2 if "blocked" in states else 0
    ui.data["state"] = ["complete", "failures", "incomplete"][code]
except KeyboardInterrupt:
    for row in ui.data["steps"]:
        if row["state"] in ("running", "queued"):
            row.update(state="stopped", note="Interrupted")
    code = 130
    ui.data["state"] = "stopped"
ui.data["exit"] = code
ui.update()
sys.exit(code)
