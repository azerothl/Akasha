import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location("package_updates", ROOT / "scripts/ci/package_updates.py")
updates = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(updates)


def package(directory, target, version="1.1.0"):
    updates.marker(directory, target, version)
    payloads = {
        "akasha.exe": b"unchanged CLI", "akasha-tui.exe": b"unchanged TUI",
        "akasha-daemon.exe": b"new daemon",
        "scripts/update.ps1": (ROOT / "scripts/update.ps1").read_bytes(),
        "spec/09_event_model.yaml": b"updated spec", "docs/user_guide.md": b"updated docs",
        "akasha-install.json": (directory / "akasha-install.json").read_bytes(),
    }
    if target.endswith("-cuda"):
        payloads["cudart64_12.dll"] = b"unchanged CUDA"
        payloads["cublas64_12.dll"] = b"unchanged cuBLAS"
        payloads["cublasLt64_12.dll"] = b"unchanged cuBLAS Lt"
    with zipfile.ZipFile(directory / f"akasha-{target}.zip", "w") as archive:
        for name, content in payloads.items():
            archive.writestr(name, content)
    return payloads


def full_package(directory, target, payloads):
    with zipfile.ZipFile(directory / f"akasha-full-{target}.zip", "w") as archive:
        for name, content in payloads.items():
            archive.writestr(name, content)


class PackageUpdateTests(unittest.TestCase):
    def test_separate_desktop_and_legacy_feeds_for_stable_and_preview(self):
        for version, channel in [("1.2.0", "stable"), ("1.2.0-beta.2", "preview"), ("1.2.0-rc.11", "preview")]:
            with self.subTest(version=version), tempfile.TemporaryDirectory() as temporary:
                directory = Path(temporary)
                notes = "Correction de l’interface\nNouveau moteur."
                ui = b"desktop executable from the Tauri build"
                for target in updates.VARIANTS:
                    files = package(directory, target, version)
                    full_package(directory, target, {**files, "akasha-ui.exe": ui})
                    marker = json.loads(files["akasha-install.json"])
                    self.assertEqual(marker["channel"], channel)
                    base = f"{updates.PUBLIC_REPO}/releases/download/updates-stable"
                    self.assertEqual(marker["manifest_url"], f"{base}/akasha-update-{target}.json")
                    self.assertEqual(marker["desktop_manifest_url"], f"{base}/akasha-update-desktop-{target}.json")
                updates.build(directory, f"v{version}", require_desktop=True, notes=notes)
                for target in updates.VARIANTS:
                    desktop = json.loads((directory / f"akasha-update-desktop-{target}.json").read_text())
                    legacy = json.loads((directory / f"akasha-update-{target}.json").read_text())
                    for manifest in (desktop, legacy):
                        self.assertEqual(manifest["version"], version)
                        self.assertEqual(manifest["channel"], channel)
                        self.assertEqual(manifest["notes"], notes)
                        self.assertEqual(manifest["schema_version"], 1)
                        self.assertEqual(manifest["target"], target)
                    runtime = [part for part in desktop["components"] if part["name"] != "akasha-ui"]
                    self.assertEqual(runtime, legacy["components"])
                    component, = [part for part in desktop["components"] if part["name"] == "akasha-ui"]
                    self.assertIn(f"/updates-v{version}/akasha-component-{target}-akasha-ui-", component["url"])
                    self.assertEqual(component["files"], [
                        {"path": "akasha-ui.exe", "size": len(ui), "sha256": hashlib.sha256(ui).hexdigest()}
                    ])
                    asset = directory / component["url"].rsplit("/", 1)[1]
                    self.assertEqual(component["sha256"], hashlib.sha256(asset.read_bytes()).hexdigest())
                    with zipfile.ZipFile(asset) as archive:
                        self.assertEqual(archive.namelist(), ["akasha-ui.exe"])
                        self.assertEqual(archive.read("akasha-ui.exe"), ui)

    def test_no_desktop_feed_for_partial_or_mismatched_archives(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            target = updates.VARIANTS[0]
            files = package(directory, target)
            updates.build(directory, "1.1.0", targets=(target,))
            self.assertFalse((directory / f"akasha-update-desktop-{target}.json").exists())
            with self.assertRaisesRegex(ValueError, "Missing desktop package"):
                updates.build(directory, "1.1.0", targets=(target,), require_desktop=True)
            for extra, error in [
                ({"ui/akasha-ui.exe": b"nested"}, "Missing desktop executable"),
                ({"akasha-ui.exe": b""}, "Missing desktop executable"),
                ({"akasha-ui.exe": b"UI", "akasha-daemon.exe": b"other"}, "Runtime mismatch"),
                ({"akasha-ui.exe": b"UI", "Akasha-UI.exe": b"other"}, "Duplicate"),
            ]:
                full_package(directory, target, {**files, **extra})
                with self.assertRaisesRegex(ValueError, error):
                    updates.build(directory, "1.1.0", targets=(target,), require_desktop=True)

    def test_rejects_malformed_release_identifiers(self):
        for value in ("01.1.0", "1.1.0-beta.01", "1.1.0-rc.", "1.1.0-rc..2", "1.1.0+build", "1.1.0-../"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                updates.version(value)

    def test_components_are_deterministic_and_all_bytes_are_verified(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            for target in updates.VARIANTS:
                package(directory, target)
            updates.build(directory, "v1.1.0")
            before = {p.name: p.read_bytes() for p in directory.glob("akasha-component-*.zip")}
            for target in updates.VARIANTS:
                manifest = json.loads((directory / f"akasha-update-{target}.json").read_text())
                self.assertEqual(manifest["target"], target)
                self.assertEqual(len(manifest["components"]), 7 if target.endswith("-cuda") else 4)
                for component in manifest["components"]:
                    asset = directory / component["url"].rsplit("/", 1)[1]
                    self.assertEqual(hashlib.sha256(asset.read_bytes()).hexdigest(), component["sha256"])
                    self.assertEqual(asset.stat().st_size, component["size"])
                    with zipfile.ZipFile(asset) as archive:
                        for file in component["files"]:
                            payload = archive.read(file["path"])
                            self.assertEqual(len(payload), file["size"])
                            self.assertEqual(hashlib.sha256(payload).hexdigest(), file["sha256"])
            updates.build(directory, "1.1.0")
            self.assertEqual(before, {p.name: p.read_bytes() for p in directory.glob("akasha-component-*.zip")})

    def test_rejects_unsafe_archive_paths(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            package(directory, updates.VARIANTS[0])
            with zipfile.ZipFile(directory / f"akasha-{updates.VARIANTS[0]}.zip", "a") as archive:
                archive.writestr("../outside.exe", b"invalid")
            with self.assertRaisesRegex(ValueError, "Unsafe"):
                updates.build(directory, "1.1.0")

    def test_rejects_cuda_payload_in_cpu_release(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            target = "windows-x86_64"
            package(directory, target)
            with zipfile.ZipFile(directory / f"akasha-{target}.zip", "a") as archive:
                archive.writestr("cudart64_12.dll", b"CUDA")
            with self.assertRaisesRegex(ValueError, "Unexpected runtime DLL"):
                updates.build(directory, "1.1.0", targets=(target,))

    def test_rejects_mismatched_cuda_libraries(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            target = "windows-x86_64-cuda"
            files = package(directory, target)
            files["cublas64_13.dll"] = files.pop("cublas64_12.dll")
            with zipfile.ZipFile(directory / f"akasha-{target}.zip", "w") as archive:
                for name, value in files.items():
                    archive.writestr(name, value)
            with self.assertRaisesRegex(ValueError, "cuBLAS"):
                updates.build(directory, "1.1.0", targets=(target,))

    def test_rejects_version_mismatch(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            package(directory, updates.VARIANTS[0])
            with self.assertRaisesRegex(ValueError, "does not match release"):
                updates.build(directory, "1.2.0")

    def test_rejects_case_collisions_and_incomplete_packages(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            package(directory, updates.VARIANTS[0])
            archive_path = directory / f"akasha-{updates.VARIANTS[0]}.zip"
            with zipfile.ZipFile(archive_path, "a") as archive:
                archive.writestr("AKASHA.EXE", b"collision")
            with self.assertRaisesRegex(ValueError, "Duplicate"):
                updates.build(directory, "1.1.0")
            with zipfile.ZipFile(archive_path, "w") as archive:
                archive.writestr("akasha.exe", b"incomplete")
            with self.assertRaisesRegex(ValueError, "Incomplete"):
                updates.build(directory, "1.1.0")

    @unittest.skipUnless(os.name == "nt", "Requires Windows PowerShell 5.1")
    def test_windows_prepare_confirmation_integrity_apply_and_rollback(self):
        with tempfile.TemporaryDirectory(prefix="akasha update ") as temporary:
            directory = Path(temporary)
            payloads = {}
            for target in updates.VARIANTS:
                payloads = package(directory, target)
            updates.build(directory, "1.1.0")
            install = directory / "installed"
            with zipfile.ZipFile(directory / "evil.zip", "w") as archive:
                archive.writestr("../outside.exe", b"escape")
            install.mkdir()
            for name, payload in payloads.items():
                destination = install / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                destination.write_bytes(payload)
            (install / "akasha-daemon.exe").write_bytes(b"old daemon")
            updates.marker(install, "windows-x86_64-cuda", "1.0.0")
            # Reproduce hosted Windows TEMP paths such as RUNNER~1. Preserve
            # the directory identity even when .NET expands its 8.3 spelling.
            import ctypes
            buffer = ctypes.create_unicode_buffer(32768)
            short_path = ctypes.windll.kernel32.GetShortPathNameW
            short_path.argtypes = [ctypes.c_wchar_p, ctypes.c_wchar_p, ctypes.c_uint32]
            short_path.restype = ctypes.c_uint32
            fixture = buffer.value if short_path(str(directory), buffer, len(buffer)) else str(directory)
            result = subprocess.run([
                "powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                str(ROOT / "scripts/ci/test_update.ps1"), "-Fixture", fixture,
            ], capture_output=True, text=True, timeout=120)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertIn("Windows updater regression checks passed", result.stdout)


if __name__ == "__main__":
    unittest.main()
