"""Private extraction only. No system installation or registration."""

import hashlib
import io
import json
import os
from pathlib import Path
import platform
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile

WINDOWS = sys.platform == "win32"
MAC = sys.platform == "darwin"
FORMATS = ["zip"] if WINDOWS or MAC else ["tar.gz", "deb"]
APP = "org.krate.smokenote"
NOTE = "Café 🦀 install"
EVIDENCE = Path("evidence").resolve()


def check(ok, message):
    if not ok:
        raise ValueError(message)


def digest(file):
    return hashlib.sha256(file.read_bytes()).hexdigest()


def run(*args, log=None, **kwargs):
    p = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                       timeout=120, encoding="utf-8", errors="replace", **kwargs)
    if log:
        (EVIDENCE / log).write_text(p.stdout, encoding="utf-8")
    check(p.returncode == 0, f"{args[0]} exited {p.returncode}: {p.stdout[-1000:]}")
    return p.stdout.strip()


def environment(home):
    home.mkdir(mode=0o700)
    env = {k: v for k, v in os.environ.items() if not k.startswith("KRATE_")}
    for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "TMPDIR",
                "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME",
                "XDG_RUNTIME_DIR", "KRATE_CRASH_DIR"):
        env[key] = str(home)
    env["WEBVIEW2_USER_DATA_FOLDER"] = str(home / "WebView2")
    env["KRATE_RENDERER_TRACE"] = "1"
    return env


def fixture(root):
    project = root / "project"
    shutil.copytree("scripts/fixtures/installed-note", project)
    for name in ("core", "app", "runtime"):
        source = Path("release-src/packages") / name
        dest = project / "node_modules/@krate" / name
        shutil.copytree(source / "dist", dest / "dist")
        shutil.copyfile(source / "package.json", dest / "package.json")
    # Automate the fixture's save and quit in the disposable release. The
    # original page records the displayed value after the next animation frame.
    page = project / "src/pages/index.tsx"
    source = page.read_text(encoding="utf-8")
    load = "load().then(value => show(value, 'loaded'));"
    check(source.count(load) == source.count("errors,\n      }));") == 1, "fixture changed")
    page.write_text(source.replace(load, f"""load().then(async value => {{
      if (value) show(value, 'loaded');
      else show(await save('{NOTE}'), 'saved');
    }});""").replace("errors,\n      }));", "errors,\n      })).then(() => quit());"), encoding="utf-8")
    return project


def build(root, project, cli, renderer, record):
    out = root / renderer
    options = ["--window", "cpu"] if renderer == "native" else []
    if MAC:
        options.append("--sign")  # No identity in this environment. Verify ad hoc below.
    run(cli, "native", "build", ".", "--release", "--package", "--format", ",".join(FORMATS),
        "--renderer", renderer, "--out", out, *options, cwd=project,
        env=environment(root / f"build-{renderer}"), log=f"build-{renderer}.log")
    report = json.loads((out / "report.json").read_text(encoding="utf-8"))
    [target] = report["targets"]
    system = "windows" if WINDOWS else sys.platform
    arch = "arm64" if platform.machine() == "arm64" else "amd64"
    check(target["target"] == f"{system}/{arch}", "wrong target")
    check(report["layout"] == "executable" and report["appId"] == APP, "wrong release")
    record["binary"] = digest(out / target["binary"])
    for fmt in FORMATS:
        [archive] = out.rglob("*." + fmt)
        record[fmt] = dict(name=archive.name, sha256=digest(archive), bytes=archive.stat().st_size)
        if fmt == "deb":
            depends = run("dpkg-deb", "-f", archive, "Depends")
            record[fmt]["depends"] = depends
            check(("libwebkit2gtk-4.1-0" in depends) == (renderer == "webview"), "WebKitGTK dependency")
            check(run("dpkg-deb", "-f", archive, "Architecture") == "amd64", "wrong DEB architecture")
    return out


def extract(archive, fmt, install):
    install.mkdir()
    if MAC:
        run("ditto", "-x", "-k", archive, install)
        [bundle] = install.glob("*.app")
        run("codesign", "--verify", "--deep", "--strict", bundle)
        signature = run("codesign", "-dvv", bundle)
        check("Signature=adhoc" in signature and "Sealed Resources version=2" in signature, "expected ad hoc seal")
        [exe] = (bundle / "Contents/MacOS").iterdir()
    elif fmt == "zip":
        with zipfile.ZipFile(archive) as z:
            for member in z.infolist():
                path = Path(member.filename)
                check(not path.anchor and ".." not in path.parts and not stat.S_ISLNK(member.external_attr >> 16),
                      "unsafe ZIP entry")
            z.extractall(install)
        [exe] = install.rglob("*.exe")
    else:
        if fmt == "deb":
            payload = subprocess.check_output(["dpkg-deb", "--fsys-tarfile", archive], timeout=60)
            tar = tarfile.open(fileobj=io.BytesIO(payload))
        else:
            tar = tarfile.open(archive)
        with tar:
            tar.extractall(install, filter="data")
        [exe] = (install / "usr/bin" if fmt == "deb" else install).iterdir()
    check(exe.resolve().is_relative_to(install) and exe.is_file(), "invalid installed executable")
    return exe


def trial(root, fmt, initial, outputs, builds, launches):
    home = root / f"{fmt}-{initial}"
    env = environment(home)
    install = home / "installation"
    data = home / ("Library/Application Support" if MAC else "") / APP
    page, note = data / "page.json", data / "note.txt"
    check(not data.exists(), "expected a fresh app profile")
    other = "webview" if initial == "native" else "native"
    for phase, renderer in [("save", initial), ("reinstall", initial), ("recover", other)]:
        label = f"{fmt}-{initial}-{phase}"
        row = dict(phase=phase, renderer=renderer, log=label + ".log")
        launches.append(row)
        package = builds[renderer][fmt]
        [archive] = outputs[renderer].rglob(package["name"])
        check(digest(archive) == package["sha256"], "archive changed")
        exe = extract(archive, fmt, install)
        row["sha256"] = digest(exe)
        # The Mac bundle seal changes its program relative to the loose build.
        if MAC:
            row["signature"] = "deep strict verified, ad hoc, sealed resources v2"
            expected = package.setdefault("sealed_binary_sha256", row["sha256"])
        else:
            expected = builds[renderer]["binary"]
        check(row["sha256"] == expected, "installed bytes differ")
        row["version"] = run(exe, "--version", cwd=home, env=env)
        check(row["version"] == "Krate Smoke Note 1.0.0", "wrong app version")
        trace = run(exe, cwd=home, env=env, log=row["log"])
        backend = "renderer=native window=cpu" if renderer == "native" else "renderer=webview window=system"
        check(backend in trace, "wrong renderer trace")
        seen = json.loads(page.read_text(encoding="utf-8"))
        row.update({k: seen[k] for k in ("action", "agent", "displayed", "errors")})
        check(("KrateNative/" in seen["agent"]) == (renderer == "native"), "wrong user agent")
        check(seen["action"] == ("saved" if phase == "save" else "loaded"), "unexpected save or load")
        check(seen["displayed"] == NOTE and not seen["errors"], "page did not display saved note cleanly")
        page.unlink()
        shutil.rmtree(install)
        check(not install.exists() and note.read_bytes() == NOTE.encode(), "removal or note retention failed")
        row["removed"] = True


def dependencies():
    if MAC:
        return run("sw_vers")
    if not WINDOWS:
        return run("dpkg-query", "-W", "libc6", "libgcc-s1", "libfontconfig1", "libx11-6",
                   "libx11-xcb1", "libxcursor1", "libxi6", "libxkbcommon-x11-0", "libwebkit2gtk-4.1-0")
    import winreg
    key = r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
    for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        for view in (winreg.KEY_WOW64_32KEY, winreg.KEY_WOW64_64KEY):
            try:
                with winreg.OpenKey(hive, key, 0, winreg.KEY_READ | view) as entry:
                    version = winreg.QueryValueEx(entry, "pv")[0]
                    if version and version != "0.0.0.0":
                        return "Preinstalled WebView2 " + version
            except FileNotFoundError:
                pass
    raise RuntimeError("No preinstalled WebView2 registration")


def main():
    check(MAC or WINDOWS or (sys.platform == "linux" and os.getenv("KRATE_ON_DISPLAY") == "1"), "private desktop required")
    cli = Path(sys.argv[1]).resolve() / "bin" / ("krate.exe" if WINDOWS else "krate")
    report = dict(scope="Private extraction only. Mac ad hoc, others unsigned. No distribution qualification.",
                  os=platform.platform(), cli_sha256=digest(cli), builds={}, trials=[], failures=[])
    try:
        report["dependencies"] = dependencies()
        with tempfile.TemporaryDirectory(prefix="krate-install-", dir="/tmp" if MAC else None) as folder:
            root = Path(folder).resolve()
            project = fixture(root)
            outputs = {}
            for renderer in ("native", "webview"):
                record = report["builds"][renderer] = {}
                outputs[renderer] = build(root, project, cli, renderer, record)
            for fmt in FORMATS:
                for renderer in outputs:
                    trial_record = dict(format=fmt, initial=renderer, launches=[])
                    report["trials"].append(trial_record)
                    try:
                        trial(root, fmt, renderer, outputs, report["builds"], trial_record["launches"])
                        trial_record["passed"] = True
                    except Exception as error:
                        trial_record["passed"] = False
                        report["failures"].append(f"{fmt} {renderer}: {error}")
                    print(fmt, renderer, trial_record["passed"], flush=True)
    except Exception as error:
        report["failures"].append(str(error))
    finally:
        (EVIDENCE / "install.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    for failure in report["failures"]:
        print(failure, file=sys.stderr)
    return int(bool(report["failures"]))


if __name__ == "__main__":
    raise SystemExit(main())
