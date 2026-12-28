import json
import os
import subprocess
import time
from html import escape
from pathlib import Path


def save(p, s):
    p = Path(p)
    temp = p.with_suffix(p.suffix + ".tmp")
    temp.write_text(s, encoding="utf8")
    os.replace(temp, p)


def render(data):
    rows = data["steps"]
    done = sum(s["state"] not in ("queued", "running") for s in rows)

    def row(s):
        return (
            '<section><span class="'
            + s["state"]
            + '">'
            + s["state"]
            + "</span><strong>"
            + escape(s["name"])
            + "</strong><small>"
            + escape(s.get("note", ""))
            + "</small></section>"
        )

    return (
        """<!doctype html><html lang=en><meta charset=utf-8><meta name=viewport content="width=device-width,initial-scale=1">"""
        + (
            '<meta http-equiv="refresh" content="4">'
            if data["state"] in ("running", "waiting")
            else ""
        )
        + """<title>Krate · Intel Mac</title>
<style>
body{background:#101b22;color:#f2f4f0;font:15px -apple-system,system-ui;margin:36px auto;padding:0 5%;max-width:720px}
header,small,footer{color:#adc2c9;line-height:1.55}h1{letter-spacing:-.04em;font-size:2rem;margin:.45em 0}
b,span{float:right}section{padding:12px 0;border-bottom:1px solid #28404e}
small{display:block;font-variant-numeric:tabular-nums;overflow-wrap:anywhere}
progress{width:100%;accent-color:#70e5be;height:12px;margin:16px 0}
span{font-size:12px;text-transform:uppercase;font-weight:600;letter-spacing:.05em;color:#90a6ad}
.running{color:#93c4ff}.passed{color:#70e5be}.failed,.stopped{color:#ff967d}.blocked,.measured{color:#ffcd79}
footer{font-size:13px;margin-top:22px} </style><header>KRATE &nbsp; / &nbsp; INTEL MAC <b>"""
        + str(done)
        + " / "
        + str(len(rows))
        + "</b></header><h1>"
        + escape(data["mode"] + " · " + data["state"])
        + "</h1><small>"
        + escape(data["detail"])
        + '</small><progress max="'
        + str(len(rows))
        + '" value="'
        + str(done)
        + '"></progress>'
        + "".join(map(row, rows))
        + "<footer>"
        + escape(
            data["updated"] + " · " + str(data["elapsed_s"]) + " s · " + data["id"]
        )
        + "<br>Measured rows report observations. Inspect pixel differences in the CSV files. This run does not certify a release.</footer></html>"
    )


class Progress:
    def __init__(self, dest, mode, steps, detail):
        self.dest = dest
        self.start = time.monotonic()
        self.last = -100
        self.data = {
            "id": dest.name,
            "mode": mode,
            "state": "running",
            "detail": detail,
            "steps": [{"name": s, "state": "queued"} for s in steps],
        }

    def update(self):
        now = time.monotonic()
        self.data.update(
            updated=time.strftime("%H:%M:%S %Z"), elapsed_s=int(now - self.start)
        )
        if now - self.last >= 60 and self.data["state"] == "running":
            self.last = now
            try:
                therm = subprocess.run(
                    ["/usr/bin/pmset", "-g", "therm"],
                    capture_output=True,
                    check=False,
                    text=True,
                    timeout=3,
                ).stdout.strip()
            except (OSError, subprocess.SubprocessError):
                therm = "unavailable"
            with (self.dest / "system.jsonl").open("a") as f:
                print(
                    json.dumps(
                        {"time": time.time(), "load": os.getloadavg(), "thermal": therm}
                    ),
                    file=f,
                )
        save(self.dest / "report.json", json.dumps(self.data, indent=2))
        save(self.dest / "Status.html", render(self.data))
