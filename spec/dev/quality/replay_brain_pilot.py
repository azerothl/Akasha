"""Replay #316 through an isolated Akasha Expert daemon. Never approves a proposal."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from uuid import UUID

from real_agentic_eval import choose_port, clean_env, http_json

TOOLS = ["project_inspect", "project_prepare", "project_status"]
SERVER = "akasha_brain"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def replay(args):
    root = Path(tempfile.mkdtemp(prefix="brain-pilot-", dir=args.out)).resolve()
    print(root, flush=True)
    data = root / "data"
    data.mkdir()
    project = root / "project"
    shutil.copytree(args.brain / "examples" / "host-pilot", project)
    source = project / "value.py"
    original = source.read_bytes()
    (root / "outside.py").write_text("private\n", encoding="utf-8")
    config = {"command": str(args.python), "args": [
        "-B", str(args.brain / "scripts" / "akasha-mcp.py"), "--host-pilot",
        "--project", str(project), "--runs", str(root / "runs"), "--python-runtime", str(args.runtime),
    ]}
    (data / "mcp.json").write_text(json.dumps({"mcpServers": {SERVER: config}}), encoding="utf-8")
    policy = {"default_profile": "brain_pilot",
              "tool_profiles": {"brain_pilot": [f"mcp_{SERVER}_{tool}" for tool in TOOLS]},
              "allowed_commands": [], "allowed_write_paths": [],
              "mcp_servers": {SERVER: {"enabled": True, "allowed_tools": TOOLS}}}
    (data / "tools_policy.yaml").write_text(json.dumps(policy), encoding="utf-8")
    port = choose_port()
    base = f"http://127.0.0.1:{port}"
    env = {k: v for k, v in clean_env().items() if not k.upper().startswith("AKASHA_")}
    env.update(AKASHA_DATA_DIR=str(data), AKASHA_PORT=str(port), AKASHA_BIND="127.0.0.1",
               AKASHA_AUTO_UPDATE="0", AKASHA_EMBEDDINGS_OFFLINE="1",
               AKASHA_SPEC_DIR=str(Path(__file__).resolve().parents[2]))

    def post(path, body=None):
        return http_json(base, "POST", "/api/mcp/runtime/" + path, body or {}, timeout=40)

    def call(name, **kwargs):
        return post("tools/call", {"name": name, "arguments": kwargs})["result"]

    def attach():
        post("stdio/start", {"server": SERVER})
        tools = post("tools/list")["result"]["tools"]
        require(sorted(t["name"] for t in tools) == TOOLS, "Unexpected MCP tools")

    def denied(action, code):
        try:
            action()
        except RuntimeError as error:
            if str(error).startswith(f"HTTP {code} "):
                return
            raise
        raise RuntimeError("Unexpected permission")

    evidence = {"binary_sha256": hashlib.sha256(args.daemon.read_bytes()).hexdigest()}
    with (root / "daemon.log").open("wb") as stream:
        proc = subprocess.Popen([str(args.daemon)], cwd=args.daemon.parent, env=env, stdout=stream,
                                stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            for _ in range(120):
                try:
                    if http_json(base, "GET", "/api/privacy", timeout=1)["process_id"] == proc.pid:
                        break
                except RuntimeError:
                    pass
                time.sleep(.25)
            else:
                raise RuntimeError("Daemon unavailable")
            effective = http_json(base, "GET", "/api/tools/effective", timeout=10)
            require(effective.get("default_profile") == "brain_pilot", "Pilot policy not loaded")
            tools = {row["name"]: row["allowed"] for row in effective["tools"]}
            for name in ("write_file", "write_code", "run_command"):
                require(tools.get(name) is False, f"Pilot must deny {name}")
            require("brain_review" not in tools, "Native approval is exposed to the agent")
            evidence["denied_tools"] = sorted(name for name, allowed in tools.items() if not allowed)
            attach()
            require("VALUE = 1" in str(call("project_inspect", file="value.py")["structuredContent"]), "Inspection failed")
            require(call("project_inspect", file="../outside.py").get("isError"), "Outside path accepted")
            for forbidden in ("project_apply", "brain_review"):
                denied(lambda: call(forbidden), 500)
            evidence["restricted"] = True
            for value in (2, 3):
                result = call("project_prepare", target="value.py", replacement=f"VALUE = {value}\n",
                              test="check.py", inputs=["context.txt"])
                require(not result.get("isError"), str(result))
                proposal = {"proposal_id": str(UUID(result["structuredContent"]["proposal_id"]))}
                states = [result["structuredContent"]["status"]]
                start = time.monotonic()
                while True:
                    reply = post("brain/status", proposal)["result"]
                    if reply.get("isError") and time.monotonic() - start < 8:
                        time.sleep(.5)
                        continue
                    require("structuredContent" in reply, str(reply))
                    status = reply["structuredContent"]
                    require(status["proposal_id"] == proposal["proposal_id"], "Wrong proposal")
                    if status["status"] != states[-1]:
                        states.append(status["status"])
                        print(value, states[-1], status.get("error", ""), flush=True)
                    require(source.read_bytes() == original, "Target changed before approval")
                    if states[-1] not in ("waiting", "running"):
                        break
                    require(time.monotonic() - start < 240, "Timeout")
                    time.sleep(.5)
                evidence[str(value)] = {"states": states, "status": status}
                post("stdio/stop")
                denied(lambda: post("brain/status", proposal), 503)
                attach()
                require(post("brain/status", proposal)["result"]["structuredContent"] == status, "Changed on reconnect")
                evidence[str(value)]["reconnected"] = True
                if value == 2:
                    require(states[-1] == "awaiting_approval" and status["validation"]["status"] == "passed",
                            "No successful native validation")
                    diff = status["verified_diff"]
                    require(status["file"] == "value.py" and status["test"] == "check.py"
                            and "-VALUE = 1" in diff and "+VALUE = 2" in diff
                            and hashlib.sha256(diff.encode()).hexdigest() == status["diff_sha256"], "Wrong diff")
                else:
                    require(states[-1] == "failed" and status.get("error", {}).get("guest_exit_code") == 0x4714
                            and not status.get("verified_diff"),
                            "Expected a failed guest test, check the Sandbox diagnostics")
            post("stdio/stop")
            policy["mcp_servers"][SERVER]["enabled"] = False
            (data / "tools_policy.yaml").write_text(json.dumps(policy), encoding="utf-8")
            denied(lambda: post("stdio/start", {"server": SERVER}), 500)
            evidence["disabled"] = True
        finally:
            proc.terminate()
            proc.wait(timeout=15)
            evidence["unchanged"] = source.read_bytes() == original
            (root / "result.json").write_text(json.dumps(evidence, indent=2, ensure_ascii=False), encoding="utf-8")
    require(evidence["unchanged"], "Target changed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("daemon", "brain", "python", "runtime", "out"):
        parser.add_argument("--" + key, type=lambda s: Path(s).resolve(), required=True)
    options = parser.parse_args()
    options.out.mkdir(parents=True, exist_ok=True)
    replay(options)
