"""Windows-only native update qualification. See spec/dev/releases/incremental_updates.md."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import ctypes
import functools
import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
from urllib.request import urlopen
import zipfile

import psutil
import package_updates

ROOT = Path(__file__).resolve().parents[2]


def wait_for(check, seconds=90):
    deadline = time.monotonic() + seconds
    last = None
    while time.monotonic() < deadline:
        try:
            result = check()
            if result:
                return result
        except (OSError, ValueError) as error:
            last = error
        time.sleep(0.25)
    raise TimeoutError(f"{check!r}: {last}")


def port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def read(url):
    with urlopen(url, timeout=3) as response:
        return json.load(response)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def package(folder, binaries, target, version, publish, ui=None):
    """Build full ZIPs from real clients, daemon, DLLs and release resources."""
    folder.mkdir()
    package_updates.marker(folder, target, version)
    files = {"akasha-install.json": folder / "akasha-install.json",
             "akasha.exe": binaries / "akasha.exe", "akasha-tui.exe": binaries / "akasha-tui.exe",
             "akasha-daemon.exe": binaries / ("daemon-cuda.exe" if target.endswith("-cuda") else "akasha-daemon.exe")}
    if target.endswith("-cuda"):
        cuda = Path(os.environ["CUDA_PATH"]) / "bin"
        for pattern in ("cudart64_*.dll", "cublas64_*.dll", "cublasLt64_*.dll"):
            dll = next(iter([*cuda.glob(pattern), *(cuda / "x64").glob(pattern)]))
            files[dll.name] = dll
    for name in ("INSTALL.cmd", "scripts/update.ps1", "scripts/install.ps1", "scripts/setup.ps1",
                 "spec/09_event_model.yaml", "spec/10_data_model.yaml", "spec/tools_policy.example.yaml",
                 "spec/voice_router.example.yaml", "spec/llm_router.example.yaml", "spec/embedded_models.json"):
        files[name] = ROOT / name
    for directory in ("spec/skills", "docs/user", "scripts/playwright-runner"):
        for path in (ROOT / directory).rglob("*"):
            if path.is_file() and "node_modules" not in path.parts:
                files[path.relative_to(ROOT).as_posix().removeprefix("scripts/")] = path
    files["docs/user_guide.md"] = ROOT / "docs/user_guide_final.md"
    full = folder / f"akasha-full-{target}.zip"
    with zipfile.ZipFile(full, "w", zipfile.ZIP_DEFLATED, compresslevel=1) as archive:
        for name, path in files.items():
            archive.write(path, name)
    if publish:
        shutil.copyfile(full, folder / f"akasha-{target}.zip")
    with zipfile.ZipFile(full, "a", zipfile.ZIP_DEFLATED, compresslevel=1) as archive:
        archive.write(ui or binaries / "akasha-ui.exe", "akasha-ui.exe")
    print("Packaged", full, version, full.stat().st_size, flush=True)
    return full


def stop_fixture(directory):
    # The global CLI stop command is deliberately avoided on a shared workstation.
    for name in ("akasha-ui.exe", "akasha.exe", "akasha-daemon.exe"):
        for process in psutil.process_iter(["exe", "name"]):
            if process.info["name"] != name or not process.info["exe"]:
                continue
            if Path(process.info["exe"]).resolve() != (directory / name).resolve():
                continue
            try:
                if name == "akasha-ui.exe":
                    user = ctypes.windll.user32

                    @ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
                    def close(hwnd, unused):
                        pid = ctypes.c_ulong()
                        user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                        if pid.value == process.pid and user.IsWindowVisible(hwnd):
                            user.PostMessageW(hwnd, 0x0010, 0, 0)
                        return True

                    user.EnumWindows(close, 0)
                else:
                    process.terminate()
                try:
                    process.wait(timeout=5)
                except psutil.TimeoutExpired:
                    # A hidden CI window may lack a visible HWND. Only this test's
                    # isolated, previously verified executable can be cleaned up.
                    process.terminate()
                    process.wait(timeout=10)
            except psutil.NoSuchProcess:
                pass


def qualify(args, work, output):
    install = work / "Akasha Test"
    data = work / "profile"
    cache = install / ".akasha-update"
    feed = work / "feed"
    data.mkdir()
    target = args.target
    old, new = args.versions
    requests = []

    class Handler(http.server.SimpleHTTPRequestHandler):
        def log_message(self, fmt, *values):
            print(fmt % values, flush=True)

        def do_GET(self):
            requests.append(self.path)
            if self.path == "/api/latest.json" and not self.server.online:
                self.send_error(503)
                return
            if args.interrupt and "-akasha-daemon-" in self.path and not self.server.interrupted:
                # Close mid-body despite the declared full Content-Length.
                with self.send_head() as source:
                    self.wfile.write(source.read(32768))
                    self.server.interrupted = self.path
                    self.close_connection = True
                return
            super().do_GET()

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=feed))
    server.online = False
    server.interrupted = None
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    origin = f"http://127.0.0.1:{server.server_port}"
    daemon_port, debug = port(), port()
    api = f"http://127.0.0.1:{daemon_port}/api"
    cdp = f"http://127.0.0.1:{debug}"
    env = {k: v for k, v in os.environ.items() if not k.startswith("AKASHA_")}
    env.update(AKASHA_PORT=str(daemon_port), AKASHA_DATA_DIR=str(data), AKASHA_PROFILE_BOOTSTRAP_DIR=str(data),
               AKASHA_APP_BASE_URL=origin, AKASHA_LOG="warn", WEBVIEW2_USER_DATA_FOLDER=str(work / "webview"),
               WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=f"--remote-debugging-port={debug}")

    def command(name, *arguments):
        return subprocess.check_output([install / name, *arguments], cwd=install, env=env,
                                       creationflags=subprocess.CREATE_NO_WINDOW, timeout=60, text=True)

    def launch(version):
        # A detached Windows supervisor can inherit the parent's output handle.
        # Do not keep a PIPE open while waiting for the short-lived CLI process.
        subprocess.run([install / "akasha.exe", "start"], cwd=install, env=env,
                       creationflags=subprocess.CREATE_NO_WINDOW, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, check=True, timeout=30)
        status = wait_for(lambda: read(api + "/status"))
        assert status["version"] == version and Path(status["data_dir"]).resolve() == data.resolve(), status
        assert Path(psutil.Process(status["pid"]).exe()).resolve() == install / "akasha-daemon.exe"
        ui = subprocess.Popen([install / "akasha-ui.exe"], cwd=install, env=env, creationflags=subprocess.CREATE_NO_WINDOW)
        return status["pid"], ui

    def observe(phase, version):
        wait_for(lambda: any("tauri.localhost" in p["url"] for p in read(cdp + "/json/list")), 45)
        subprocess.run(["node", ROOT / "apps/akasha-ui/e2e/native-update.cjs", cdp, phase, version, output],
                       timeout=80, check=True)

    def state():
        return json.loads((cache / "status.json").read_text(encoding="utf-8-sig"))

    try:
        full = package(work / "baseline", args.bins / "old", target, old, False)
        with zipfile.ZipFile(full) as archive:
            archive.extractall(install)
        full.unlink()
        details = json.loads(command("akasha-daemon.exe", "--consumer-build-info"))
        assert details["version"] == old and details["cuda"] == target.endswith("-cuda"), details
        originals = {p.name: sha(p) for p in install.glob("*.exe")}
        destination = package(feed, args.bins / "new", target, new, True,
                              args.bins / "old/akasha-ui.exe" if args.rollback else None)
        package_updates.build(feed, new, origin, targets=(target,), require_desktop=True, notes="Qualification locale Desktop")
        destination.unlink()
        (feed / f"akasha-{target}.zip").unlink()
        manifest_name = f"akasha-update-desktop-{target}.json"
        manifest = json.loads((feed / manifest_name).read_text())
        (feed / "api").mkdir()
        (feed / "api/latest.json").write_text(json.dumps({
            "version": new, "desktop_update_manifests": {target: f"{origin}/{manifest_name}"}
        }))
        thread.start()
        preserved = {}
        for file in ("akasha.env", "models/probe.gguf", "plugins/probe.txt", "documents/probe.txt"):
            path = data / file
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(b"# desktop update qualification\n")
            preserved[file] = sha(path)
        # One offline launch to set consent, then a cold start without any user action.
        first, _ = launch(old)
        wait_for(lambda: state()["state"] == "failed")
        assert read(api + "/status")["pid"] == first
        observe("manual-settings" if args.manual else "optin", old)
        prefs = json.loads((cache / "preferences.json").read_text())
        assert prefs["auto_install"] == prefs["auto_download"] == (not args.manual)
        stop_fixture(install)
        with sqlite3.connect(data / "akasha.db") as db:
            db.execute("CREATE TABLE update_probe(value TEXT)")
            db.execute("INSERT INTO update_probe VALUES ('preserved')")
        db.close()
        server.online = True
        requests.clear()
        before, client = launch(old)
        history = []
        if args.interrupt:
            wait_for(lambda: state()["state"] == "downloading")
            history.append(state()["state"])
            wait_for(lambda: server.interrupted and state()["state"] == "failed")
            failure = state()
            assert failure["remote_version"] == new and failure["error"], failure
            assert client.poll() is None and read(api + "/status")["pid"] == before
            assert {p.name: sha(p) for p in install.glob("*.exe")} == originals
            assert not (cache / "transaction.json").exists()
            history.append(failure["state"])
            print("Interrupted", failure, flush=True)
            observe("retry", old)

        def installed():
            status = state()
            if not history or history[-1] != status["state"]:
                history.append(status["state"])
                print("Status", status, flush=True)
            if status["state"] == "failed" and "applying" in history and args.rollback:
                assert "expected version" in status["error"], status
                return True
            if status["state"] == "failed" and len(history) > 1:
                raise RuntimeError(status)
            return status["state"] == "installed"

        with ThreadPoolExecutor(max_workers=1) as pool:
            observation = None if args.interrupt else pool.submit(observe, "manual" if args.manual else "offer", old)

            def progress():
                if observation and observation.done():
                    observation.result()
                return installed()

            wait_for(progress, seconds=180)
            if observation:
                observation.result()
        assert client.wait(timeout=10) == 0
        health = read(api + "/status")
        if args.rollback:
            assert health["pid"] != before and health["version"] == old
            assert not (cache / "transaction.json").exists()
            assert {p.name: sha(p) for p in install.glob("*.exe")} == originals
            assert json.loads((install / "akasha-install.json").read_text())["version"] == old
            observe("rollback", old)
            for file, digest in preserved.items():
                assert sha(data / file) == digest
            with sqlite3.connect(data / "akasha.db") as db:
                assert db.execute("SELECT value FROM update_probe").fetchone() == ("preserved",)
                assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
            db.close()
            receipt = dict(target=target, rejected=new, restored=old, daemon_pids=[before,health["pid"]],
                           files=originals, database="ok", preserved=list(preserved), states=history)
            (output / "receipt.json").write_text(json.dumps(receipt, indent=2))
            print(json.dumps(receipt, indent=2))
            return
        signal = json.loads((cache / "client-ready.json").read_text())
        assert health["pid"] != before and health["version"] == signal["version"] == new
        assert health["healthy"] and Path(health["data_dir"]).resolve() == data.resolve()
        assert signal["pid"] != client.pid
        for pid, binary in ((health["pid"], "akasha-daemon.exe"), (signal["pid"], "akasha-ui.exe")):
            assert Path(psutil.Process(pid).exe()).resolve() == install / binary
        observe("after", new)
        details = json.loads(command("akasha-daemon.exe", "--consumer-build-info"))
        assert details["version"] == new and details["cuda"] == target.endswith("-cuda"), details
        checked = 0
        for component in manifest["components"]:
            for file in component["files"]:
                assert sha(install / file["path"]) == file["sha256"], file
                checked += 1
        assert not any("cublas" in p or "cudart" in p for p in requests)
        assert any("akasha-ui-" in p for p in requests) and any("akasha-daemon-" in p for p in requests)
        if args.interrupt:
            assert requests.count(server.interrupted) == 2, requests
            for url in requests[:requests.index(server.interrupted)]:
                if url.endswith(".zip"):
                    assert requests.count(url) == 1, requests
        assert not (cache / "transaction.json").exists()
        for file, digest in preserved.items():
            assert sha(data / file) == digest
        with sqlite3.connect(data / "akasha.db") as db:
            assert db.execute("SELECT value FROM update_probe").fetchone() == ("preserved",)
            assert db.execute("PRAGMA integrity_check").fetchone() == ("ok",)
        db.close()
        cli = command("akasha.exe", "update", "check")
        assert "up_to_date" in cli and new in cli and "stable" in cli, cli
        assert read(api + "/update/status")["runtime_update"]["state"] == "up_to_date"
        receipt = dict(target=target, versions=[old, new], daemon_pids=[before, health["pid"]],
                       client_pids=[client.pid, signal["pid"]], cli=cli, requests=requests,
                       files_verified=checked, database="ok", preserved=list(preserved),
                       states=history, offline_start=True, automatic=not (args.manual or args.interrupt),
                       retried_asset=server.interrupted, build=details)
        (output / "receipt.json").write_text(json.dumps(receipt, indent=2))
        print(json.dumps(receipt, indent=2))
    finally:
        if (cache / "status.json").is_file():
            shutil.copyfile(cache / "status.json", output / "last-status.json")
        stop_fixture(install)
        if thread.is_alive():
            server.shutdown()
            thread.join()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=package_updates.VARIANTS, required=True)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--rollback", action="store_true", help="Ship the old UI in the new package and require rollback")
    modes.add_argument("--manual", action="store_true", help="Disable background download and confirm through the banner")
    modes.add_argument("--interrupt", action="store_true", help="Truncate a component once, then retry in Tauri")
    parser.add_argument("--bins", type=Path, required=True)
    parser.add_argument("--versions", nargs=2, required=True)
    parser.add_argument("--output", type=Path, required=True)
    opts = parser.parse_args()
    if os.name != "nt" or not __debug__:
        raise SystemExit("Requires Windows and Python assertions")
    opts.output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="akasha-369-", ignore_cleanup_errors=True) as temporary:
        qualify(opts, Path(temporary).resolve(), opts.output.resolve())
