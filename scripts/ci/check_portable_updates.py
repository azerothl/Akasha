"""Verify the public stable Linux/macOS downloads without extracting or running them.

python scripts/ci/check_portable_updates.py --installed-version 0.13.0 --expected-version v0.13.2
"""
import argparse
import hashlib
import json
import plistlib
import re
import tempfile
from urllib.parse import urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener
import zipfile


SITE = "https://azerothl.github.io/Akasha_app/api/latest.json"
RELEASE = "https://api.github.com/repos/azerothl/Akasha_app/releases/latest"
PUBLIC = "https://github.com/azerothl/Akasha_app/releases"
TARGETS = ("linux-x86_64", "macos-x86_64", "macos-aarch64")


class AssetRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        parsed = urlsplit(newurl)
        if parsed.scheme != "https" or parsed.netloc not in {
            "release-assets.githubusercontent.com", "objects.githubusercontent.com"
        }:
            raise ValueError("Unexpected release redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(url):
    request = Request(url, headers={"User-Agent": "Akasha-Portable-Release-Check"})
    return build_opener(AssetRedirect).open(request, timeout=60)


def read_json(url):
    with fetch(url) as response:
        return json.loads(response.read(2 * 1024 * 1024))


def stable(version):
    if not re.fullmatch(r"v?(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", version):
        raise ValueError(f"Invalid stable version: {version}")
    return tuple(map(int, version.removeprefix("v").split(".")))


def select_release(index, release, expected, installed):
    tag = index["version"]
    version = stable(tag)
    if (release["draft"] or release["prerelease"] or release["tag_name"] != tag
            or index["download_url"] != f"{PUBLIC}/tag/{tag}" or release["html_url"] != index["download_url"]):
        raise ValueError("Public site and GitHub stable release disagree")
    if expected and version != stable(expected):
        raise ValueError(f"Expected {expected}, found {tag}")
    if installed and version <= stable(installed):
        raise ValueError(f"No newer stable release for {installed}")
    return tag


def inspect_zip(stream, target, tag):
    linux = target == "linux-x86_64"
    cpu = 0x0100000C if target == "macos-aarch64" else 0x01000007
    with zipfile.ZipFile(stream) as archive:
        names = archive.namelist()
        if len(set(names)) != len(names):
            raise ValueError("Duplicate archive entry")
        for script in ("scripts/install.sh", "scripts/setup.sh"):
            if not archive.getinfo(script).file_size:
                raise ValueError(f"Empty {script}")
        if linux:
            app = "ui/appimage/Akasha.AppDir"
            ui = f"{app}/usr/bin/akasha-ui"
            image, = [name for name in names if re.fullmatch(r"ui/appimage/[^/]+\.AppImage", name, re.I)]
            launchers = (image, f"{app}/AppRun", f"{app}/AppRun.wrapped", ui)
        else:
            app = "ui/macos/Akasha.app/Contents"
            ui = f"{app}/MacOS/akasha-ui"
            launchers = (ui,)
            bundle = plistlib.loads(archive.read(f"{app}/Info.plist"))
            if bundle["CFBundleShortVersionString"] != tag.removeprefix("v"):
                raise ValueError("macOS bundle version mismatch")
        for name in launchers:
            if not (archive.getinfo(name).external_attr >> 16) & 0o111:
                raise ValueError(f"Missing execute permission: {name}")
        for name in ("akasha", "akasha-daemon", "akasha-tui", ui):
            with archive.open(name) as binary:
                header = binary.read(20)
            if linux:
                correct = header.startswith(b"\x7fELF\x02\x01") and header[18:20] == b"\x3e\x00"
            else:
                correct = header.startswith(b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little"))
            if not correct:
                raise ValueError(f"Unexpected binary architecture for {target}: {name}")
        return ui


def verify_asset(release, tag, target):
    name = f"akasha-full-{target}.zip"
    asset, = [item for item in release["assets"] if item["name"] == name]
    url = f"{PUBLIC}/download/{tag}/{name}"
    if (asset["browser_download_url"] != url or asset["state"] != "uploaded"
            or not 0 < asset["size"] <= 1024 ** 3 or not re.fullmatch(r"sha256:[0-9a-f]{64}", asset["digest"] or "")):
        raise ValueError(f"Invalid GitHub asset metadata for {name}")
    digest, size = hashlib.sha256(), 0
    with tempfile.TemporaryFile() as stream:
        with fetch(url) as response:
            while block := response.read(1024 * 1024):
                size += len(block)
                if size > asset["size"]:
                    raise ValueError(f"Oversized download: {name}")
                digest.update(block)
                stream.write(block)
        if size != asset["size"] or f"sha256:{digest.hexdigest()}" != asset["digest"]:
            raise ValueError(f"Size or SHA-256 mismatch: {name}")
        ui = inspect_zip(stream, target, tag)
    return {"version": tag, "archive": name, "bytes": size, "sha256": digest.hexdigest(), "ui": ui}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--expected-version")
    parser.add_argument("--installed-version")
    parser.add_argument("--target", choices=TARGETS)
    args = parser.parse_args()
    index, release = read_json(SITE), read_json(RELEASE)
    tag = select_release(index, release, args.expected_version, args.installed_version)
    for target in ((args.target,) if args.target else TARGETS):
        print(json.dumps(verify_asset(release, tag, target)), flush=True)


if __name__ == "__main__":
    main()
