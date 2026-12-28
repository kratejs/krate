import csv
import json
import shutil
import sys
import tempfile
from pathlib import Path


def table(p, rows):
    with p.open("w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=rows[0].keys())
        w.writeheader()
        w.writerows(rows)


def run(cmd, out, V, T, D, smoke, step):
    sys.path.insert(0, str(T / "modules"))
    import numpy as np
    from PIL import Image

    def roster(name):
        with (V / name).open() as f:
            return list(csv.DictReader(f))

    tiles = roster("tiles.csv")
    views = roster("views.csv")
    assert len(tiles) == 249 and len(views) == 600
    if smoke:
        views = [views[0], views[300]]
        pages = out / "pages.txt"
        pages.write_text((V / "pages.txt").read_text().splitlines()[0] + "\n")
    else:
        pages = V / "pages.txt"
    fonts = out / "fonts.txt"
    cmd(T / "node", D / "fontprobe.mjs", "--out", fonts, "dist", "matrix", cwd=V)
    summary = []
    tile_rows = []
    failed_requests = {}
    with tempfile.TemporaryDirectory(dir=out, prefix="captures-") as temp:
        p = Path(temp)
        for source, scheme, scale in [
            (pages, "light", 1),
            (pages, "dark", 1),
            (V / "grids.txt", "light", 1),
            (V / "grids.txt", "light", 2),
        ]:

            def tick(scheme=scheme, scale=scale):
                return f"{len(list(p.glob('*/*/result.json')))} / {len(views) + 14} renders · {scheme} {scale}×"

            cmd(
                T / "node",
                D / "run.mjs",
                "--bin",
                T / "krate-doc",
                "--out",
                p,
                "--list",
                source,
                "--scheme",
                scheme,
                "--scale",
                str(scale),
                "--png",
                "--force",
                "--fonts",
                fonts,
                timeout=3600,
                cwd=V,
                progress=tick,
            )
        keys = [("site", v["key"], 1) for v in views] + [
            ("matrix", key, scale)
            for key in sorted({t["key"] for t in tiles})
            for scale in [1, 2]
        ]
        assert len(set(keys)) == len(views) + 14
        for group, key, scale in keys:
            name = key + ("+2x" if scale == 2 else "")
            folder = p / group / name
            r = json.loads((folder / "result.json").read_bytes())
            if (
                r.get("error")
                or r["krate_missing"]
                or r["krate_blocked"]
                or r["png_truncated"]
                or r["pixels"].get("error")
            ):
                raise ValueError(
                    "Incomplete image · "
                    + name
                    + " "
                    + str(
                        r.get("error")
                        or r.get("pixels", {}).get("error")
                        or "resources"
                    )
                )
            with Image.open(folder / "c.png") as c, Image.open(folder / "k.png") as k:
                if c.size != k.size:
                    raise ValueError("Size mismatch " + name)
                delta = np.abs(
                    np.asarray(c.convert("RGBA"), dtype="int16")
                    - np.asarray(k.convert("RGBA"), dtype="int16")
                ).max(axis=2)

            def metrics(a):
                return {
                    "pixels": a.size,
                    "unequal": int(np.count_nonzero(a)),
                    "over16": int(np.count_nonzero(a > 16)),
                }

            browser = json.loads((folder / "c.json").read_bytes())
            if browser["failed_requests"]:
                failed_requests[name] = browser["failed_requests"]
            summary.append(
                dict(
                    group=group,
                    key=name,
                    scale=scale,
                    chromium=r["chromium_version"],
                    tree_same=r["tree"]["same"],
                    compared=r["compared"],
                    within_1=r["abs"]["1"],
                    browser_request_failures=len(browser["failed_requests"]),
                    blocked_script_preloads=len(browser.get("blocked_script_preloads", [])),
                    **metrics(delta),
                )
            )
            if group == "matrix":
                for t in tiles:
                    if t["key"] != key:
                        continue
                    x = int(t["x"]) * scale
                    y = int(t["y"]) * scale
                    patch = delta[y : y + 96 * scale, x : x + 160 * scale]
                    assert patch.size == 160 * 96 * scale**2
                    tile_rows.append(
                        dict(
                            tile=t["tile"],
                            name=t["name"],
                            scale=scale,
                            **metrics(patch),
                        )
                    )
        assert len(tile_rows) == 498
        table(out / "renders.csv", summary)
        table(out / "tiles.csv", tile_rows)
        for row in sorted(summary, key=lambda r: -r["over16"])[:4]:
            src = p / row["group"] / row["key"]
            dest = out / "examples" / row["key"]
            dest.mkdir(parents=True)
            for file in ("c.png", "k.png", "result.json"):
                shutil.copyfile(src / file, dest / file)
    exact = {
        scale: sum(r["scale"] == scale and r["unequal"] == 0 for r in tile_rows)
        for scale in (1, 2)
    }
    step["observations"] = {
        "exact_tiles": exact,
        "views": len(views),
        "tile_samples": len(tile_rows),
        "unequal": sum(r["unequal"] for r in summary),
        "over16": sum(r["over16"] for r in summary),
        "tree_mismatches": sum(not r["tree_same"] for r in summary),
        "browser_request_failures": sum(r["browser_request_failures"] for r in summary),
        "blocked_script_preloads": sum(r["blocked_script_preloads"] for r in summary),
    }
    failures = step["observations"]["browser_request_failures"]
    if failures:
        (out / "failed-requests.json").write_text(json.dumps(failed_requests, indent=2))
        raise ValueError(f"{failures} failed Chromium requests · inspect failed-requests.json")
    return (
        f"{len(views)} views · exact tiles {exact[1]}/249 at 1× and {exact[2]}/249 at 2× · "
        f"{sum(r['unequal'] > 0 for r in summary)}/{len(summary)} renders differ"
    )
