#!/usr/bin/env python3
"""Measures the webview shell against the native one on the same apps.

    bench.py <suite> --apps DIR --bin DIR --out FILE [--rounds 7]

Suites: start, memory, work, input, scroll, frames, stress. The shells take
turns run by run. DIR of --bin has `krate-shell`, `krate-shell-native` and
`xprobe`; DIR of --apps has one app directory for each page, with the page as
`window.path` in app.json (see README.md). Needs a display with a window
manager and xdotool. Every run is one line of JSON in FILE; `report.py` makes
tables of them.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
TICK = os.sysconf("SC_CLK_TCK")
KINDS = {"webview": "krate-shell", "native": "krate-shell-native"}
PAGE = open(os.path.join(HERE, "page.js")).read()


def load():
    with open("/proc/loadavg") as f:
        return float(f.read().split()[0])


def tree(pid):
    """The process and all below it."""
    out, todo = [], [pid]
    while todo:
        p = todo.pop()
        out.append(p)
        try:
            for t in os.listdir(f"/proc/{p}/task"):
                with open(f"/proc/{p}/task/{t}/children") as f:
                    todo += [int(c) for c in f.read().split()]
        except OSError:
            pass
    return out


def memory(pid):
    """PSS and private dirty of the tree in MiB, and its processes."""
    total = {"Pss": 0, "Private_Dirty": 0}
    names = {}
    for p in tree(pid):
        try:
            with open(f"/proc/{p}/smaps_rollup") as f:
                found = {l.split(":")[0]: int(l.split()[1]) for l in f if l.split(":")[0] in total}
            name = open(f"/proc/{p}/comm").read().strip()
        except (OSError, ValueError):
            continue
        for k, v in found.items():
            total[k] += v
        names[f"{name}"] = names.get(name, 0) + found.get("Pss", 0) / 1024
    return {"pss": total["Pss"] / 1024, "dirty": total["Private_Dirty"] / 1024, "procs": names}


def cpu(pid):
    """Processor seconds the tree used so far."""
    ticks = 0
    for p in tree(pid):
        try:
            with open(f"/proc/{p}/stat") as f:
                rest = f.read().rsplit(")", 1)[1].split()
            ticks += int(rest[11]) + int(rest[12])
        except OSError:
            pass
    return ticks / TICK


def server(args):
    """Processor seconds of the X server, which draws for its programs."""
    return cpu(args.xserver) if args.xserver else 0


class Shell:
    def __init__(self, args, kind, app, dev=True, env=None, wrap=()):
        self.args, self.kind = args, kind
        self.dir = os.path.join(args.apps, app)
        env = dict(os.environ, KRATE_NATIVE_RENDERER=kind, **(env or {}))
        # What the last run stored must not help this one.
        store = os.path.join(args.scratch, "store")
        shutil.rmtree(store, ignore_errors=True)
        for name in ("CACHE", "DATA", "CONFIG"):
            env[f"XDG_{name}_HOME"] = os.path.join(store, name.lower())
            os.makedirs(env[f"XDG_{name}_HOME"])
        command = [*wrap, os.path.join(args.bin, KINDS[kind]), *(["--dev"] if dev else []), self.dir]
        self.log = open(os.path.join(args.scratch, f"{kind}.err"), "w")
        self.t0 = time.time() * 1000
        self.p = subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=self.log, text=True, bufsize=1)
        self.pid = self.p.pid
        self.probe = None
        if dev:
            while (line := self.p.stdout.readline()).strip() != "ready":
                if not line:
                    raise RuntimeError(f"{kind}: ended before it was ready")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.probe:
            self.probe.stdin.close()
            self.probe.wait(10)
        self.p.terminate()
        try:
            self.p.wait(15)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()
        self.log.close()
        time.sleep(0.5)

    def command(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()
        answer = self.p.stdout.readline().strip()
        if not answer.startswith("ok"):
            raise RuntimeError(f"{self.kind}: {line[:80]}: {answer[:300]}")
        return answer[3:]

    def query(self, js):
        return json.loads(self.command("query @json " + json.dumps(js)) or "null")

    def loaded(self):
        """When the load event ended, from the start of the process."""
        js = ("(() => { const n = performance.getEntriesByType('navigation')[0];"
              "return n && n.loadEventEnd > 0 ? performance.timeOrigin + n.loadEventEnd : 0; })()")
        end = time.time() + 60
        while time.time() < end:
            try:
                at = self.query(js)
                if at:
                    return at - self.t0
            except RuntimeError:
                pass
            time.sleep(0.02)
        raise RuntimeError(f"{self.kind}: the page did not load")

    def window(self):
        with open(os.path.join(self.dir, "app.json")) as f:
            title = json.load(f)["window"]["title"]
        end = time.time() + 60
        while time.time() < end:
            found = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", f"^{title}$"],
                                   capture_output=True, text=True).stdout.split()
            if found:
                return found[-1]
            time.sleep(0.005)
        raise RuntimeError(f"{self.kind}: no window")

    def x(self, *words):
        """A command of xprobe on the window."""
        if not self.probe:
            self.probe = subprocess.Popen([os.path.join(self.args.bin, "xprobe"), self.window()],
                                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=1)
            assert self.probe.stdout.readline().strip() == "ready"
        self.probe.stdin.write(" ".join(map(str, words)) + "\n")
        self.probe.stdin.flush()
        answer = self.probe.stdout.readline().strip()
        if not answer.startswith("ok"):
            raise RuntimeError(f"{self.kind}: {words}: {answer}")
        return [float(v) for v in answer.split()[1:]]

    def ready(self, settle=1.5):
        self.loaded()
        self.query(PAGE)
        time.sleep(settle)


def start(args, kind, app):
    with Shell(args, kind, app) as s:
        out = {}
        if app != "blank":
            size = json.load(open(os.path.join(s.dir, "app.json")))["window"]
            s.x("roi", 0, 0, size["width"], size["height"])
            out["content_ms"] = s.x("first", 60000)[0] - s.t0
        out["load_ms"] = s.loaded()
        return out


def memory_suite(args, kind, app):
    # Without --dev, as an app that people have.
    with Shell(args, kind, app, dev=False) as s:
        s.window()
        time.sleep(args.settle + 1)
        return memory(s.pid)


def work(args, kind, app):
    names = {"work": ["clicks", "typing", "nodes", "rows", "dialog"], "docs": ["toggle", "theme"]}[app]
    with Shell(args, kind, app) as s:
        s.ready(3 if app == "docs" else 1.5)
        return {n: s.query(f"krateBench.measure('{n}', {args.times})") for n in names}


KEY_A, KEY_ESCAPE = 38, 9


def input_suite(args, kind, app):
    with Shell(args, kind, app) as s:
        s.ready()
        out = {}

        def box(name, pad=0):
            x, y, w, h = s.query(f"krateBench.box('{name}')")
            return x + w // 2, y + h // 2, (x, y, w, h)

        def answers(name, target, roi, undo=None):
            x, y, _ = box(target)
            s.x("move", x, y)
            time.sleep(0.3)
            s.x("roi", *roi)
            found = []
            for _ in range(args.times * 2):
                found.append(s.x("click")[0])
                time.sleep(0.08)
                if undo:
                    undo()
                    time.sleep(0.12)
            out[name] = found

        answers("click", "count", box("counted")[2])
        answers("menu", "more", (420, 320, 200, 60), lambda: s.query("(document.getElementById('more').click(), 1)"))
        # The dialog is in the middle of the window.
        w, h = s.query("[innerWidth, innerHeight]")
        answers("dialog", "open", (w // 2 - 150, h // 2 - 60, 300, 120),
                lambda: s.query("(document.getElementById('dialog').close(), 1)"))
        x, y, _ = box("field")
        s.x("move", x, y)
        s.x("down")
        s.x("up")
        time.sleep(0.3)
        s.x("roi", *box("typed")[2][:2], 900, 20)
        s.query("(document.getElementById('typed').style.minHeight = '20px', 1)")
        s.x("roi", *box("typed")[2])
        keys = []
        for _ in range(args.times * 4):
            keys.append(s.x("key", KEY_A)[0])
            time.sleep(0.05)
        out["key"] = keys
        have = s.query("document.getElementById('field').value.length")
        s.query(f"(krateBench.watch({have + 200}), 1)")
        sent = s.x("burst", KEY_A, 200, 0)[0]
        end = time.time() + 30
        reached = 0
        while not reached and time.time() < end:
            time.sleep(0.05)
            reached = s.query("krateBench.reached")
        out["burst200"] = reached - sent
        out["burst_ok"] = bool(reached) and s.query("document.getElementById('typed').textContent.length") == have + 200
        return out


def frames_of(times, gap=3.0):
    """The starts of pictures: what is drawn within `gap` ms is one."""
    out = []
    last = -1e9
    for t in times:
        if t - last > gap:
            out.append(t)
        last = t
    return out


def moving(args, s, begin, ms, record):
    """Runs an animation of the page and records its pictures meanwhile."""
    s.query(begin)
    c0, x0, t0 = cpu(s.pid), server(args), time.time()
    shown = s.x(*record, ms - 300)
    spent = time.time() - t0
    used, drawing = (cpu(s.pid) - c0) / spent, (server(args) - x0) / spent
    times = None
    end = time.time() + 30
    while times is None and time.time() < end:
        time.sleep(0.2)
        times = s.query("krateBench.times")
    raf = [b - a for a, b in zip(times, times[1:])]
    pictures = frames_of(shown)
    return {"raf": raf, "shown": [b - a for a, b in zip(pictures, pictures[1:])],
            "cpu": used * 100, "xserver": drawing * 100}


def scroll(args, kind, app):
    env = {}
    if args.scale != 1:
        env = {"GDK_SCALE": str(args.scale), "WINIT_X11_SCALE_FACTOR": str(args.scale)}
    if kind == "native" and args.framelog:
        env["KRATE_FRAME_LOG"] = args.framelog
    with Shell(args, kind, app, env=env) as s:
        s.ready(4)
        s.x("move", 640, 400)
        out = {"inner": s.query("[innerWidth, innerHeight, devicePixelRatio, document.documentElement.scrollHeight]")}
        if app == "moving":
            out["frames"] = moving(args, s, f"(krateBench.frames({args.ms}), 1)", args.ms, ["record"])
            return out
        out["frames"] = moving(args, s, f"krateBench.scroll({args.rate}, {args.ms})", args.ms, ["record"])
        s.query("(scrollTo(0, 0), 1)")
        time.sleep(1)
        # A wheel that turns 33 times a second.
        c0, t0, y0 = cpu(s.pid), time.time(), s.query("scrollY")
        shown = s.x("wheel", args.ms, 30)
        used = (cpu(s.pid) - c0) / (time.time() - t0)
        time.sleep(0.5)
        pictures = frames_of(shown)
        out["wheel"] = {"shown": [b - a for a, b in zip(pictures, pictures[1:])], "cpu": used * 100,
                        "moved": s.query("scrollY") - y0}
        return out


SUITES = {"start": (start, ["blank", "tasks", "docs"]), "memory": (memory_suite, ["blank", "tasks", "docs"]),
          "work": (work, ["work", "docs"]), "input": (input_suite, ["work"]),
          "scroll": (scroll, ["docs", "list", "moving"])}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("suite", choices=SUITES)
    ap.add_argument("--apps", required=True)
    ap.add_argument("--bin", required=True)
    ap.add_argument("--scratch", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--rounds", type=int, default=7)
    ap.add_argument("--only", nargs="*")
    ap.add_argument("--kinds", nargs="*", default=list(KINDS))
    ap.add_argument("--times", type=int, default=5)
    ap.add_argument("--settle", type=float, default=5)
    ap.add_argument("--rate", type=float, default=4000)
    ap.add_argument("--ms", type=int, default=5000)
    ap.add_argument("--scale", type=int, default=1)
    ap.add_argument("--framelog")
    ap.add_argument("--xserver", type=int, help="process id of the X server, to count its processor time")
    args = ap.parse_args()
    run, apps = SUITES[args.suite]
    with open(args.out, "a") as out:
        for n in range(args.rounds):
            kinds = args.kinds if n % 2 == 0 else args.kinds[::-1]
            for app in args.only or apps:
                for kind in kinds:
                    before = load()
                    try:
                        found = run(args, kind, app)
                    except (RuntimeError, AssertionError, OSError, subprocess.SubprocessError) as e:
                        found = {"error": str(e)}
                        print(f"round {n} {app} {kind}: {e}", file=sys.stderr)
                    line = {"suite": args.suite, "app": app, "kind": kind, "round": n, "scale": args.scale,
                            "load": [before, load()], "result": found}
                    out.write(json.dumps(line) + "\n")
                    out.flush()


if __name__ == "__main__":
    main()
