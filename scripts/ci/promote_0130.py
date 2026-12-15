"""One-off promotion of the tested Akasha 0.13.0 Actions archive, never a rebuild."""
import datetime
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import zipfile

REPO = "azerothl/Akasha"
APP = "azerothl/Akasha_app"
TAG = "v0.13.0"
BASE = "03e8c199307816d52bf7626296b756b40b8bb262"
PREVIOUS = "cd6a740ea6eb61588962eb9c8771e08cad3379b0"
WINDOWS = ("windows-x86_64", "windows-x86_64-cuda")
TARGETS = (*WINDOWS, "linux-x86_64", "macos-x86_64", "macos-aarch64")
PUBLIC = {f"akasha-{prefix}{target}.zip" for prefix in ("", "full-") for target in TARGETS}
PUBLIC |= {f"akasha-ui-{name}.zip" for name in ("windows", "linux", "macos-x86_64", "macos-aarch64")}
MANIFESTS = {f"akasha-update-{target}.json" for target in WINDOWS}
UPDATE = f"updates-{TAG}"
OUT = Path("release")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def api(path, repo=REPO, payload=None):
    cmd = ["gh", "api", f"repos/{repo}/{path}"]
    if payload is not None:
        cmd.extend(["--method", "POST", "--input", "-"])
    data = subprocess.check_output(cmd, input=json.dumps(payload).encode() if payload is not None else None)
    return json.loads(data) if data else None


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_source(run, jobs, artifacts, run_id, sha, expected):
    require(run["id"] == run_id and run["repository"]["full_name"] == REPO
            and run["head_repository"]["full_name"] == REPO and run["head_branch"] == "main"
            and run["head_sha"] == sha and run["path"] == ".github/workflows/release.yml"
            and run["event"] == "workflow_dispatch" and run["status"] == "completed"
            and run["conclusion"] == "success", "Not a successful main Release dispatch")
    passed = {job["name"] for job in jobs if job["conclusion"] == "success"}
    require({"verify-release-version", "package"} <= passed, "Incomplete package build")
    for target in TARGETS:
        if target != WINDOWS[1]:
            require(any(name.startswith("validate-release-archives (")
                        and name.endswith(f", akasha-full-{target}.zip)") for name in passed),
                    f"Missing successful first boot on {target}")
    require(not any(job["name"] in ("release", "deploy_site") and job["conclusion"] != "skipped"
                    for job in jobs), "Not a build-only run")
    matches = [a for a in artifacts if a["name"] == "release-archives"]
    require(len(matches) == 1, "Missing or ambiguous release-archives")
    artifact = matches[0]
    require(not artifact["expired"] and artifact["workflow_run"]["id"] == run_id
            and artifact["workflow_run"]["head_sha"] == sha and artifact["digest"] == "sha256:" + expected,
            "Unexpected or expired release artifact")
    return int(artifact["id"])


def unpack(archive, expected, out):
    require(digest(archive) == expected, "Downloaded ZIP differs from qualified SHA-256")
    out.mkdir()
    with zipfile.ZipFile(archive) as bundle:
        for item in bundle.infolist():
            name = item.filename
            require(name in PUBLIC | MANIFESTS or re.fullmatch(r"akasha-component-[\w.-]+\.zip", name, re.ASCII),
                    "Unexpected release file")
            require(not stat.S_ISLNK(item.external_attr >> 16) and 0 < item.file_size < 2**31,
                    "Invalid release file")
            with bundle.open(item) as source, (out / name).open("xb") as dest:
                shutil.copyfileobj(source, dest)
    wanted = PUBLIC | MANIFESTS
    for target in WINDOWS:
        manifest = json.loads((out / f"akasha-update-{target}.json").read_bytes())
        require(manifest["version"] == TAG[1:] and manifest["target"] == target
                and manifest["schema_version"] == 1, "Wrong update manifest")
        groups = set()
        for component in manifest["components"]:
            group = component["name"]
            name = component["url"].split("/")[-1]
            require(re.fullmatch(r"akasha-component-" + re.escape(target + "-" + group) + r"-[0-9a-f]{16}\.zip", name)
                    and component["url"] == f"https://github.com/{APP}/releases/download/{UPDATE}/{name}"
                    and name not in wanted and group not in groups
                    and (out / name).stat().st_size == component["size"]
                    and digest(out / name) == component["sha256"], "Invalid updater component")
            groups.add(group)
            wanted.add(name)
        require({"akasha", "akasha-daemon", "akasha-tui", "resources"} <= groups, "Incomplete runtime")
    require(wanted == {p.name for p in out.iterdir()}, "Missing platform ZIP or extra update component")


def current(sha):
    require(api("git/ref/heads/main")["object"]["sha"] == sha, "main has moved")


def verify(sha):
    run_id = os.environ["SOURCE_RUN_ID"]
    expected = os.environ["ARCHIVE_SHA256"].lower()
    require(re.fullmatch(r"[1-9][0-9]*", run_id) and re.fullmatch(r"[0-9a-f]{64}", expected),
            "Expected run ID and lowercase or uppercase SHA-256 hex")
    current(sha)
    require(api("commits/v0.12.1")["sha"] == PREVIOUS and
            api(f"compare/{BASE}...{sha}?per_page=1")["merge_base_commit"]["sha"] == BASE,
            "Unexpected release baseline")
    path = f"actions/runs/{run_id}"
    artifact_id = check_source(api(path), api(path + "/jobs?per_page=100")["jobs"],
                               api(path + "/artifacts?per_page=100")["artifacts"], int(run_id), sha, expected)
    archive = Path(os.environ["RUNNER_TEMP"]) / "qualified.zip"
    with archive.open("xb") as output:
        subprocess.run(["gh", "api", f"repos/{REPO}/actions/artifacts/{artifact_id}/zip"],
                       stdout=output, check=True)
    unpack(archive, expected, OUT)
    print(f"Verified run {run_id}, artifact {artifact_id}, sha256:{expected}, commit {sha}")


def release(repo, *args):
    subprocess.run(["gh", "release", *args, "--repo", repo], check=True)


def check_assets(assets, files):
    actual = {a["name"]: a["digest"] for a in assets if a["state"] == "uploaded"}
    require(len(actual) == len(files) == len(assets) and
            actual == {f.name: "sha256:" + digest(f) for f in files}, "Uploaded assets differ from qualified files")


def publish(sha):
    current(sha)
    # Create only: no force, replacement, deletion or reuse of an existing tag.
    api("git/refs", payload={"ref": f"refs/tags/{TAG}", "sha": sha})
    ref = api(f"git/ref/tags/{TAG}")["object"]
    require(ref["type"] == "commit" and ref["sha"] == sha, "Wrong tag target")
    files = sorted(OUT / name for name in PUBLIC)
    release(REPO, "create", TAG, "--draft", "--verify-tag", "--title", TAG,
            "--generate-notes", "--notes-start-tag", "v0.12.1", *files)
    draft = json.loads(subprocess.check_output(["gh", "release", "view", TAG, "--repo", REPO,
                                                "--json", "databaseId,isDraft,body"]))
    require(draft["isDraft"], "Expected a draft")
    check_assets(api(f"releases/{draft['databaseId']}/assets?per_page=100"), files)
    current(sha)
    require(api(f"git/ref/tags/{TAG}")["object"] == ref, "Tag has moved")
    release(REPO, "edit", TAG, "--draft=false", "--latest")
    Path(os.environ["RUNNER_TEMP"], "release-body.txt").write_text(draft["body"] or TAG, encoding="utf-8")


def feed():
    manifests = sorted(OUT / name for name in MANIFESTS)
    files = manifests + sorted(OUT.glob("akasha-component-*.zip"))
    release(APP, "create", UPDATE, "--prerelease", "--latest=false", "--title", f"Runtime components {TAG}",
            "--notes", "Windows runtime update components.", *files)
    check_assets(api(f"releases/tags/{UPDATE}", APP)["assets"], files)
    # Do not silently replace a versioned set of components; only this pointer is mutable.
    tags = subprocess.check_output(["gh", "release", "list", "--repo", APP, "--limit", "100",
                                    "--json", "tagName", "--jq", ".[].tagName"], text=True).splitlines()
    if "updates-stable" in tags:
        release(APP, "upload", "updates-stable", "--clobber", *manifests)
    else:
        release(APP, "create", "updates-stable", "--prerelease", "--latest=false",
                "--title", "Stable runtime update feed", "--notes", "Machine-readable update channel.", *manifests)
    check_assets([a for a in api("releases/tags/updates-stable", APP)["assets"] if a["name"] in MANIFESTS],
                 manifests)


def notify():
    url = f"https://github.com/{REPO}/releases/tag/{TAG}"
    body = Path(os.environ["RUNNER_TEMP"], "release-body.txt").read_text(encoding="utf-8")
    fields = dict(version=TAG, tag=TAG, release_url=url, repository=REPO, release_type="minor", title=TAG,
                  release_date=datetime.datetime.now(datetime.timezone.utc).date().isoformat(),
                  description=body, download_url=url, changelog=[])
    api("dispatches", APP, {"event_type": "new_release", "client_payload": fields})


if __name__ == "__main__":
    require(os.environ["GITHUB_REPOSITORY"] == REPO and os.environ["GITHUB_REF"] == "refs/heads/main"
            and os.environ["GITHUB_EVENT_NAME"] == "workflow_dispatch", "Manual promotion on main only")
    action = sys.argv[1]
    if action in ("verify", "publish"):
        commit = os.environ["GITHUB_SHA"]
        verify(commit)
        if action == "publish":
            publish(commit)
    elif action == "feed":
        feed()
    elif action == "notify":
        notify()
    else:
        raise ValueError("Unexpected promotion step")
