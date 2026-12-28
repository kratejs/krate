import ctypes
import gzip
import json
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

kit = Path(__file__).resolve().parent
root = kit / "pressure"
here = Path(sys.argv[1])
work = kit / "tools"
sys.path.insert(0, str(kit / "crates/krate-native-shell/tools/bench"))
import desktop
import paired
from pressure_report import speed_limit


class Usage(ctypes.Structure):
    # Mac SDK sys/resource.h rusage_info_v0
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, ctypes.c_uint64)
        for name in [
            "user",
            "system",
            "idle",
            "irq",
            "pageins",
            "wired",
            "resident",
            "footprint",
            "start",
            "exit",
        ]
    ]


usage = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True).proc_pid_rusage
usage.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.POINTER(Usage)]
usage.restype = ctypes.c_int


def memory(proc):
    assert proc.poll() is None
    info = Usage()
    if usage(proc.pid, 0, ctypes.byref(info)):
        raise OSError(ctypes.get_errno(), "proc_pid_rusage")
    return [time.time_ns() / 1e6, info.resident, info.footprint]


def watch(proc, stop, measurements):
    while not stop.wait(0.1):
        measurements.append(memory(proc))


def probe(path):
    return (root / path).read_text(encoding="utf8")


def observe(pid):
    return json.loads(
        subprocess.check_output([work / "probe-window", str(pid)], timeout=5)
    )


def cpu_speed_limit():
    try:
        output = subprocess.run(
            ["/usr/bin/pmset", "-g", "therm"],
            capture_output=True, text=True, timeout=3,
        ).stdout
    except (OSError, subprocess.TimeoutExpired):
        return None
    return speed_limit(output)


def trial(tag, program, app, pressure):
    path = here / (tag + ".json")
    assert not path.exists()
    before = cpu_speed_limit()
    with desktop.launch(program, app, "/list/", True) as (shell, x):
        x.update(tag=tag, pressure=pressure)
        pid = shell.proc.pid
        subprocess.run([work / "activate", str(pid)], check=True, timeout=5)
        x["before"] = observe(pid)
        x["warm_witness"] = shell.query(probe("witness.js"))
        time.sleep(4)
        x["after_idle"] = shell.query(probe("read.js"))
        x["ready"] = observe(pid)
        x["scroll_witness"] = shell.query(probe("witness.js"))
        samples = [memory(shell.proc)]
        stop = threading.Event()
        thread = threading.Thread(target=watch, args=(shell.proc, stop, samples))
        thread.start()
        observer = subprocess.Popen(
            [work / "active", str(pid)], stdin=subprocess.PIPE, stdout=subprocess.PIPE
        )
        first = json.loads(observer.stdout.readline())
        try:
            if pressure:
                burst = probe("fixed.js")
                assert burst.count("64") == 2
                x["burst_mib"] = int(tag.split("-")[1])
                assert shell.query(burst.replace("64", str(x["burst_mib"]))) is True
            x.update(paired.paced_scroll(shell, 660))
            read = probe("read-fixed.js" if pressure else "read.js")
            x["on_stop"] = shell.query(read)
            x["after"] = observe(pid)
            time.sleep(7)
            x["rested"] = shell.query(read)
            x["idle"] = observe(pid)
            x["end_state"] = shell.query(
                "[scrollY,document.getElementById('rows').children.length]"
            )
            (here / (tag + ".jsonl.gz")).write_bytes(
                gzip.compress(shell.log.read_bytes())
            )
            x["document"] = next(
                json.loads(line)["at"]
                for line in shell.log.read_text().splitlines()
                if '"mark":"document here"' in line
            )
        finally:
            more, _ = observer.communicate(b"stop\n", timeout=5)
            assert observer.returncode == 0
            stop.set()
            thread.join()
        x["activity"] = [first] + [json.loads(r) for r in more.splitlines()]
        x["time_ms_rss_B_footprint_B"] = samples + [memory(shell.proc)]
    x["cpu_speed_limit"] = {"before": before, "after": cpu_speed_limit()}
    path.write_text(json.dumps(x, separators=(",", ":")) + "\n")
    print(
        tag,
        x["end_state"],
        x["after_idle"],
        x["on_stop"],
        x["rested"],
        "max",
        max(x["frame_intervals_ms"]),
        "skipped",
        x["skipped_slots"],
        flush=True,
    )


with tempfile.TemporaryDirectory() as tmp:
    cand = kit / "core-darwin-x64/bin"
    app, fixture = desktop.build(
        Path(tmp), cand / "krate", cand / "krate-shell-native", kit / "packages"
    )
    for name in sys.argv[2:]:
        role, n, _ = name.split("-")
        path = cand if role == "candidate" else kit / "alpha/bin"
        trial(name, path / "krate-shell-native", app, n != "0")
