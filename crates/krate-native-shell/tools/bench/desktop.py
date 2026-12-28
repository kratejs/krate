#!/usr/bin/env python3
"""Capture native CPU renderer samples on macOS, Windows or Linux X11."""

import argparse
from collections import deque
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import platform
from queue import Empty, Queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time


HERE = Path(__file__).resolve().parent
PAGE = (HERE / "page.js").read_text(encoding="utf-8")
TRACE = "renderer=native window=cpu"
TIMEOUT = 120
IDLE_SECONDS = 6


def output(*command):
    return subprocess.check_output(command, encoding="utf-8", timeout=TIMEOUT).strip()


def powershell(script):
    return json.loads(output("powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
                             "$ErrorActionPreference='Stop'; [Console]::OutputEncoding="
                             "[Text.UTF8Encoding]::new($false); " + script + " | ConvertTo-Json -Compress"))


def hardware():
    if sys.platform == "win32":
        cpu = powershell("Get-CimInstance Win32_Processor | Select-Object -First 1 -ExpandProperty Name")
        ram = powershell("Get-CimInstance Win32_ComputerSystem | Select-Object -ExpandProperty TotalPhysicalMemory")
    elif sys.platform == "darwin":
        cpu = output("sysctl", "-n", "machdep.cpu.brand_string")
        ram = output("sysctl", "-n", "hw.memsize")
    else:
        lines = Path("/proc/cpuinfo").read_text().splitlines()
        cpu = next((s.split(":", 1)[1] for s in lines if s.startswith("model name")), platform.machine())
        ram = os.sysconf("SC_PHYS_PAGES") * os.sysconf("SC_PAGE_SIZE")
    return {"cpu": cpu.strip(), "logical_cpus": os.cpu_count(), "ram_bytes": int(ram)}


def process_rows():
    """A single snapshot of (PID, parent PID, resident bytes)."""
    if sys.platform == "win32":
        rows = powershell("Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId,WorkingSetSize"
                          " | Select-Object ProcessId,ParentProcessId,WorkingSetSize")
        return [(int(p["ProcessId"]), int(p["ParentProcessId"]), int(p["WorkingSetSize"] or 0)) for p in rows]
    rows = output("ps", "-axo", "pid=,ppid=,rss=").splitlines()
    return [(p, parent, rss * 1024) for p, parent, rss in (map(int, row.split()) for row in rows)]


def tree(root, rows):
    sizes, children = {}, {}
    for pid, parent, size in rows:
        sizes[pid] = size
        children.setdefault(parent, []).append(pid)
    if sizes.get(root, 0) <= 0:
        raise RuntimeError("no resident memory for the running shell")
    processes, todo = {}, [root]
    while todo:
        pid = todo.pop()
        if pid not in processes:
            processes[pid] = sizes[pid]
            todo.extend(children.get(pid, ()))
    return {"root_pid": root, "resident_bytes_by_pid": processes,
            "total_resident_bytes": sum(processes.values())}


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def build(root, cli, shell, packages):
    project = root / "fixture"
    shutil.copytree(HERE / "app" / "src", project / "src")
    for name in ("krate.config.ts", "package.json"):
        shutil.copyfile(HERE / "app" / name, project / name)
    versions = {}
    for name in ("app", "core", "runtime"):
        src = packages / name
        dest = project / "node_modules" / "@krate" / name
        shutil.copytree(src / "dist", dest / "dist")
        shutil.copyfile(src / "package.json", dest / "package.json")
        versions[name] = json.loads((dest / "package.json").read_text(encoding="utf-8"))["version"]
    subprocess.run([cli, "native", "build", ".", "--renderer", "native", "--window", "cpu",
                    "--shell", shell], cwd=project, check=True, timeout=TIMEOUT)
    app = project / "dist-native" / "app"
    manifest = json.loads((app / "app.json").read_text(encoding="utf-8"))
    if manifest["renderer"] != "native" or manifest["rendererWindow"] != "cpu" or manifest["debug"]:
        raise RuntimeError("expected a native CPU app with debug disabled")
    assets = {p.relative_to(app).as_posix(): digest(p) for p in sorted(app.rglob("*")) if p.is_file()}
    return app, {"app": manifest["appId"], "packages": versions, "page_js_sha256": digest(HERE / "page.js"),
                 "files_sha256_before_route_selection": assets}


def read_frames(path, offset=0, last=0):
    """Read complete submissions without reparsing the whole log for each input."""
    if not path.exists():
        return [], offset, last
    with path.open("rb") as log:
        log.seek(offset)
        data = log.read()
    frames = []
    for line in data.split(b"\n")[:-1]:
        offset += len(line) + 1
        row = json.loads(line)
        if "mark" not in row and row["present"] > 0 and row["commands"] > 0:
            if row["ended"] < last:
                raise RuntimeError("frame clock moved backwards")
            last = row["ended"]
            frames.append(row)
    return frames, offset, last


def content_frames(path):
    return read_frames(path)[0]


class Shell:
    def __init__(self, proc, log):
        self.proc = proc
        self.log = log
        self.lines = Queue()
        self.pending = deque()
        self.offset = self.last = 0

        def read():
            for line in proc.stdout:
                self.lines.put(line.strip())
            self.lines.put(None)

        threading.Thread(target=read, daemon=True).start()

    def line(self):
        try:
            reply = self.lines.get(timeout=TIMEOUT)
        except Empty as e:
            raise RuntimeError("native shell control timed out") from e
        if not reply:
            raise RuntimeError("native shell closed its control channel")
        return reply

    def query(self, expression):
        self.proc.stdin.write("query @json " + json.dumps(expression) + "\n")
        self.proc.stdin.flush()
        reply = self.line()
        if not reply.startswith("ok "):
            raise RuntimeError(f"query {expression[:80]}: {reply[:300]}")
        return json.loads(reply[3:])

    def wait(self, check, label):
        end = time.monotonic() + TIMEOUT
        while time.monotonic() < end and self.proc.poll() is None:
            result = check()
            if result:
                return result
            time.sleep(0.01)
        raise RuntimeError(f"did not observe {label} (exit: {self.proc.poll()})")

    def paint(self, after, changed=False):
        def find():
            frames, self.offset, self.last = read_frames(self.log, self.offset, self.last)
            self.pending.extend(frames)
            while self.pending:
                frame = self.pending.popleft()
                # A layout can reuse tiles, and a new raster can be submitted
                # after the frame which accounted for its layout.
                if frame["ended"] >= after and (not changed or frame["resolves"] > 0 or frame["rasters"] > 0):
                    return frame
            return None
        return self.wait(find, f"a content paint after {after}")

    def ready(self, page):
        if self.line() != "ready":
            raise RuntimeError("native shell was not ready")
        self.wait(lambda: b'"mark":"scripts ran"' in self.log.read_bytes(), "page scripts")
        self.wait(lambda: self.query("performance.getEntriesByType('navigation')[0]?.loadEventEnd"), "load")
        route, width, height, scale, agent = self.query(
            "[location.pathname, innerWidth, innerHeight, devicePixelRatio, navigator.userAgent]")
        if route != page or "KrateNative/" not in agent or self.query(PAGE) is not True:
            raise RuntimeError(f"unexpected renderer or fixture: {agent} at {route}")
        return {"width_css_px": width, "height_css_px": height, "device_pixel_ratio": scale}


@contextmanager
def launch(binary, app, page, dev):
    config = app / "app.json"
    manifest = json.loads(config.read_text(encoding="utf-8"))
    manifest["window"]["path"] = page
    config.write_text(json.dumps(manifest), encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="kb-", dir=app.parent) as scratch:
        home = Path(scratch)
        log, err = home / "frames", home / "stderr"
        env = dict(os.environ, KRATE_RENDERER_TRACE="1", KRATE_FRAME_LOG=str(log))
        for key in ("HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_DATA_HOME",
                    "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "KRATE_CRASH_DIR"):
            env[key] = scratch
        if sys.platform == "darwin":
            env["XDG_RUNTIME_DIR"] = scratch
        elif sys.platform.startswith("linux"):
            env.setdefault("XAUTHORITY", str(Path.home() / ".Xauthority"))
        command = [binary, *(["--dev"] if dev else []), app]
        with err.open("wb") as errors:
            start = time.time_ns() / 1e6
            with subprocess.Popen(command, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=errors, encoding="utf-8", bufsize=1) as proc:
                try:
                    s = Shell(proc, log)
                    first = s.paint(start)
                    if TRACE not in err.read_text(encoding="utf-8", errors="replace"):
                        raise RuntimeError("missing native CPU backend trace")
                    details = {"page": page, "dev": dev, "spawn_epoch_ms": start,
                               "first_paint_epoch_ms": first["ended"],
                               "first_paint_ms": round(first["ended"] - start, 3)}
                    if dev:
                        details["viewport"] = s.ready(page)
                    yield s, details
                    if proc.poll() is not None:
                        raise RuntimeError(f"early shell exit: {proc.returncode}")
                    if dev:
                        proc.stdin.write("quit\n")
                        proc.stdin.flush()
                        if s.line() != "ok" or proc.wait(timeout=TIMEOUT) != 0:
                            raise RuntimeError("native shell failed to quit")
                except Exception:
                    print(err.read_text(encoding="utf-8", errors="replace")[-2000:], file=sys.stderr)
                    raise
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                        try:
                            proc.wait(timeout=15)
                        except subprocess.TimeoutExpired:
                            proc.kill()
                            proc.wait()


def inputs(s, times):
    # The script epoch adds monotonic elapsed time to a fixed time origin.
    # The origin can be truncated to a millisecond while frame submissions
    # have sub-ms precision. Only dispatch once the page clock has passed
    # the previous handoff. Never retry a dispatched action or alter its time.
    previous = None

    def one(name):
        nonlocal previous
        action = f"krateBench.input('{name}')"
        if previous is None:
            event = s.query(action)
        else:
            ready = f"performance.timeOrigin + performance.now() > {previous}"
            event = s.query(f"({ready}) ? {action} : false")
            if event is False:
                s.wait(lambda: s.query(ready), "page clock past the previous handoff")
                event = s.query(action)
        if event.get("ok") is not True:
            raise RuntimeError(f"{name}: the expected DOM state did not change")
        at = event["start"]
        if previous is not None and not previous < at:
            raise RuntimeError(f"{name}: dispatch {at} overlaps the previous handoff {previous}")
        frame = s.paint(at, changed=True)
        previous = frame["ended"]
        if not at < previous or round(previous - at, 3) <= 0:
            raise RuntimeError(f"{name}: invalid dispatch {at} and handoff {previous}")
        return {"name": name, "dispatch_epoch_ms": at, "paint_epoch_ms": frame["ended"],
                "input_to_paint_ms": round(frame["ended"] - at, 3),
                "submission": {k: frame[k] for k in ("commands", "present", "resolves", "rasters") if k in frame}}

    samples = []
    for action, undo in (("click", None), ("menu", "dismiss"), ("dialog", "close"), ("key", None)):
        for _ in range(times * (4 if action == "key" else 2)):
            samples.append(one(action))
            if undo:
                one(undo)
    return {"samples": samples, "burst": one("burst200")}


def scroll(s, rate, duration):
    count = s.query("document.getElementById('rows').children.length")
    if count != 10000:
        raise RuntimeError(f"expected 10000 list rows, got {count}")
    # The initial present can precede hydration. Finish the list layout first.
    s.query("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")
    extent = s.query(f"krateBench.scroll({rate}, {duration})")
    # Wait in the page. Polling the control channel here would add work to every frame.
    times = s.query("""new Promise(done => {
        const check = () => krateBench.times ? done(krateBench.times) : setTimeout(check, 100);
        check();
    })""")
    origin, moved = s.query("[performance.timeOrigin, scrollY]")
    frames = [f["ended"] for f in content_frames(s.log) if f["ended"] >= origin + times[0]]
    if extent <= 0 or moved <= 0 or len(times) < 2 or len(frames) < 2:
        raise RuntimeError("scroll did not produce multiple content paints")
    return {"rows": count, "rate_css_px_per_s": rate, "requested_ms": duration, "end_css_px": moved,
            "raf_epoch_ms": [round(origin + t, 3) for t in times], "paint_epoch_ms": frames,
            "frame_intervals_ms": [round(b - a, 3) for a, b in zip(frames, frames[1:])]}


def capture(shell, app, args):
    with launch(shell, app, "/work/", False) as (s, startup):
        time.sleep(IDLE_SECONDS)
        startup["memory"] = {**tree(s.proc.pid, process_rows()), "idle_seconds": IDLE_SECONDS,
                             "metric": "working set" if sys.platform == "win32" else "RSS"}
    with launch(shell, app, "/work/", True) as (s, work):
        work.update(inputs(s, args.times))
    with launch(shell, app, "/list/", True) as (s, scrolling):
        scrolling.update(scroll(s, args.rate, args.ms))
    return {"startup": startup, "input": work, "scroll": scrolling}


def binaries(folder, sha):
    suffix = ".exe" if sys.platform == "win32" else ""
    folder = folder.resolve()
    cli = folder / ("krate" + suffix)
    if not cli.is_file():
        cli = folder / ("krate-rs" + suffix)
    shell = folder / ("krate-shell-native" + suffix)
    doctor = json.loads(output(shell, "--doctor"))
    version = output(cli, "--version")
    if "(rust)" not in version or "(rust)" not in doctor["shell"] or not doctor.get("renderers", {}).get("native"):
        raise RuntimeError("Rust CLI and native Rust shell required")
    build_id = {"sha": sha, "cli": version, "shell": doctor["shell"],
                "cli_sha256": digest(cli), "shell_sha256": digest(shell)}
    return cli, shell, doctor, build_id


def measure(args):
    cli, shell, doctor, build_id = binaries(args.bin, args.sha)
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp" if sys.platform == "darwin" else None) as root:
        app, fixture = build(Path(root), cli, shell, args.packages)
        return {"schema": 1, "started_utc": datetime.now(timezone.utc).isoformat(), "build": build_id,
                "os": doctor["os"], "os_version": doctor.get("osVersion") or platform.version(), "arch": doctor["arch"],
                "hardware": hardware(), "backend_trace": TRACE, "fixture": fixture,
                "units": {"duration": "ms", "timestamp": "Unix epoch ms", "memory": "bytes",
                          "position": "CSS pixels", "rate": "CSS pixels/s"},
                "input_source": "process-local DOM click and InputEvent",
                "paint": "KRATE_FRAME_LOG ended, commands > 0 and present > 0",
                "rounds": [capture(shell, app, args) for _ in range(args.rounds)]}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", required=True, type=Path, help="directory of the Rust CLI and native shell")
    ap.add_argument("--sha", required=True, help="full source commit of those binaries")
    ap.add_argument("--packages", type=Path, default=HERE.parents[3] / "packages",
                    help="built workspace packages directory of the measured version")
    ap.add_argument("--out", required=True, type=Path, help="fresh output JSON path")
    ap.add_argument("--times", type=int, default=5, help="groups of ten single inputs per round")
    ap.add_argument("--ms", type=int, default=5000, help="scroll duration in milliseconds")
    ap.add_argument("--rate", type=int, default=4000, help="scroll speed in CSS pixels per second")
    ap.add_argument("--rounds", type=int, default=1)
    args = ap.parse_args()
    if not re.fullmatch("[0-9a-f]{40}", args.sha) or int(args.sha, 16) == 0:
        ap.error("--sha must be a nonzero full lowercase Git commit hash")
    if min(args.rounds, args.times, args.ms, args.rate) < 1:
        ap.error("counts, duration and scroll rate must be positive")
    if args.out.exists():
        ap.error("choose a fresh --out path")
    result = measure(args)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("x", encoding="utf-8") as out:
        json.dump(result, out, indent=2, allow_nan=False)
        out.write("\n")
    print("Saved", args.out)


if __name__ == "__main__":
    main()
