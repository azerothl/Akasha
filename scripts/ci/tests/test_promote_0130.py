"""Synthetic fixtures only. No tokens, network, real tag or release needed."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from scripts.ci import promote_0130 as guard


SHA = "a" * 40
HASH = "d" * 64
RUN = dict(id=14, repository=dict(full_name=guard.REPO), head_repository=dict(full_name=guard.REPO),
           head_branch="main", head_sha=SHA, event="workflow_dispatch", status="completed",
           path=".github/workflows/release.yml", conclusion="success")
JOBS = [dict(name=name, conclusion="success") for name in (
    "verify-release-version", "package", "validate-release-archives (windows-latest, akasha-full-windows-x86_64.zip)",
    "validate-release-archives (ubuntu-latest, akasha-full-linux-x86_64.zip)",
    "validate-release-archives (macos-15-intel, akasha-full-macos-x86_64.zip)",
    "validate-release-archives (macos-latest, akasha-full-macos-aarch64.zip)")]
ART = dict(id=99, workflow_run=dict(id=14, head_sha=SHA), digest="sha256:" + HASH,
           expired=False, name="release-archives")


def archive_files():
    files = {f: b"synthetic release" for f in guard.PUBLIC}
    for target in guard.WINDOWS:
        components = []
        for group in ("akasha", "akasha-daemon", "akasha-tui", "resources"):
            name = f"akasha-component-{target}-{group}-0123456789abcdef.zip"
            files[name] = name.encode()
            url = f"https://github.com/{guard.APP}/releases/download/updates-v0.13.0/{name}"
            components.append(dict(name=group, url=url, size=len(files[name]),
                                   sha256=hashlib.sha256(files[name]).hexdigest()))
        files[f"akasha-update-{target}.json"] = json.dumps(dict(
            target=target, version="0.13.0", schema_version=1, components=components)).encode()
    return files


class PromotionTests(unittest.TestCase):
    def source(self, run=RUN, jobs=JOBS, artifacts=(ART,)):
        return guard.check_source(run, jobs, artifacts, 14, SHA, HASH)

    def test_exact_run(self):
        self.assertEqual(self.source(), 99)

    def test_foreign_stale_or_failed_run(self):
        for bad in (dict(id=13), dict(repository=dict(full_name="other/repo")),
                    dict(head_repository=dict(full_name="fork/fork")), dict(head_branch="dev"),
                    dict(head_sha="b" * 40), dict(path=".github/workflows/other.yml"),
                    dict(event="push"), dict(conclusion="cancelled"), dict(status="in_progress")):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                self.source(run=RUN | bad)

    def test_missing_first_boot_or_published_run(self):
        for index in range(len(JOBS)):
            with self.subTest(index=index), self.assertRaises(ValueError):
                self.source(jobs=JOBS[:index] + JOBS[index+1:])
        with self.assertRaises(ValueError):
            self.source(jobs=JOBS + [dict(name="release", conclusion="success")])

    def test_artifact_provenance(self):
        for artifacts in ([], [ART, ART], [ART | dict(expired=True)], [ART | dict(digest="sha256:" + "a"*64)],
                          [ART | dict(workflow_run=dict(id=15, head_sha=SHA))]):
            with self.subTest(artifacts=artifacts), self.assertRaises(ValueError):
                self.source(artifacts=artifacts)

    def unpack(self, files, override=None):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "qualified.zip")
            with zipfile.ZipFile(path, "w") as package:
                for name, payload in files.items():
                    package.writestr(name, payload)
            guard.unpack(path, override or hashlib.sha256(path.read_bytes()).hexdigest(), Path(temp, "out"))
            self.assertEqual({p.name: p.read_bytes() for p in Path(temp, "out").iterdir()}, files)

    def test_qualified_bytes_preserved(self):
        self.assertEqual(len(guard.PUBLIC), 14)
        self.unpack(archive_files())

    def test_actual_digest_not_only_metadata(self):
        with self.assertRaisesRegex(ValueError, "qualified SHA-256"):
            self.unpack(archive_files(), HASH)

    def test_missing_cuda_extra_or_unsafe_files(self):
        files = archive_files()
        for name in ("../escape", "/absolute", "ui/other", "akasha-component-extra.zip"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.unpack(files | {name: b"other"})
        del files["akasha-full-windows-x86_64-cuda.zip"]
        with self.assertRaises(ValueError):
            self.unpack(files)

    def test_bad_updater_component_or_url(self):
        files = archive_files()
        comp = next(n for n in files if n.startswith("akasha-component-"))
        with self.assertRaises(ValueError):
            self.unpack(files | {comp: b"x" * len(files[comp])})
        manifest = "akasha-update-windows-x86_64.json"
        with self.assertRaises(ValueError):
            self.unpack(files | {manifest: files[manifest].replace(b"github.com", b"elsewhere.invalid")})

    def test_draft_rejected_on_changed_or_missing_asset(self):
        with tempfile.TemporaryDirectory() as temp:
            f = Path(temp, "example.zip")
            f.write_bytes(b"fixture")
            asset = dict(name=f.name, state="uploaded", digest="sha256:" + guard.digest(f))
            guard.check_assets([asset], [f])
            for bad in ([], [asset, asset], [asset | dict(state="new")], [asset | dict(digest=HASH)]):
                with self.subTest(bad=bad), self.assertRaises(ValueError):
                    guard.check_assets(bad, [f])

    @patch.object(guard, "release")
    @patch.object(guard, "api")
    def test_head_moved_prevents_tag(self, api, release):
        api.return_value = {"object": {"sha": "b" * 40}}
        with self.assertRaisesRegex(ValueError, "main has moved"):
            guard.publish(SHA)
        api.assert_called_once_with("git/ref/heads/main")
        release.assert_not_called()

    @patch.object(guard, "release")
    @patch.object(guard, "api")
    def test_wrong_tag_never_publishes(self, api, release):
        api.side_effect = [{"object": {"sha": SHA}}, {}, {"object": {"sha": "b" * 40, "type": "commit"}}]
        with self.assertRaisesRegex(ValueError, "Wrong tag"):
            guard.publish(SHA)
        release.assert_not_called()


if __name__ == "__main__":
    unittest.main()
