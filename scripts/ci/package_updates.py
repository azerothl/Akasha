"""Publish Windows update components independently of the installation ZIPs."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import zipfile

PUBLIC_REPO = "https://github.com/azerothl/Akasha_app"
VARIANTS = ("windows-x86_64", "windows-x86_64-cuda")
NUMBER = r"(?:0|[1-9][0-9]*)"
PRERELEASE = rf"(?:{NUMBER}|[0-9A-Za-z-]*[A-Za-z-][0-9A-Za-z-]*)"


def version(value):
    if value == "workspace":
        cargo = (Path(__file__).resolve().parents[2] / "Cargo.toml").read_text(encoding="utf-8")
        value = re.search(r'\[workspace\.package\]\s*\nversion = "([^"]+)"', cargo).group(1)
    value = value.removeprefix("v")
    if not re.fullmatch(rf"{NUMBER}\.{NUMBER}\.{NUMBER}(?:-{PRERELEASE}(?:\.{PRERELEASE})*)?", value):
        raise ValueError("Updates require X.Y.Z or X.Y.Z-PRERELEASE")
    return value


def channel(release_version):
    return "preview" if "-" in release_version else "stable"


def install_metadata(target, release_version):
    # Legacy V1 helpers require a byte-identical manifest URL across upgrades.
    # The current helper selects the channel at runtime using the user's settings.
    base = f"{PUBLIC_REPO}/releases/download/updates-stable"
    return {
        "schema_version": 1, "target": target, "version": release_version,
        "channel": channel(release_version),
        "manifest_url": f"{base}/akasha-update-{target}.json",
        "desktop_manifest_url": f"{base}/akasha-update-desktop-{target}.json",
    }


def marker(directory, target, release_version):
    data = install_metadata(target, version(release_version))
    (Path(directory) / "akasha-install.json").write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def package_files(package):
    seen = set()
    for info in sorted(package.infolist(), key=lambda entry: entry.filename):
        if info.is_dir():
            continue
        name = info.filename
        path = PurePosixPath(name)
        if path.is_absolute() or ".." in path.parts or "\\" in name or ":" in name or str(path) != name:
            raise ValueError(f"Unsafe update path: {name}")
        if name.lower() in seen or (info.external_attr >> 16) & 0o170000 == 0o120000:
            raise ValueError(f"Duplicate or symlink update path: {name}")
        seen.add(name.lower())
        yield name, path


def desktop_payload(source, groups):
    with zipfile.ZipFile(source) as full:
        names = {name for name, _ in package_files(full)}
        if "akasha-ui.exe" not in names or not full.getinfo("akasha-ui.exe").file_size:
            raise ValueError(f"Missing desktop executable in {source.name}")
        # Combined installations must be built from the same runtime as the legacy feed.
        for files in groups.values():
            for name, payload in files:
                if name not in names or full.read(name) != payload:
                    raise ValueError(f"Runtime mismatch in {source.name}: {name}")
        return full.read("akasha-ui.exe")


def build(directory, release_version, asset_base=None, *, targets=VARIANTS, require_desktop=False, notes=""):
    directory = Path(directory)
    release_version = version(release_version)
    asset_base = asset_base or f"{PUBLIC_REPO}/releases/download/updates-v{release_version}"
    for target in targets:
        source = directory / f"akasha-{target}.zip"
        with zipfile.ZipFile(source) as package:
            try:
                metadata = json.loads(package.read("akasha-install.json"))
            except KeyError as error:
                raise ValueError(f"Incomplete update package: {target}") from error
            if metadata != install_metadata(target, release_version):
                raise ValueError(f"Update metadata does not match release {release_version}: {target}")
            groups = {}
            for name, path in package_files(package):
                if name in ("akasha.exe", "akasha-daemon.exe", "akasha-tui.exe"):
                    group = path.stem
                elif len(path.parts) == 1 and name.lower().endswith(".dll"):
                    if not target.endswith("-cuda") or not re.fullmatch(r"(?:cudart|cublas(?:Lt)?)64_[A-Za-z0-9_]+\.dll", name, re.I):
                        raise ValueError(f"Unexpected runtime DLL for {target}: {name}")
                    group = path.stem
                elif name in ("akasha-install.json", "scripts/update.ps1", "scripts/install.ps1", "scripts/setup.ps1") or path.parts[0] in ("docs", "spec", "playwright-runner"):
                    group = "resources"
                else:
                    continue
                groups.setdefault(group, []).append((name, package.read(name)))
            required = {"akasha", "akasha-daemon", "akasha-tui", "resources"}
            if not required.issubset(groups) or "scripts/update.ps1" not in package.namelist():
                raise ValueError(f"Incomplete update package: {target}")
            if target.endswith("-cuda"):
                dlls = {name.lower() for name in groups}
                if not any({"cublas64_" + suffix, "cublaslt64_" + suffix} <= dlls
                           for suffix in (name[9:] for name in dlls if name.startswith("cudart64_"))):
                    raise ValueError(f"Missing CUDA runtime or matching cuBLAS libraries: {target}")
            full = directory / f"akasha-full-{target}.zip"
            if full.is_file():
                groups["akasha-ui"] = [("akasha-ui.exe", desktop_payload(full, groups))]
            elif require_desktop:
                raise ValueError(f"Missing desktop package: {full.name}")
            components = []
            for group, files in sorted(groups.items()):
                # Content names allow reuse across versions and prevent asset-name collisions.
                inventory = [{"path": name, "size": len(payload), "sha256": hashlib.sha256(payload).hexdigest()}
                             for name, payload in files]
                identity = hashlib.sha256(json.dumps(inventory, sort_keys=True).encode()).hexdigest()
                asset_name = f"akasha-component-{target}-{group}-{identity[:16]}.zip"
                asset = directory / asset_name
                with zipfile.ZipFile(asset, "w", zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
                    for name, payload in files:
                        entry = zipfile.ZipInfo(name, date_time=(2020, 1, 1, 0, 0, 0))
                        entry.compress_type = zipfile.ZIP_DEFLATED
                        archive.writestr(entry, payload)
                components.append({"name": group, "url": f"{asset_base}/{asset_name}",
                                   "sha256": hashlib.sha256(asset.read_bytes()).hexdigest(),
                                   "size": asset.stat().st_size, "files": inventory})
            manifest = {"schema_version": 1, "target": target, "version": release_version,
                        "channel": channel(release_version), "notes": notes or f"Akasha v{release_version}"}
            # V1 clients reject any unrecognized path, including akasha-ui.exe.
            runtime = [part for part in components if part["name"] != "akasha-ui"]
            feeds = {f"akasha-update-{target}.json": runtime}
            if "akasha-ui" in groups:
                feeds[f"akasha-update-desktop-{target}.json"] = components
            for filename, parts in feeds.items():
                (directory / filename).write_text(
                    json.dumps({**manifest, "components": parts}, indent=2) + "\n", encoding="utf-8"
                )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    m = commands.add_parser("marker")
    m.add_argument("directory")
    m.add_argument("target", choices=VARIANTS)
    m.add_argument("version")
    b = commands.add_parser("build")
    b.add_argument("directory")
    b.add_argument("version")
    b.add_argument("--target", choices=VARIANTS)
    b.add_argument("--require-desktop", action="store_true")
    b.add_argument("--notes", default="")
    b.add_argument("--asset-base")
    args = parser.parse_args()
    if args.command == "marker":
        marker(args.directory, args.target, args.version)
    else:
        build(args.directory, args.version, args.asset_base, targets=(args.target,) if args.target else VARIANTS,
              require_desktop=args.require_desktop, notes=args.notes)
