#!/usr/bin/env python3
"""Verify automatic tool-round extensions against a real, isolated Akasha daemon.

The local model fixture must see each file's contents before asking for the next.
By default, the task finishes after twelve reads. Use --explicit-limit to check
the configured stop at ten, --stale to replay the first read at the tenth round
or --check-cap to check the manual choice at thirty.
No personal profile, API key or external model is used.
"""
import argparse
import json
import sqlite3
import tempfile
import time
from contextlib import closing
from pathlib import Path

from chat_agent_audit import Provider, provider_server
from real_agentic_eval import ROOT, Daemon, choose_port, clean_env, http_json


class Reads(Provider):
    def __init__(self, root: Path, total: int, db: Path, stale: bool):
        super().__init__(root)
        self.case = "qa"
        self.count = 0
        self.total = total
        self.db = db
        self.events = {}
        self.stale = stale

    def snapshot(self):
        # TaskStore retains 64 events. Snapshot before each new tool proposal
        # so a long sequence cannot evict the earlier receipts from this audit.
        with closing(sqlite3.connect(f"{self.db.as_uri()}?mode=ro", uri=True)) as db:
            for task, seq, kind, payload in db.execute(
                "SELECT task_id, seq, event_type, payload_json FROM task_events "
                "WHERE event_type IN ('tool_invoked', 'chat_auto_tool_round_extension') ORDER BY seq"
            ):
                self.events[task, seq] = (kind, json.loads(payload or "{}"))

    def reply(self, body):
        if not any(t["function"]["name"] == "read_file" for t in body.get("tools", [])):
            return super().reply(body)
        self.snapshot()
        text = "\n".join(str(m.get("content")) for m in body["messages"])
        if self.count and f"SOURCE_{self.count:02}_OK" not in text:
            self.errors.append(f"missing result after read {self.count}")
        if self.count == self.total:
            return f"Documents vérifiés. SOURCE_{self.count:02}_OK", None
        self.count += 1
        index = 1 if self.stale and self.count == 10 else self.count
        path = self.root / f"{index}.txt"
        return "", {
            "id": f"read_{self.count}", "type": "function",
            "function": {"name": "read_file", "arguments": json.dumps({"path": str(path)})},
        }


def audit(binary: Path, root: Path, scenario: str):
    total = 31 if scenario == "cap" else 12
    data = root / "data"
    sources = root / "sources"
    data.mkdir()
    sources.mkdir()
    for i in range(1, total + 1):
        (sources / f"{i}.txt").write_text(f"SOURCE_{i:02}_OK", encoding="utf-8")
    provider = Reads(sources, total, data / "akasha.db", scenario == "stale")
    server = provider_server(provider)
    port = choose_port()
    base = f"http://127.0.0.1:{port}"
    env = {k: v for k, v in clean_env().items() if not k.upper().startswith("AKASHA_")}
    env.update(AKASHA_PORT=str(port), AKASHA_DATA_DIR=str(data), AKASHA_SPEC_DIR=str(ROOT / "spec"),
               AKASHA_EMBEDDINGS_OFFLINE="1", OPENAI_API_KEY="audit-local-only",
               NO_PROXY="localhost,127.0.0.1")
    if scenario == "explicit":
        env["AKASHA_MAX_TOOL_ROUNDS"] = "10"
    route = {"primary": {"provider": "openai", "model": "audit-model"}, "fallback": []}
    router = {
        "global": {"enable_fallback": False, "default_max_retries": 0, "default_timeout_secs": 30},
        "providers": {"openai": {"base_url": provider.base + "/v1"}},
        "task_types": {name: route for name in ("conversation", "system", "orchestrator", "utility", "search")},
    }
    policy = {
        "allowed_read_paths": [str(sources)], "allowed_write_paths": [], "allowed_commands": [],
        "allowed_web_domains": [], "web_search_enabled": False, "default_profile": "audit",
        "tool_profiles": {"audit": ["read_file"]},
    }
    (data / "llm_router.yaml").write_text(json.dumps(router), encoding="utf-8")
    (data / "tools_policy.yaml").write_text(json.dumps(policy), encoding="utf-8")
    daemon = Daemon(binary, env, root / "daemon.log", base)
    try:
        daemon.start()
        ack = http_json(base, "POST", "/api/message", {
            "message": f"Vérifie les {total} documents de test, dans l’ordre, et indique le dernier code obtenu.",
            "session_id": "chat-rounds", "composer_mode": "ask", "incognito": True,
            "remote_consents": [{
                "recipient": f"model:openai:{provider.base}/v1",
                "data_classes": ["message", "history", "memory", "documents", "tool_results"],
            }],
        })
        task_id = ack["task_id"]
        deadline = time.monotonic() + 120
        while True:
            task = http_json(base, "GET", f"/api/tasks/{task_id}")
            if task["status"] in {"completed", "failed", "cancelled", "interrupted", "waiting_user_input"}:
                break
            if time.monotonic() > deadline:
                raise TimeoutError("Isolated task did not reach a final status or a manual limit")
            time.sleep(0.15)
        provider.snapshot()
        events = [event for (owner, _), event in provider.events.items() if owner == task_id]
        extensions = [e["new_limit"] for k, e in events if k == "chat_auto_tool_round_extension"]
        reads = sum(1 for k, e in events if k == "tool_invoked" and e.get("tool") == "read_file" and e.get("success"))
        if scenario in {"explicit", "stale"}:
            expected = (10, [], "waiting_user_input")
        elif scenario == "cap":
            expected = (30, [20, 30], "waiting_user_input")
        else:
            expected = (12, [20], "completed")
        passed = not provider.errors and reads == provider.count and (reads, extensions, task["status"]) == expected
        if task["status"] == "waiting_user_input":
            question = http_json(base, "GET", f"/api/tasks/{task_id}/human-input")
            passed &= "Continuer (+10 tours)" in (question.get("choices") or [])
        if task["status"] == "completed":
            passed &= any("SOURCE_12_OK" in row.get("message", "") for row in task.get("progress", []))
        return {"passed": passed, "scenario": scenario, "requested": total, "status": task["status"], "reads": reads,
                "extensions": extensions, "fixture_errors": provider.errors}
    finally:
        daemon.stop()
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", required=True, type=Path)
    parser.set_defaults(scenario="distinct")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--explicit-limit", dest="scenario", action="store_const", const="explicit")
    modes.add_argument("--check-cap", dest="scenario", action="store_const", const="cap")
    modes.add_argument("--stale", dest="scenario", action="store_const", const="stale")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="akasha-rounds-") as directory:
        report = audit(args.daemon.resolve(), Path(directory), args.scenario)
    print(json.dumps(report))
    raise SystemExit(0 if report["passed"] else 1)
