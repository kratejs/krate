#!/usr/bin/env python3
"""Capture native CPU/GPUI or system WebView samples on macOS, Windows or Linux X11."""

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
WEBVIEW_TRACE = "renderer=webview window=system"
TIMEOUT = 120
IDLE_SECONDS = 6

WEBVIEW_FIRST_PAINT_JS = """new Promise((resolve) => {
  const readPaint = () => {
    const paints = performance.getEntriesByType('paint');
    const fcp = paints.find((e) => e.name === 'first-contentful-paint');
    if (fcp && fcp.startTime > 0) {
      return { source: 'first-contentful-paint', epoch_ms: performance.timeOrigin + fcp.startTime };
    }
    const fp = paints.find((e) => e.name === 'first-paint');
    if (fp && fp.startTime > 0) {
      return { source: 'first-paint', epoch_ms: performance.timeOrigin + fp.startTime };
    }
    return null;
  };
  const finish = () => {
    const found = readPaint();
    resolve(found || { source: 'raf-after-load', epoch_ms: performance.timeOrigin + performance.now() });
  };
  const checkLoad = () => {
    const nav = performance.getEntriesByType('navigation')[0];
    if (!nav || !(nav.loadEventEnd > 0)) {
      setTimeout(checkLoad, 10);
      return;
    }
    const found = readPaint();
    if (found) resolve(found);
    else requestAnimationFrame(() => requestAnimationFrame(finish));
  };
  checkLoad();
})"""


def normalize_target(renderer="native", window=None):
    if renderer not in ("native", "webview"):
        raise ValueError(f"unsupported renderer: {renderer}")
    if renderer == "webview":
        chosen = "system" if window is None else window
        if chosen != "system":
            raise ValueError("webview renderer uses --window system")
        return renderer, chosen
    chosen = "cpu" if window is None else window
    if chosen not in ("cpu", "gpui"):
        raise ValueError("native renderer requires --window cpu or gpui")
    return renderer, chosen


def trace_for(renderer="native", window=None):
    renderer, window = normalize_target(renderer, window)
    return f"renderer={renderer} window={window}"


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


def darwin_webkit_pids():
    """Return running macOS WebKit XPC service PIDs."""
    if sys.platform != "darwin":
        return set()
    pids = set()
    for line in output("ps", "-axo", "pid=,comm=").splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) == 2 and re.search(r"com\.apple\.WebKit\.(WebContent|Networking|GPU)", parts[1]):
            pids.add(int(parts[0]))
    return pids


def tree(root, rows, extra_pids=()):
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
    added_xpc = []
    extra_todo = [pid for pid in extra_pids if pid not in processes and sizes.get(pid, 0) > 0]
    while extra_todo:
        pid = extra_todo.pop()
        if pid not in processes:
            processes[pid] = sizes[pid]
            added_xpc.append(pid)
            extra_todo.extend(children.get(pid, ()))
    result = {"root_pid": root, "resident_bytes_by_pid": processes,
              "total_resident_bytes": sum(processes.values())}
    if added_xpc:
        result["included_xpc_pids"] = sorted(added_xpc)
    return result


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def build(root, cli, shell, packages, renderer="native", window=None):
    renderer, window = normalize_target(renderer, window)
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
    command = [cli, "native", "build", ".", "--renderer", renderer]
    if renderer == "native":
        command.extend(["--window", window])
    command.extend(["--shell", shell])
    subprocess.run(command, cwd=project, check=True, timeout=TIMEOUT)
    app = project / "dist-native" / "app"
    manifest = json.loads((app / "app.json").read_text(encoding="utf-8"))
    if renderer == "native":
        if manifest.get("renderer") != "native" or manifest.get("rendererWindow") != window or manifest.get("debug"):
            raise RuntimeError(f"expected a native {window} app with debug disabled")
    else:
        if manifest.get("renderer") not in (None, "", "webview") or manifest.get("debug"):
            raise RuntimeError("expected a webview app with debug disabled")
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

    def webview_first_paint(self, start):
        if self.line() != "ready":
            raise RuntimeError("webview shell was not ready")

        def probe():
            try:
                return self.query(WEBVIEW_FIRST_PAINT_JS)
            except RuntimeError:
                return None

        paint = self.wait(probe, "webview first contentful paint")
        epoch_ms = paint.get("epoch_ms") if isinstance(paint, dict) else None
        source = paint.get("source") if isinstance(paint, dict) else None
        if not isinstance(epoch_ms, (int, float)) or not source:
            raise RuntimeError(f"invalid webview paint record: {paint}")
        if epoch_ms < start:
            raise RuntimeError(f"webview paint {epoch_ms} precedes spawn {start}")
        return {"ended": round(epoch_ms, 3), "source": source}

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

    def ready_webview(self, page, already_ready=False):
        if not already_ready and self.line() != "ready":
            raise RuntimeError("webview shell was not ready")

        def loaded():
            try:
                return self.query("performance.getEntriesByType('navigation')[0]?.loadEventEnd")
            except RuntimeError:
                return None

        self.wait(loaded, "webview load")
        route, width, height, scale, agent = self.query(
            "[location.pathname, innerWidth, innerHeight, devicePixelRatio, navigator.userAgent]")
        if route != page or not agent or "KrateNative/" in agent or self.query(PAGE) is not True:
            raise RuntimeError(f"unexpected webview renderer or fixture: {agent} at {route}")
        return {"width_css_px": width, "height_css_px": height, "device_pixel_ratio": scale}, agent


@contextmanager
def launch_directory(parent):
    home = Path(tempfile.mkdtemp(prefix="kb-", dir=parent))
    try:
        yield str(home)
    finally:
        # WebView2 releases profile locks asynchronously after the host exits.
        deadline = time.monotonic() + TIMEOUT
        while True:
            try:
                shutil.rmtree(home)
                break
            except OSError as error:
                if getattr(error, "winerror", None) not in (2, 3, 5, 32, 145) or time.monotonic() >= deadline:
                    raise
                time.sleep(.05)


@contextmanager
def launch(binary, app, page, dev, renderer="native", window=None):
    renderer, window = normalize_target(renderer, window)
    expected_trace = trace_for(renderer, window)
    use_dev = True if renderer == "webview" else dev
    config = app / "app.json"
    manifest = json.loads(config.read_text(encoding="utf-8"))
    manifest["window"]["path"] = page
    config.write_text(json.dumps(manifest), encoding="utf-8")
    with launch_directory(app.parent) as scratch:
        home = Path(scratch)
        log, err = home / "frames", home / "stderr"
        env = dict(os.environ, KRATE_RENDERER_TRACE="1")
        if renderer == "native":
            env["KRATE_FRAME_LOG"] = str(log)
        for key in ("HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_DATA_HOME",
                    "XDG_CACHE_HOME", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "KRATE_CRASH_DIR"):
            env[key] = scratch
        if sys.platform == "darwin":
            env["XDG_RUNTIME_DIR"] = scratch
        elif sys.platform.startswith("linux"):
            env.setdefault("XAUTHORITY", str(Path.home() / ".Xauthority"))
        command = [binary, *(["--dev"] if use_dev else []), app]
        with err.open("wb") as errors:
            start = time.time_ns() / 1e6
            with subprocess.Popen(command, cwd=home, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=errors, encoding="utf-8", bufsize=1) as proc:
                try:
                    s = Shell(proc, log)
                    first = s.paint(start) if renderer == "native" else s.webview_first_paint(start)
                    if expected_trace not in err.read_text(encoding="utf-8", errors="replace"):
                        raise RuntimeError(f"missing backend trace: {expected_trace}")
                    details = {"page": page, "dev": use_dev, "spawn_epoch_ms": start,
                               "first_paint_epoch_ms": first["ended"],
                               "first_paint_ms": round(first["ended"] - start, 3)}
                    if renderer == "webview":
                        details["paint_source"] = first["source"]
                    if dev:
                        if renderer == "native":
                            details["viewport"] = s.ready(page)
                        else:
                            details["viewport"], details["user_agent"] = s.ready_webview(page, already_ready=True)
                    yield s, details
                    if renderer == "native" and env.get("KRATE_PRESENT_TRACE") == "1":
                        trace = err.read_text(encoding="utf-8", errors="replace")
                        details["display_waits_over_16ms_us"] = [
                            int(us) for us in re.findall(r"krate: display wait_us=(\d+)", trace)]
                        details["present_trace"] = [
                            dict((key, int(value)) for key, value in re.findall(r"(\w+)=(\d+)", line))
                            for line in trace.splitlines() if "krate: presented window=" in line]
                    if proc.poll() is not None:
                        raise RuntimeError(f"early shell exit: {proc.returncode}")
                    if use_dev:
                        proc.stdin.write("quit\n")
                        proc.stdin.flush()
                        if s.line() != "ok" or proc.wait(timeout=TIMEOUT) != 0:
                            raise RuntimeError("shell failed to quit")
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


def inputs(s, times, renderer="native"):
    # The script epoch adds monotonic elapsed time to a fixed time origin.
    # The origin can be truncated to a millisecond while frame submissions
    # have sub-ms precision. Only dispatch once the page clock has passed
    # the previous handoff. Never retry a dispatched action or alter its time.
    previous = None

    def one(name):
        nonlocal previous
        method = "inputAndPaint" if renderer == "webview" else "input"
        action = f"krateBench.{method}('{name}')"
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
        if renderer == "webview":
            ended = event.get("end")
            if not isinstance(ended, (int, float)):
                raise RuntimeError(f"{name}: missing webview paint timestamp")
            previous = ended
            if not at < previous or round(previous - at, 3) <= 0:
                raise RuntimeError(f"{name}: invalid dispatch {at} and handoff {previous}")
            return {"name": name, "dispatch_epoch_ms": at, "paint_epoch_ms": round(previous, 3),
                    "input_to_paint_ms": round(previous - at, 3), "paint_source": "raf-messagechannel"}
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


def scroll(s, rate, duration, renderer="native"):
    count = s.query("document.getElementById('rows').children.length")
    if count != 10000:
        raise RuntimeError(f"expected 10000 list rows, got {count}")
    # The initial present can precede hydration. Finish the list layout first.
    s.query("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")
    record_paints = "true" if renderer == "webview" else "false"
    extent = s.query(f"krateBench.scroll({rate}, {duration}, {record_paints})" if renderer == "webview"
                     else f"krateBench.scroll({rate}, {duration})")
    # Wait in the page. Polling the control channel here would add work to every frame.
    if renderer == "webview":
        times, raw_paints = s.query("""new Promise(done => {
            const check = () => (krateBench.times && krateBench.paintTimes)
              ? done([krateBench.times, krateBench.paintTimes])
              : setTimeout(check, 100);
            check();
        })""")
        origin, moved = s.query("[performance.timeOrigin, scrollY]")
        frames = [round(t, 3) for t in raw_paints if t >= origin + times[0]]
    else:
        times = s.query("""new Promise(done => {
            const check = () => krateBench.times ? done(krateBench.times) : setTimeout(check, 100);
            check();
        })""")
        origin, moved = s.query("[performance.timeOrigin, scrollY]")
        submissions = [f for f in content_frames(s.log) if f["ended"] >= origin + times[0]]
        frames = [f["ended"] for f in submissions]
    if extent <= 0 or moved <= 0 or len(times) < 2 or len(frames) < 2:
        raise RuntimeError("scroll did not produce multiple content paints")
    intervals = [round(b - a, 3) for a, b in zip(frames, frames[1:])]
    if min(intervals) <= 0:
        raise RuntimeError("scroll produced non-increasing paint timestamps")
    return {"rows": count, "rate_css_px_per_s": rate, "requested_ms": duration, "end_css_px": moved,
            "raf_epoch_ms": [round(origin + t, 3) for t in times], "paint_epoch_ms": frames,
            "frame_intervals_ms": intervals,
            "over_33_ms": [{"index": i, "interval_ms": delta,
                            **({"submission": submissions[i]} if renderer == "native" else {})}
                           for i, delta in enumerate(intervals, 1) if delta > 33]}


def capture(shell, app, args, renderer="native", window=None):
    renderer, window = normalize_target(renderer, window)
    before_webkit = darwin_webkit_pids() if renderer == "webview" else set()
    with launch(shell, app, "/work/", False, renderer=renderer, window=window) as (s, startup):
        time.sleep(IDLE_SECONDS)
        extra = darwin_webkit_pids() - before_webkit if renderer == "webview" else ()
        startup["memory"] = {**tree(s.proc.pid, process_rows(), extra_pids=extra),
                             "idle_seconds": IDLE_SECONDS,
                             "metric": "working set" if sys.platform == "win32" else "RSS"}
    with launch(shell, app, "/work/", True, renderer=renderer, window=window) as (s, work):
        work.update(inputs(s, args.times, renderer=renderer))
    with launch(shell, app, "/list/", True, renderer=renderer, window=window) as (s, scrolling):
        scrolling.update(scroll(s, args.rate, args.ms, renderer=renderer))
    return {"startup": startup, "input": work, "scroll": scrolling}


def binaries(folder, sha, renderer="native", window=None):
    renderer, window = normalize_target(renderer, window)
    suffix = ".exe" if sys.platform == "win32" else ""
    folder = folder.resolve()
    cli = folder / ("krate" + suffix)
    if not cli.is_file():
        cli = folder / ("krate-rs" + suffix)
    if renderer == "webview":
        shell = folder / ("krate-shell" + suffix)
        if not shell.is_file():
            shell = folder / ("krate-shell-native" + suffix)
    else:
        shell = folder / ("krate-shell-native" + suffix)
    doctor = json.loads(output(shell, "--doctor"))
    version = output(cli, "--version")
    if "(rust)" not in version or "(rust)" not in doctor["shell"]:
        raise RuntimeError("Rust CLI and Rust shell required")
    if renderer == "native":
        native_info = doctor.get("renderers", {}).get("native")
        if not native_info:
            raise RuntimeError("Rust CLI and native Rust shell required")
        if isinstance(native_info, dict) and "windows" in native_info and window not in native_info["windows"]:
            raise RuntimeError(f"native shell does not support window backend {window}")
    build_id = {"sha": sha, "cli": version, "shell": doctor["shell"],
                "cli_sha256": digest(cli), "shell_sha256": digest(shell)}
    return cli, shell, doctor, build_id


def measure(args):
    renderer, window = normalize_target(getattr(args, "renderer", "native"), getattr(args, "window", None))
    cli, shell, doctor, build_id = binaries(args.bin, args.sha, renderer=renderer, window=window)
    paint_desc = ("KRATE_FRAME_LOG ended, commands > 0 and present > 0" if renderer == "native"
                  else "WebView PerformancePaintTiming first-contentful-paint (startup) and post-rAF MessageChannel task (input and scroll)")
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp" if sys.platform == "darwin" else None) as root:
        app, fixture = build(Path(root), cli, shell, args.packages, renderer=renderer, window=window)
        return {"schema": 1, "started_utc": datetime.now(timezone.utc).isoformat(), "build": build_id,
                "renderer": renderer, "window": window,
                "os": doctor["os"], "os_version": doctor.get("osVersion") or platform.version(), "arch": doctor["arch"],
                "hardware": hardware(), "backend_trace": trace_for(renderer, window), "fixture": fixture,
                "units": {"duration": "ms", "timestamp": "Unix epoch ms", "memory": "bytes",
                          "position": "CSS pixels", "rate": "CSS pixels/s"},
                "input_source": "process-local DOM click and InputEvent",
                "paint": paint_desc,
                "rounds": [capture(shell, app, args, renderer=renderer, window=window) for _ in range(args.rounds)]}


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", required=True, type=Path, help="directory of the Rust CLI and shell")
    ap.add_argument("--sha", required=True, help="full source commit of those binaries")
    ap.add_argument("--packages", type=Path, default=HERE.parents[3] / "packages",
                    help="built workspace packages directory of the measured version")
    ap.add_argument("--renderer", choices=("native", "webview"), default="native",
                    help="renderer backend to benchmark (default: native)")
    ap.add_argument("--window", choices=("cpu", "gpui", "system"), default=None,
                    help="window backend (cpu or gpui for native; system for webview)")
    ap.add_argument("--out", required=True, type=Path, help="fresh output JSON path")
    ap.add_argument("--times", type=int, default=5, help="groups of ten single inputs per round")
    ap.add_argument("--ms", type=int, default=5000, help="scroll duration in milliseconds")
    ap.add_argument("--rate", type=int, default=4000, help="scroll speed in CSS pixels per second")
    ap.add_argument("--rounds", type=int, default=1)
    args = ap.parse_args()
    try:
        args.renderer, args.window = normalize_target(args.renderer, args.window)
    except ValueError as e:
        ap.error(str(e))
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
