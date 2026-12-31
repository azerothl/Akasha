import hashlib
import importlib.util
import io
from pathlib import Path
import unittest
from unittest.mock import patch
import zipfile


SPEC = importlib.util.spec_from_file_location("portable", Path(__file__).resolve().parents[1] / "check_portable_updates.py")
portable = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(portable)


class PortableUpdateTests(unittest.TestCase):
    def test_sites_and_versions_must_agree(self):
        url = f"{portable.PUBLIC}/tag/v1.1.0"
        index = {"version": "v1.1.0", "download_url": url}
        release = {"tag_name": "v1.1.0", "html_url": url, "draft": False, "prerelease": False}
        self.assertEqual(portable.select_release(index, release, "1.1.0", "1.0.0"), "v1.1.0")
        for change in ({"prerelease": True}, {"draft": True}, {"tag_name": "v1.0.0"}, {"html_url": "https://example.test/"}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                portable.select_release(index, {**release, **change}, None, None)
        with self.assertRaises(ValueError):
            portable.select_release(index, release, None, "1.1.0")
        with self.assertRaises(ValueError):
            portable.select_release(index, release, "1.2.0", None)
        with self.assertRaises(ValueError):
            portable.stable("v1.1.0-beta.2")

    def test_untrusted_or_corrupted_asset_rejected_before_zip_read(self):
        name, tag, body = "akasha-full-linux-x86_64.zip", "v1.1.0", b"archive"
        asset = {"name": name, "browser_download_url": f"{portable.PUBLIC}/download/{tag}/{name}",
                 "state": "uploaded", "size": len(body), "digest": "sha256:" + hashlib.sha256(body).hexdigest()}
        with patch.object(portable, "fetch") as fetch:
            for change in ({"browser_download_url": "https://example.test/bad"}, {"digest": None}, {"size": 0}):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    portable.verify_asset({"assets": [{**asset, **change}]}, tag, "linux-x86_64")
            fetch.assert_not_called()
        for download in (body + b"x", body[:-1], b"changed"):
            with patch.object(portable, "fetch", return_value=io.BytesIO(download)), self.assertRaises(ValueError):
                portable.verify_asset({"assets": [asset]}, tag, "linux-x86_64")

    def test_linux_ui_must_be_x86_64(self):
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, "w") as package:
            for name in ("scripts/setup.sh", "scripts/install.sh", "akasha", "akasha-daemon", "akasha-tui",
                         "ui/appimage/Akasha.AppImage", "ui/appimage/Akasha.AppDir/AppRun",
                         "ui/appimage/Akasha.AppDir/AppRun.wrapped", "ui/appimage/Akasha.AppDir/usr/bin/akasha-ui"):
                item = zipfile.ZipInfo(name)
                item.external_attr = 0o100755 << 16
                machine = b"\xb7\x00" if name.endswith("/akasha-ui") else b"\x3e\x00"
                package.writestr(item, b"\x7fELF\x02\x01" + bytes(12) + machine)
        with self.assertRaisesRegex(ValueError, "Unexpected binary architecture.*akasha-ui"):
            portable.inspect_zip(archive, "linux-x86_64", "v1.1.0")
