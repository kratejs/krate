"""Stage the source scripts and fixtures in a private, prepared Intel kit."""

import argparse
import shutil
from pathlib import Path

here = Path(__file__).resolve().parent
repo = here.parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("kit", type=Path)
kit = parser.parse_args().kit.resolve()
if kit.is_relative_to(repo) or repo.is_relative_to(kit):
    parser.error("Choose a staging directory outside the repository")
for src in [
    here / name
    for name in (
        "run.py",
        "pressure.py",
        "pressure_report.py",
        "visuals.py",
        "status.py",
        "Run Intel Tests.command",
        "pressure",
    )
] + [
    repo / name
    for name in (
        "scripts/native-install.py",
        "scripts/native-reliability.py",
        "scripts/native-keyboard-note.mjs",
        "scripts/native-runtime.mjs",
        "scripts/platform-package.mjs",
        "scripts/native-pilot-health.mjs",
        "scripts/native-pilot-feed.mjs",
        "scripts/fixtures",
        "crates/krate-native-shell/tests/app.mjs",
        "crates/krate-native-shell/tools/bench",
        "crates/krate-doc/tools/boxdiff",
        "crates/krate-native/tests/it/data/webless",
    )
]:
    dst = kit / (src.name if src.parent == here else src.relative_to(repo))
    dst.parent.mkdir(parents=True, exist_ok=True)
    if src.is_dir():
        shutil.copytree(
            src,
            dst,
            dirs_exist_ok=True,
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc", ".DS_Store"),
        )
    else:
        shutil.copy2(src, dst)
