#!/usr/bin/env python3
"""Compare two release builds in one desktop session (macOS, Windows or Linux X11)."""

import argparse
from datetime import datetime, timezone
import json
import math
from pathlib import Path
import platform
import re
import statistics
import sys
import tempfile
import time

import desktop


HZ = 60
RATE = 4000
BUILDS = ("alpha", "candidate")


def prepare(root, folder, sha, packages, renderer="native", window=None):
    renderer, window = desktop.normalize_target(renderer, window)
    cli, shell, doctor, identity = desktop.binaries(folder, sha, renderer=renderer, window=window)
    app, fixture = desktop.build(root, cli, shell, packages, renderer=renderer, window=window)
    version = fixture["packages"]["core"]
    if (set(fixture["packages"].values()) != {version}
            or identity["shell"] != f"krate-shell {version} (rust)"
            or identity["cli"] != f"krate v{version} (rust)"):
        raise RuntimeError(f"mismatched CLI, shell or workspace packages for {sha}")

    # Count the single runnable distribution, excluding the build staging tree.
    target = f"{doctor['os']}-{doctor['arch']}"
    dist = app.parent / target
    binary = dist / ("Native Bench.exe" if sys.platform == "win32" else "Native Bench")
    if desktop.digest(binary) != identity["shell_sha256"]:
        raise RuntimeError("installed shell differs from the measured shell")
    for name, expected in fixture["files_sha256_before_route_selection"].items():
        if desktop.digest(dist / "app" / name) != expected:
            raise RuntimeError(f"installed app differs from measured fixture at {name}")
    files = {p.relative_to(dist).as_posix(): p.stat().st_size for p in sorted(dist.rglob("*")) if p.is_file()}
    return (shell, app, renderer, window), {
        "build": identity, "target": target, "os_version": doctor.get("osVersion") or platform.version(),
        "renderer": renderer, "window": window, "backend_trace": desktop.trace_for(renderer, window),
        "fixture": fixture, "installed_files_bytes": files, "startups": [], "inputs": [],
    }


def check_builds(a, b, smoke):
    for key in ("target", "os_version"):
        if a[key] != b[key]:
            raise RuntimeError(f"mismatched {key}")
    for key in ("app", "page_js_sha256"):
        if a["fixture"][key] != b["fixture"][key]:
            raise RuntimeError(f"mismatched {key}")
    same_backend = (a.get("renderer", "native"), a.get("window", "cpu")) == (
        b.get("renderer", "native"), b.get("window", "cpu"))
    if not smoke and same_backend:
        for key in ("sha", "shell", "shell_sha256", "cli_sha256"):
            if a["build"][key] == b["build"][key]:
                raise RuntimeError(f"identical {key}, supply two distinct stamped release builds")


def intervals(times):
    gaps = [round(b - a, 3) for a, b in zip(times, times[1:])]
    if not gaps or min(gaps) <= 0:
        raise RuntimeError("need multiple strictly increasing timestamps")
    return gaps


def paced_scroll(shell, ticks, renderer="native"):
    rows = shell.query("document.getElementById('rows').children.length")
    if rows != 10000:
        raise RuntimeError(f"expected 10000 list rows, got {rows}")
    shell.query("new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done(true))))")
    expr = (f"krateBench.pacedScroll({HZ}, {ticks}, {RATE}, true)"
            if renderer == "webview" else f"krateBench.pacedScroll({HZ}, {ticks}, {RATE})")
    trace = shell.query(expr)
    if len(trace["updates"]) < 2:
        raise RuntimeError("too few scroll updates")
    slots, elapsed = zip(*trace["updates"])
    if slots[0] != 0 or slots[-1] != ticks - 1 or any(b <= a for a, b in zip(slots, slots[1:])):
        raise RuntimeError("incomplete or unordered scroll schedule")
    if any(t + 0.001 < i * 1000 / HZ for i, t in trace["updates"]):
        raise RuntimeError("early scroll update")
    start = trace["start_epoch_ms"]
    if renderer == "webview":
        raw_paints = trace.get("paint_epoch_ms") or []
        paints = [round(t, 3) for t in raw_paints if t >= start]
        moved = shell.query("scrollY")
    else:
        last = shell.paint(start + elapsed[-1])["ended"]
        moved = shell.query("scrollY")
        paints = [f["ended"] for f in desktop.content_frames(shell.log) if start <= f["ended"] <= last]
    if abs(moved - ticks * RATE / HZ) > 1:
        raise RuntimeError(f"unexpected final scroll position {moved}")
    result = {**trace, "rows": rows, "end_css_px": moved, "rate_css_px_per_s": RATE,
              "target_hz": HZ, "scheduled_slots": ticks, "skipped_slots": ticks - len(slots),
              "update_intervals_ms": intervals(elapsed), "paint_epoch_ms": paints,
              "frame_intervals_ms": intervals(paints)}
    if renderer == "webview":
        result["paint_source"] = "raf-messagechannel"
    return result


def unpack_program(spec):
    if len(spec) == 2:
        return spec[0], spec[1], "native", "cpu"
    return spec


def capture(programs, runs, smoke):
    # Alternate the first build on each pair. Rotate the idle snapshot through
    # successive startup pairs so both builds go first in some idle samples.
    blocks, starts, groups = (1, 1, 1) if smoke else (5, 6, 20)
    for block in range(blocks):
        for i in range(starts):
            order = BUILDS if (block * starts + i) % 2 == 0 else BUILDS[::-1]
            for name in order:
                binary, app, renderer, window = unpack_program(programs[name])
                launch_kwargs = {} if (renderer == "native" and window == "cpu") else {
                    "renderer": renderer, "window": window}
                before_webkit = desktop.darwin_webkit_pids() if renderer == "webview" else set()
                with desktop.launch(binary, app, "/work/", False, **launch_kwargs) as (shell, data):
                    data["pid"] = shell.proc.pid
                    if i == block:
                        time.sleep(desktop.IDLE_SECONDS)
                        extra = desktop.darwin_webkit_pids() - before_webkit if renderer == "webview" else ()
                        mem = (desktop.tree(shell.proc.pid, desktop.process_rows(), extra_pids=extra)
                               if extra else desktop.tree(shell.proc.pid, desktop.process_rows()))
                        data["memory"] = {**mem, "idle_seconds": desktop.IDLE_SECONDS}
                    runs[name]["startups"].append(data)
        for name in BUILDS if block % 2 == 0 else BUILDS[::-1]:
            binary, app, renderer, window = unpack_program(programs[name])
            launch_kwargs = {} if (renderer == "native" and window == "cpu") else {
                "renderer": renderer, "window": window}
            with desktop.launch(binary, app, "/work/", True, **launch_kwargs) as (shell, data):
                data.update(desktop.inputs(shell, groups) if renderer == "native"
                            else desktop.inputs(shell, groups, renderer="webview"))
                runs[name]["inputs"].append(data)
        print(f"Paired startup and input block {block + 1}/{blocks} complete", flush=True)

    for name in BUILDS[::-1]:
        binary, app, renderer, window = unpack_program(programs[name])
        launch_kwargs = {} if (renderer == "native" and window == "cpu") else {
            "renderer": renderer, "window": window}
        with desktop.launch(binary, app, "/list/", True, **launch_kwargs) as (shell, data):
            data.update(paced_scroll(shell, HZ * (1 if smoke else 5)) if renderer == "native"
                        else paced_scroll(shell, HZ * (1 if smoke else 5), renderer="webview"))
            runs[name]["scroll"] = data


def p95(values):
    return sorted(values)[math.ceil(0.95 * len(values)) - 1]


def summarize(run, smoke):
    startups = [s["first_paint_ms"] for s in run["startups"]]
    memory = [s["memory"]["total_resident_bytes"] for s in run["startups"] if "memory" in s]
    inputs = [s["input_to_paint_ms"] for work in run["inputs"] for s in work["samples"]]
    scroll = run["scroll"]
    frames = scroll["frame_intervals_ms"]
    paints = scroll["paint_epoch_ms"]
    updates = scroll["updates"]
    expected = (1, 1, 10, 60) if smoke else (30, 5, 1000, 300)
    if (len(startups), len(memory), len(inputs), scroll["scheduled_slots"]) != expected:
        raise RuntimeError("incomplete sample counts")
    if min(startups + memory + inputs + frames) <= 0:
        raise RuntimeError("invalid timing or memory sample")
    return {
        "starts": len(startups), "median_startup_ms": statistics.median(startups),
        "idle_snapshots": len(memory), "median_idle_bytes": statistics.median(memory),
        "installed_bytes": sum(run["installed_files_bytes"].values()),
        "inputs": len(inputs), "p95_input_ms": p95(inputs),
        "scroll_updates": len(updates), "skipped_slots": scroll["skipped_slots"],
        "update_hz": round(1000 * (len(updates) - 1) / (updates[-1][1] - updates[0][1]), 3),
        "p95_update_interval_ms": p95(scroll["update_intervals_ms"]),
        "presentations": len(paints), "paint_hz": round(1000 * len(frames) / (paints[-1] - paints[0]), 3),
        "p95_frame_ms": p95(frames), "max_frame_ms": max(frames),
    }


def thresholds(alpha, candidate):
    limits = {"p95_input_ms": 100, "p95_frame_ms": 33,
              "median_startup_ms": alpha["median_startup_ms"] * 11 / 10,
              "median_idle_bytes": alpha["median_idle_bytes"] * 11 / 10}
    return {key: {"limit": limit, "observed": candidate[key], "pass": candidate[key] <= limit}
            for key, limit in limits.items()}


def measure(args):
    started = datetime.now(timezone.utc).isoformat()
    alpha_renderer, alpha_window = desktop.normalize_target(
        getattr(args, "alpha_renderer", None) or getattr(args, "renderer", "native"),
        getattr(args, "alpha_window", None) if getattr(args, "alpha_renderer", None) or getattr(args, "alpha_window", None) is not None else getattr(args, "window", None),
    )
    cand_renderer, cand_window = desktop.normalize_target(
        getattr(args, "renderer", "native"),
        getattr(args, "window", None),
    )
    programs, runs = {}, {}
    with tempfile.TemporaryDirectory(prefix="kb-", dir="/tmp" if sys.platform == "darwin" else None) as root:
        programs["alpha"], runs["alpha"] = prepare(Path(root) / "a", args.alpha_bin,
                                                   args.alpha_sha, args.alpha_packages,
                                                   renderer=alpha_renderer, window=alpha_window)
        programs["candidate"], runs["candidate"] = prepare(Path(root) / "b", args.bin, args.sha, args.packages,
                                                           renderer=cand_renderer, window=cand_window)
        check_builds(runs["alpha"], runs["candidate"], args.smoke)
        hardware = desktop.hardware()
        capture(programs, runs, args.smoke)
    reference = runs["alpha"]["inputs"][0]["viewport"]
    for run in runs.values():
        if any(work["viewport"] != reference for work in run["inputs"]):
            raise RuntimeError("inconsistent input viewports or scales")
    if runs["candidate"]["scroll"]["viewport"] != runs["alpha"]["scroll"]["viewport"]:
        raise RuntimeError("inconsistent scroll viewports or scales")
    summary = {name: summarize(run, args.smoke) for name, run in runs.items()}
    checks = {} if args.smoke else thresholds(**summary)
    traces = {name: runs[name]["backend_trace"] for name in BUILDS}
    same_trace = traces["alpha"] == traces["candidate"]
    uses_webview = "webview" in (alpha_renderer, cand_renderer)
    handoff_desc = (
        "Native: KRATE_FRAME_LOG ended (Unix ms), present and commands > 0. "
        "WebView: PerformancePaintTiming first-contentful-paint (startup) and post-rAF MessageChannel task (input/scroll). "
        "Excludes OS delivery, compositing and scan-out."
        if uses_webview else
        "KRATE_FRAME_LOG ended (Unix ms), present and commands > 0. Excludes OS delivery, compositing and scan-out."
    )
    return {
        "schema": 1, "smoke": args.smoke, "started_utc": started,
        "finished_utc": datetime.now(timezone.utc).isoformat(),
        "hardware": hardware,
        "backend_trace": traces["candidate"] if same_trace else traces,
        "method": {
            "startup": "Fresh process and app home to first content paint. OS caches retained.",
            "input": "In-process DOM dispatch to next paint (native handoff with layout/raster work, or WebView post-rAF task). Resets and bursts excluded.",
            "scroll": "60 Hz deadlines. updates = [zero-based slot, elapsed ms]. Frame intervals between paints.",
            "handoff": handoff_desc,
            "memory": "Sum of process-tree " + ("working sets" if sys.platform == "win32" else "RSS")
                      + (" (plus newly spawned macOS WebKit XPC services for WebView)" if uses_webview and sys.platform == "darwin" else ""),
            "installed": "Uncompressed file lengths in dist-native/<target> before route selection",
            "p95": "nearest rank",
        },
        "runs": runs, "summary": summary, "proposed_limits": checks,
        "pass": all(c["pass"] for c in checks.values()) if checks else None,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for prefix in ("alpha-", ""):
        parser.add_argument("--" + prefix + "bin", required=True, type=Path)
        parser.add_argument("--" + prefix + "packages", required=True, type=Path)
        parser.add_argument("--" + prefix + "sha", required=True, help="source commit of the release binaries")
    parser.add_argument("--renderer", choices=("native", "webview"), default="native",
                        help="renderer for candidate (and alpha unless --alpha-renderer is set)")
    parser.add_argument("--window", choices=("cpu", "gpui", "system"), default=None,
                        help="window backend for candidate (and alpha unless --alpha-window is set)")
    parser.add_argument("--alpha-renderer", choices=("native", "webview"), default=None,
                        help="override alpha renderer for cross-backend paired comparisons")
    parser.add_argument("--alpha-window", choices=("cpu", "gpui", "system"), default=None,
                        help="override alpha window backend for cross-backend paired comparisons")
    parser.add_argument("--out", required=True, type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--enforce", action="store_true", help="exit 1 after saving if a proposed limit is exceeded")
    mode.add_argument("--smoke", action="store_true", help="short harness check with no verdict")
    args = parser.parse_args()
    try:
        desktop.normalize_target(args.renderer, args.window)
        alpha_renderer = args.alpha_renderer or args.renderer
        alpha_window = args.alpha_window if (args.alpha_renderer or args.alpha_window is not None) else args.window
        desktop.normalize_target(alpha_renderer, alpha_window)
    except ValueError as e:
        parser.error(str(e))
    if any(not re.fullmatch("[0-9a-f]{40}", sha) or not int(sha, 16) for sha in (args.alpha_sha, args.sha)):
        parser.error("use nonzero full lowercase Git commit hashes")
    if args.out.exists():
        parser.error("choose a fresh --out path")
    result = measure(args)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("x", encoding="utf-8") as out:
        json.dump(result, out, indent=2, allow_nan=False)
        out.write("\n")
    print(json.dumps({k: result[k] for k in ("summary", "proposed_limits", "pass")}, indent=2))
    print("Saved", args.out)
    if args.enforce and not result["pass"]:
        sys.exit(1)


if __name__ == "__main__":
    main()
