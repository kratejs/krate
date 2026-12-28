import hashlib
import io
import os
from pathlib import Path
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile

import unpack


class RehearsalTest(unittest.TestCase):
    def setUp(self):
        self.pin = {
            "id": 12,
            "head_sha": "a" * 40,
            "head_branch": "qa/candidate",
            "run_attempt": 2,
            "version": "0.0.0-dry.27",
        }
        self.run = {
            **self.pin,
            "path": ".github/workflows/release.yml",
            "event": "workflow_dispatch",
            "status": "completed",
            "conclusion": "success",
            "html_url": "https://github.com/kratejs/krate/actions/runs/12",
            "repository": {"full_name": "kratejs/krate", "id": 27},
            "head_repository": {"full_name": "kratejs/krate", "id": 27},
        }
        self.artifacts = [{
            "id": i,
            "name": artifact,
            "digest": "sha256:" + "b" * 64,
            "size_in_bytes": 100,
            "expired": False,
            "workflow_run": {
                "id": 12, "repository_id": 27, "head_repository_id": 27,
                "head_branch": self.run["head_branch"], "head_sha": self.run["head_sha"],
            },
        } for i, artifact in enumerate(unpack.PLATFORMS, 1)]

    def test_run_must_match_the_pinned_release_dispatch(self):
        self.assertEqual(unpack.verify_run(self.run, self.pin, "candidate")["run_attempt"], 2)
        for key, value in {
            "id": 13, "head_sha": "b" * 40, "head_branch": "main", "run_attempt": 1,
            "conclusion": "failure", "status": "in_progress", "event": "push",
            "path": ".github/workflows/native-paired.yml",
            "head_repository": {"full_name": "fork/krate"},
        }.items():
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, "wrong candidate"):
                unpack.verify_run({**self.run, key: value}, self.pin, "candidate")

    def test_artifacts_from_a_different_run_or_a_missing_artifact_fail(self):
        def verify(items):
            return unpack.verify_artifacts({"total_count": len(items), "artifacts": items},
                                           self.run, "candidate")
        self.assertEqual(verify(self.artifacts).keys(), unpack.PLATFORMS.keys())
        wrong = {**self.artifacts[0], "workflow_run": {**self.artifacts[0]["workflow_run"], "id": 13}}
        with self.assertRaisesRegex(ValueError, "wrong artifact run"):
            verify([wrong, *self.artifacts[1:]])
        with self.assertRaisesRegex(ValueError, "missing or expired"):
            verify([{**self.artifacts[0], "expired": True}, *self.artifacts[1:]])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            verify([self.artifacts[0], *self.artifacts])

    def test_publish_and_tag_steps_must_be_skipped(self):
        job = {"name": "Check the packages (dry run)", "conclusion": "success",
               "steps": [{"name": name, "conclusion": "skipped"} for name in unpack.PUBLISH_STEPS]}
        self.assertEqual(unpack.verify_publication({"jobs": [job]}),
                         dict.fromkeys(unpack.PUBLISH_STEPS, "skipped"))
        job["steps"][0]["conclusion"] = "success"
        with self.assertRaisesRegex(ValueError, "publication"):
            unpack.verify_publication({"jobs": [job]})

    def test_per_package_release_needs_all_seven_packages_and_no_publication(self):
        items = [{**self.artifacts[0], "name": name, "id": i}
                 for i, name in enumerate(unpack.PACKAGE_ARTIFACTS, 1)]
        def verify(rows):
            return unpack.verify_artifacts({"total_count": len(rows), "artifacts": rows}, self.run, "candidate")
        self.assertEqual(set(verify(items)), {"platform-macos", "platform-core-linux-x64",
                         "platform-core-linux-x64-musl", "platform-core-linux-arm64",
                         "platform-core-win32-x64", "platform-core-win32-arm64"})
        with self.assertRaises(ValueError):
            verify(items[:-1])
        with self.assertRaises(ValueError):
            verify(items + [self.artifacts[0]])
        steps = [{"name": name, "conclusion": "skipped"} for name in
                 ("Publish to npm", "Wait until npm serves them", "Tag the release")]
        job = {"name": "Publish", "conclusion": "success", "steps": steps}
        with self.assertRaises(ValueError):
            unpack.verify_publication({"jobs": [job]})
        steps.append({"name": "Check the platform packages", "conclusion": "success"})
        self.assertEqual(len(unpack.verify_publication({"jobs": [job]})), 3)
        steps[0]["conclusion"] = "success"
        with self.assertRaisesRegex(ValueError, "publication"):
            unpack.verify_publication({"jobs": [job]})

    def test_all_four_runners_and_historical_filters(self):
        expected = [("ubuntu-24.04", "platform-linux-x64", "core-linux-x64"),
                    ("windows-latest", "platform-windows", "core-win32-x64"),
                    ("macos-26", "platform-macos", "core-darwin-arm64"),
                    ("macos-26-intel", "platform-macos", "core-darwin-x64")]
        for mode, prefix in (("paired", "pair"), ("reliability", "soak"),
                             ("install", "install"), ("pilot", "pilot"), ("sign", "sign")):
            wanted = expected[:2] if mode == "sign" else expected
            with self.subTest(mode=mode):
                matrix = unpack.matrix("qa/native-almost-rehearsal", mode)
                self.assertEqual([(m["runner"], m["artifact"], m["package"]) for m in matrix], wanted)
                for platform in ("linux", "windows", "macos"):
                    if mode == "sign" and platform == "macos":
                        continue
                    matrix = unpack.matrix(f"qa/native-{prefix}-{platform}", mode)
                    self.assertEqual([m["package"] for m in matrix],
                                     [p for _, name, p in wanted if name.endswith(platform)
                                      or platform == "linux" and name == "platform-linux-x64"])
        for os_name, arch, _, _, artifact, package in unpack.DESKTOPS:
            unpack.check_desktop(os_name, arch, artifact, package)
            with self.assertRaisesRegex(ValueError, "does not match"):
                unpack.check_desktop(os_name, "ARM64" if arch == "X64" else "X64", artifact, package)

    def test_signature_replay_can_only_schedule_the_two_signing_platforms(self):
        ref = "qa/native-sign-almost-2026122101"
        self.assertEqual(unpack.matrix(ref, "sign"), unpack.matrix("qa/native-almost-2026122101", "sign"))
        for mode in ("paired", "reliability", "install", "pilot"):
            with self.assertRaisesRegex(ValueError, "no .* desktop jobs"):
                unpack.matrix(ref, mode)
        with self.assertRaisesRegex(ValueError, "no sign desktop jobs"):
            unpack.matrix(ref + "-other", "sign")

    def test_zip_must_match_pin_and_contain_only_expected_transfers(self):
        with tempfile.TemporaryDirectory() as scratch:
            directory = Path(scratch)
            archive = directory / "transfer.zip"
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("core-linux-x64.tgz", b"transfer")
            pin = {"name": "platform-linux-x64", "digest": "sha256:" + "0" * 64}
            with self.assertRaisesRegex(ValueError, "wrong archive digest"):
                unpack.verified_zip(archive, pin, ["core-linux-x64"], directory)
            self.assertFalse((directory / "core-linux-x64.tgz").exists())
            pin["digest"] = "sha256:" + hashlib.sha256(archive.read_bytes()).hexdigest()
            with self.assertRaisesRegex(ValueError, "wrong archive members"):
                unpack.verified_zip(archive, pin, ["core-linux-arm64"], directory)
            unpack.verified_zip(archive, pin, ["core-linux-x64"], directory)
            self.assertEqual((directory / "core-linux-x64.tgz").read_bytes(), b"transfer")

    def test_manifest_must_match_package_version_and_architecture(self):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w") as archive:
            for part, content in {
                "package.json": b'{"name":"@krate/core-darwin-arm64","version":"0.0.0-dry.27","os":["darwin"],"cpu":["arm64"]}',
                "bin/krate": b"fixture",
                "bin/krate-shell-native": b"fixture",
            }.items():
                entry = tarfile.TarInfo("core-darwin-arm64/" + part)
                entry.size = len(content)
                entry.mode = 0o755 if part.startswith("bin/") else 0o644
                archive.addfile(entry, io.BytesIO(content))
        data.seek(0)
        with tarfile.open(fileobj=data) as archive:
            unpack.verify_candidate_tar(archive, "core-darwin-arm64", "0.0.0-dry.27")
            with self.assertRaisesRegex(ValueError, "wrong core-darwin-arm64 manifest"):
                unpack.verify_candidate_tar(archive, "core-darwin-arm64", "0.0.0-dry.26")

    def test_missing_evidence_foreign_repository_and_same_harness_sha_fail(self):
        with tempfile.TemporaryDirectory() as scratch:
            config = Path(scratch) / "manifest.json"
            with patch.object(unpack, "CONFIG", config), patch.dict(os.environ, {
                "GITHUB_REPOSITORY": "kratejs/krate", "GITHUB_SHA": self.pin["head_sha"],
            }):
                with self.assertRaisesRegex(ValueError, "missing"):
                    unpack.pin_from_config("candidate")
                unpack.write_json(config, {"candidate": {**self.pin,
                                  "artifacts": {a["name"]: a for a in self.artifacts}}})
                with self.assertRaisesRegex(ValueError, "separate SHAs"):
                    unpack.pin_from_config("candidate")
                with patch.dict(os.environ, {"GITHUB_REPOSITORY": "fork/krate"}):
                    with self.assertRaisesRegex(ValueError, "expected kratejs/krate"):
                        unpack.pin_from_config("candidate")


if __name__ == "__main__":
    unittest.main()
