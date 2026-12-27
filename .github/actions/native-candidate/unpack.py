"""Check the source run and unpack one desktop artifact with executable modes."""

import hashlib
import json
import os
from pathlib import Path
import sys
import tarfile


def unpack(role, artifact, package):
    env = os.environ
    if role == "candidate":
        workflow, event = "release", "workflow_dispatch"
        head = source = env["CANDIDATE_SHA"]
        version = env["CANDIDATE_VERSION"]
    elif role == "alpha":
        workflow, event = "native-alpha-samples", "push"
        head, source = env["ALPHA_WORKFLOW_SHA"], env["ALPHA_SHA"]
        version = "0.0.0-alpha.2026122601"
    else:
        raise ValueError(role)

    run = json.loads(Path(f"{role}-run.json").read_text(encoding="utf-8"))
    expected = {"id": int(env[role.upper() + "_RUN"]), "event": event, "head_sha": head,
                "path": f".github/workflows/{workflow}.yml"}
    for key, value in expected.items():
        if run[key] != value:
            raise ValueError(f"wrong {role} {key}: {run[key]} (expected {value})")

    archive = Path(role + "-archives") / (package + ".tgz")
    with archive.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    record = {**expected, "url": run["html_url"], "attempt": run["run_attempt"],
              "source_sha": source, "version": version, "artifact": artifact,
              "package": package, "tarball_sha256": digest}
    report = json.dumps(record, indent=2)
    print(report)
    Path(f"evidence/{role}.json").write_text(report + "\n", encoding="utf-8")

    root = Path(role)
    root.mkdir()
    with tarfile.open(archive) as tar:
        tar.extractall(root, filter="data")
    if role == "candidate":
        root = root / package
        manifest = json.loads((root / "package.json").read_text(encoding="utf-8"))
        if manifest["name"] != "@krate/" + package or manifest["version"] != version:
            raise ValueError("unexpected candidate package or version")
    else:
        if (root / "sha").read_text().strip() != source:
            raise ValueError("unexpected alpha commit")
        for name in ("core", "runtime", "app"):
            if json.loads((root / "packages" / name / "package.json").read_text(encoding="utf-8"))["version"] != version:
                raise ValueError(f"unexpected alpha {name} version")
    for program in ("krate", "krate-shell-native"):
        binary = root / "bin" / (program + (".exe" if sys.platform == "win32" else ""))
        if not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError(f"missing executable {binary}")


if __name__ == "__main__":
    unpack(*sys.argv[1:])
