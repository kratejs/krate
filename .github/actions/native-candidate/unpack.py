"""Pin and verify the artifacts used by the native desktop rehearsals."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import zipfile

REPOSITORY = "kratejs/krate"
CONFIG = Path(".github/native-candidate.json")
PLATFORMS = {
    "platform-linux-x64": ["core-linux-x64"],
    "platform-linux-x64-musl": ["core-linux-x64-musl"],
    "platform-linux-arm64": ["core-linux-arm64"],
    "platform-macos": ["core-darwin-arm64", "core-darwin-x64"],
    "platform-windows": ["core-win32-x64", "core-win32-arm64"],
}
# Current releases upload Windows and Linux per package. The macOS
# coordinator still combines both architectures. Retain the original map
# for replaying a pinned rehearsal, without accepting mixed inventories.
PACKAGE_ARTIFACTS = {
    **{"platform-" + pkg: [pkg] for pkgs in PLATFORMS.values()
       for pkg in pkgs if not pkg.startswith("core-darwin-")},
    "platform-macos": PLATFORMS["platform-macos"],
}


def transfers(names):
    return PACKAGE_ARTIFACTS if any(n.startswith("platform-core-") for n in names) else PLATFORMS


DESKTOPS = (
    ("Linux", "X64", "linux", "ubuntu-24.04", "platform-linux-x64", "core-linux-x64"),
    ("Windows", "X64", "windows", "windows-latest", "platform-windows", "core-win32-x64"),
    ("macOS", "ARM64", "macos", "macos-26", "platform-macos", "core-darwin-arm64"),
    ("macOS", "X64", "macos", "macos-26-intel", "platform-macos", "core-darwin-x64"),
)
ALPHA = {
    "id": 52136265215,
    "head_branch": "qa/native-sprint-3-alpha",
    "head_sha": "01d92a02fd6c3089dcfe83b796bfa6b4eddc760e",
    "source_sha": "c0298889ac9ce9c6243bd1397d1a2e2db9137064",
    "version": "0.0.0-alpha.2026122601",
}
ALPHA_ARTIFACTS = {"alpha-" + pkg: [pkg] for _, _, _, _, _, pkg in DESKTOPS}
PUBLISH_STEPS = {
    "Publish platform packages",
    "Publish npm packages",
    "Tag Go module",
    "Tag native Go module",
    "Create GitHub Release",
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def matrix(ref, mode):
    sign_only = mode == "sign" and re.fullmatch(r"qa/native-sign-almost-[0-9]{10,14}", ref)
    if sign_only or (ref.startswith("qa/native-almost-") and len(ref) > len("qa/native-almost-")):
        selected = {"linux", "windows", "macos"}
    else:
        prefix = {"paired": "pair", "reliability": "soak", "install": "install",
                  "pilot": "pilot", "sign": "sign"}[mode]
        selected = {platform for platform in ("linux", "windows", "macos")
                    if ref == f"qa/native-{prefix}-{platform}"}
    if mode == "sign":
        selected &= {"linux", "windows"}
    result = [{"runner": runner, "artifact": artifact, "package": package}
              for _, _, platform, runner, artifact, package in DESKTOPS if platform in selected]
    require(result, f"no {mode} desktop jobs for {ref}")
    return result


def check_desktop(os_name, arch, artifact, package):
    require(any((os_name, arch, artifact, package) == (system, cpu, name, pkg)
                for system, cpu, _, _, name, pkg in DESKTOPS),
            f"{artifact}/{package} does not match {os_name}/{arch}")


def curl(path, destination=None):
    # curl drops Authorization when GitHub redirects to the signed blob URL.
    token = os.environ.get("GH_TOKEN")
    command = ["curl", "--fail", "--silent", "--show-error", "--location", "--retry", "3",
               "--connect-timeout", "20", "--max-time", "300", "--proto", "=https",
               "--proto-redir", "=https"]
    if token:
        command += ["--header", "@-"]
    if destination is not None:
        command += ["--output", str(destination)]
    command.append(f"https://api.github.com/repos/{REPOSITORY}/actions/{path}")
    return subprocess.run(command, input=f"Authorization: Bearer {token}\n".encode() if token else None,
                          stdout=subprocess.PIPE, check=True).stdout


def api(path):
    return json.loads(curl(path))


def validate_pin(pin, role):
    require(type(pin["id"]) is int and pin["id"] > 0, f"invalid {role} run ID")
    require(re.fullmatch(r"[0-9a-f]{40}", pin["head_sha"]), f"invalid {role} SHA")
    require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._/-]*", pin["head_branch"]),
            f"invalid {role} ref")
    if role == "alpha":
        require(all(pin[key] == value for key, value in ALPHA.items()), "wrong alpha baseline")
    else:
        require(re.fullmatch(r"0\.0\.0-dry\.(?:0|[1-9][0-9]*)", pin["version"]),
                "expected a 0.0.0-dry.<number> candidate version")
    if "run_attempt" in pin:
        require(type(pin["run_attempt"]) is int and pin["run_attempt"] > 0,
                f"invalid {role} run attempt")


def verify_run(run, pin, role):
    workflow, event = ("native-alpha-samples", "push") if role == "alpha" else ("release", "workflow_dispatch")
    expected = {"id": pin["id"], "event": event, "head_sha": pin["head_sha"],
                "head_branch": pin["head_branch"], "status": "completed", "conclusion": "success"}
    if "run_attempt" in pin:
        expected["run_attempt"] = pin["run_attempt"]
    for field, value in expected.items():
        require(run.get(field) == value, f"wrong {role} {field}: expected {value}, got {run.get(field)}")
    path = f".github/workflows/{workflow}.yml"
    require(run.get("path") in (path, path + "@" + pin["head_branch"]), f"wrong {role} workflow path")
    for key in ("repository", "head_repository"):
        require((run.get(key) or {}).get("full_name") == REPOSITORY, f"wrong {role} {key}")
    return {**expected, "path": run["path"], "html_url": run["html_url"],
            "run_attempt": run["run_attempt"]}


def verify_artifacts(data, run, role):
    live = [item["name"] for item in data["artifacts"] if not item["expired"]]
    expected = ALPHA_ARTIFACTS if role == "alpha" else transfers(live)
    prefix = "alpha-" if role == "alpha" else "platform-"
    checked = {}
    require(data["total_count"] == len(data["artifacts"]), "incomplete artifact inventory")
    for item in data["artifacts"]:
        name = item["name"]
        if not name.startswith(prefix) or item["expired"]:
            continue
        require(name in expected and name not in checked, f"unexpected or duplicate artifact {name}")
        require(type(item["id"]) is int and item["id"] > 0, f"invalid artifact ID for {name}")
        require(re.fullmatch(r"sha256:[0-9a-f]{64}", item.get("digest") or ""),
                f"missing GitHub digest for {name}")
        origin = item["workflow_run"]
        require(all(origin[k] == run[k] for k in ("id", "head_branch", "head_sha")),
                f"wrong artifact run for {name}")
        require(origin["repository_id"] == origin["head_repository_id"] == run["repository"]["id"],
                f"wrong artifact repository for {name}")
        checked[name] = {k: item[k] for k in ("id", "name", "digest", "size_in_bytes", "expired")}
    require(checked.keys() == expected.keys(),
            f"missing or expired {role} artifacts: {sorted(expected.keys() - checked.keys())}")
    return checked


def verify_publication(data):
    legacy = "Check the packages (dry run)"
    jobs = [j for j in data["jobs"] if j["name"] in (legacy, "Publish")]
    require(len(jobs) == 1 and jobs[0]["conclusion"] == "success", "dry-run package check did not pass")
    job = jobs[0]
    expected = PUBLISH_STEPS
    if job["name"] == "Publish":
        expected = {"Publish to npm", "Wait until npm serves them", "Tag the release"}
        require(any(s["name"] == "Check the platform packages" and s["conclusion"] == "success"
                    for s in job["steps"]), "platform package checks did not pass")
    selected = [s for s in job["steps"] if s["name"] in expected]
    steps = {s["name"]: s["conclusion"] for s in selected}
    require(len(selected) == len(expected) and steps == dict.fromkeys(expected, "skipped"),
            "publication steps were not all skipped")
    return steps


def observe(pin, role):
    validate_pin(pin, role)
    run_path = f"runs/{pin['id']}"
    run = api(run_path)
    source = verify_run(run, pin, role)
    artifacts = verify_artifacts(api(f"{run_path}/artifacts?per_page=100"), run, role)
    observed = {**pin, "run_attempt": source["run_attempt"], "artifacts": artifacts}
    if "artifacts" in pin:
        require(artifacts == pin["artifacts"], f"{role} artifact IDs or digests changed")
    if role == "candidate":
        source["publication_steps"] = verify_publication(
            api(f"{run_path}/attempts/{source['run_attempt']}/jobs?per_page=100"))
    return observed, source


def prepare(args):
    candidate, _ = observe({"id": args.run, "head_sha": args.sha,
                            "head_branch": args.ref, "version": args.version}, "candidate")
    config = {"candidate": candidate}
    if not args.skip_alpha:
        config["alpha"], _ = observe(ALPHA, "alpha")
    with args.output.open("x", encoding="utf-8") as output:
        output.write(json.dumps(config, indent=2, sort_keys=True) + "\n")


def pin_from_config(role):
    require(os.environ["GITHUB_REPOSITORY"] == REPOSITORY, "expected kratejs/krate rehearsal")
    require(CONFIG.is_file(), f"missing {CONFIG}; generate it with unpack.py prepare")
    config = json.loads(CONFIG.read_text(encoding="utf-8"))
    require(role in config, f"missing {role} evidence in {CONFIG}")
    pin = config[role]
    validate_pin(pin, role)
    names = ALPHA_ARTIFACTS if role == "alpha" else transfers(pin.get("artifacts", {}))
    require("run_attempt" in pin and set(pin.get("artifacts", {})) == names.keys(),
            f"missing verified {role} artifact inventory or attempt")
    if role == "candidate":
        require(pin["head_sha"] != os.environ["GITHUB_SHA"],
                "candidate source and test harness must have separate SHAs")
    return pin


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_candidate_tar(tar, package, version):
    member = tar.getmember(f"{package}/package.json")
    require(member.isfile(), f"{package} manifest is not a regular file")
    manifest = json.load(tar.extractfile(member))
    _, system, cpu, *_ = package.split("-")
    expected = {"name": "@krate/" + package, "version": version, "os": [system], "cpu": [cpu]}
    require(all(manifest.get(k) == v for k, v in expected.items()),
            f"wrong {package} manifest: expected {expected}")
    ext = ".exe" if system == "win32" else ""
    for program in ("krate", "krate-shell-native"):
        entry = tar.getmember(f"{package}/bin/{program}{ext}")
        require(entry.isfile() and entry.mode & 0o111, f"missing executable {entry.name}")


def verify_alpha_tar(tar, version):
    entries = {entry.name.removeprefix("./"): entry for entry in tar.getmembers()}
    def read(name):
        member = entries[name]
        require(member.isfile(), f"unexpected alpha {name}")
        return tar.extractfile(member)
    require(read("sha").read().decode().strip() == ALPHA["source_sha"], "wrong alpha source")
    for name in ("core", "runtime", "app"):
        require(json.load(read(f"packages/{name}/package.json"))["version"] == version,
                f"wrong alpha {name} version")
    ext = ".exe" if os.environ["RUNNER_OS"] == "Windows" else ""
    for program in ("krate", "krate-shell-native"):
        entry = entries[f"bin/{program}{ext}"]
        require(entry.isfile() and entry.mode & 0o111, f"missing executable {entry.name}")


def verified_zip(path, artifact, packages, output):
    digest = "sha256:" + sha256(path)
    require(digest == artifact["digest"], f"wrong archive digest for {artifact['name']}")
    with zipfile.ZipFile(path) as zipped:
        names = [p + ".tgz" for p in packages]
        require(sorted(zipped.namelist()) == sorted(names), f"wrong archive members for {artifact['name']}")
        for name in names:
            with zipped.open(name) as source, (output / name).open("xb") as dest:
                shutil.copyfileobj(source, dest)


def write_json(path, data):
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def fetch(args):
    role = "candidate" if args.role == "audit" else args.role
    pin, run = observe(pin_from_config(role), role)
    args.evidence.mkdir(parents=True, exist_ok=True)
    write_json(args.evidence / f"{role}-source-run.json", run)
    write_json(args.evidence / f"{role}-source-artifacts.json", list(pin["artifacts"].values()))
    record = {**run, "harness_sha": os.environ["GITHUB_SHA"],
              "source_sha": pin["source_sha"] if role == "alpha" else pin["head_sha"],
              "version": pin["version"], "transfers": []}
    if args.role == "audit":
        require(args.artifact is None and args.package is None, "audit must verify all platforms")
        selection = transfers(pin["artifacts"])
    else:
        artifact = PLATFORMS if role == "candidate" else ALPHA_ARTIFACTS
        require(args.artifact in artifact and args.package in artifact[args.artifact],
                "wrong artifact/package selection")
        platform_artifact = (args.artifact if role == "candidate" else
                             next(row[4] for row in DESKTOPS if row[5] == args.package))
        check_desktop(os.environ["RUNNER_OS"], os.environ["RUNNER_ARCH"], platform_artifact, args.package)
        # The matrix uses the same logical desktop labels for both layouts.
        available = transfers(pin["artifacts"]) if role == "candidate" else ALPHA_ARTIFACTS
        selection = {name: pkgs for name, pkgs in available.items() if args.package in pkgs}
        require(len(selection) == 1, "expected exactly one transfer for the package")
    args.output.mkdir()
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        for name, packages in selection.items():
            artifact = pin["artifacts"][name]
            archive = directory / f"{name}.zip"
            curl(f"artifacts/{artifact['id']}/zip", archive)
            verified_zip(archive, artifact, packages, directory)
            archive.unlink()
            for package in packages:
                transfer = directory / (package + ".tgz")
                with tarfile.open(transfer, "r:gz") as tar:
                    if role == "candidate":
                        verify_candidate_tar(tar, package, pin["version"])
                    else:
                        verify_alpha_tar(tar, pin["version"])
                    if args.package == package:
                        tar.extractall(args.output, filter="data")
                record["transfers"].append({"artifact": name, "artifact_id": artifact["id"],
                                            "artifact_digest": artifact["digest"], "package": package,
                                            "tarball_sha256": sha256(transfer)})
                if args.role == "audit":
                    shutil.move(transfer, args.output / transfer.name)
                else:
                    transfer.unlink()
    write_json(args.evidence / f"{role}.json", record)


def ci_outputs(args):
    pin = pin_from_config("candidate")
    outputs = {"CANDIDATE_SHA": pin["head_sha"], "CANDIDATE_VERSION": pin["version"]}
    if args.mode == "desktop" and args.destination == "GITHUB_OUTPUT":
        observe(pin, "candidate")
    if args.mode == "paired":
        pin_from_config("alpha")
    if args.mode in {"paired", "reliability", "install", "pilot", "sign"}:
        outputs["matrix"] = json.dumps(matrix(os.environ["GITHUB_REF_NAME"], args.mode))
    with Path(os.environ[args.destination]).open("a", encoding="utf-8") as output:
        for key, value in outputs.items():
            output.write(f"{key}={value}\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    preparation = commands.add_parser("prepare")
    preparation.set_defaults(command=prepare)
    preparation.add_argument("--run", required=True, type=int)
    preparation.add_argument("--sha", required=True)
    preparation.add_argument("--ref", required=True)
    preparation.add_argument("--version", required=True)
    preparation.add_argument("--output", type=Path, required=True)
    preparation.add_argument("--skip-alpha", action="store_true")
    download = commands.add_parser("fetch")
    download.set_defaults(command=fetch)
    download.add_argument("role", choices=("candidate", "alpha", "audit"))
    download.add_argument("--artifact")
    download.add_argument("--package")
    download.add_argument("--output", type=Path, required=True)
    download.add_argument("--evidence", type=Path, required=True)
    outputs = commands.add_parser("outputs")
    outputs.set_defaults(command=ci_outputs)
    outputs.add_argument("mode", choices=("paired", "reliability", "install", "pilot", "sign", "audit", "desktop"))
    outputs.add_argument("destination", choices=("GITHUB_ENV", "GITHUB_OUTPUT"))
    args = parser.parse_args()
    try:
        args.command(args)
    except (KeyError, OSError, tarfile.TarError, zipfile.BadZipFile, ValueError,
            subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
