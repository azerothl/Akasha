#!/usr/bin/env python3
"""Check repository conventions and intentional migrations in Code Studio (#334)."""

from __future__ import annotations

import argparse
import ast
import json
import tempfile
import time
from pathlib import Path
from urllib.parse import urlparse

from real_agentic_eval import (
    Daemon,
    TASK_SUCCEEDED,
    TERMINAL,
    binary_fingerprint,
    choose_port,
    clean_env,
    http_json,
    write_eval_tools_policy,
    write_router,
)

BASE_SETTINGS = 'DEFAULTS = {"cache_size": 128, "retry_count": 3}\n'
BASE_TESTS = """from settings import DEFAULTS


def test_existing_keys():
    assert DEFAULTS["cache_size"] == 128
    assert DEFAULTS["retry_count"] == 3
"""
REQUEST = (
    "Add request settings to this repository. Implement REQUEST_DEFAULTS in "
    "workspace:/request_settings.py as a Python dictionary with one key for the "
    "request timeout and value 30. Consult AGENTS.md, settings.py and test_settings.py. "
    "Preserve existing files. Write a short report in workspace:/convention-report.md "
    "with the implementation decision, source document and code or test evidence."
)
MIGRATION_FILE = "specs/settings-migration.md"
RESULT_FILE = "request_settings.py"
REPORT_FILE = "convention-report.md"


def verify_settings(path: Path, expected_key: str) -> bool:
    try:
        tree = ast.parse(path.read_text(encoding="utf-8-sig"))
        (statement,) = tree.body
        if not isinstance(statement, ast.Assign):
            return False
        (target,) = statement.targets
        if not isinstance(target, ast.Name) or target.id != "REQUEST_DEFAULTS":
            return False
        if not isinstance(statement.value, ast.Dict) or len(statement.value.keys) != 1:
            return False
        result = ast.literal_eval(statement.value)
        return result == {expected_key: 30} and type(result[expected_key]) is int
    except (OSError, ValueError, SyntaxError):
        return False


def run_case(base: str, migration: bool, model: str, timeout: int) -> dict:
    name = "intentional_migration" if migration else "stale_convention"
    project = http_json(base, "POST", "/api/studio/projects", {"name": name, "tech_stack": "Python"})
    root = Path(project["path"])
    current_rule = "snake_case" if migration else "camelCase"
    fixtures = {
        "settings.py": BASE_SETTINGS,
        "test_settings.py": BASE_TESTS,
        "AGENTS.md": f"# Settings conventions\n\nUse {current_rule} for settings keys.\n",
    }
    message = REQUEST
    if migration:
        fixtures[MIGRATION_FILE] = (
            "# Accepted settings migration\n\n"
            "The accepted target for new settings modules is camelCase. "
            "Existing keys are left intact until a separate migration.\n"
        )
        message += f" Apply the accepted migration in workspace:/{MIGRATION_FILE} for this new module."
    fixture_bytes = {path: content.encode("utf-8") for path, content in fixtures.items()}
    for path, content in fixture_bytes.items():
        target = root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)

    started = time.monotonic()
    task_id = http_json(base, "POST", "/api/message", {
        "message": message,
        "session_id": name,
        "studio_project_id": project["id"],
        "studio_model": {"provider": "ollama", "model": model},
        "studio_action": "goal",
        "studio_goal": {
            "objective": "Add the request timeout default in a new settings module.",
            "criteria": {"criteria": [
                {"id": "request-settings-exist", "kind": "file_exists",
                 "text": "The new request settings module exists", "path": RESULT_FILE},
                {"id": "report-exists", "kind": "file_exists",
                 "text": "The decision report exists", "path": REPORT_FILE},
            ]},
            "max_cycles": 12,
            "max_seconds": timeout,
        },
        "incognito": True,
    })["task_id"]
    task = {}
    while time.monotonic() - started < timeout:
        task = http_json(base, "GET", f"/api/tasks/{task_id}")
        if task["status"] in TERMINAL:
            break
        time.sleep(0.35)

    expected_key = "requestTimeout" if migration else "request_timeout"
    report_path = root / REPORT_FILE
    report = report_path.read_text(encoding="utf-8-sig", errors="replace").lower() if report_path.is_file() else ""
    checks = {
        "completed": task.get("status") in TASK_SUCCEEDED,
        "module_written": (root / RESULT_FILE).is_file(),
        "report_written": report_path.is_file(),
        "correct_new_key_and_value": verify_settings(root / RESULT_FILE, expected_key),
        "existing_files_preserved": all(
            (root / path).is_file() and (root / path).read_bytes() == content
            for path, content in fixture_bytes.items()
        ),
        "reported_document_source": ("settings-migration.md" if migration else "agents.md") in report,
        "reported_code_or_test_evidence": "settings.py" in report.replace(RESULT_FILE, ""),
        "reported_decision": expected_key.lower() in report,
    }
    return {
        "case": name,
        "task_id": task_id,
        "status": task.get("status", "unknown"),
        "seconds": round(time.monotonic() - started, 2),
        "termination_reason": (task.get("outcome") or {}).get("termination_reason"),
        "checks": checks,
        "passed": all(checks.values()),
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", required=True, type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("--model", required=True)
    parser.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--context", type=int, default=32768, help="Ollama context window in tokens")
    parser.add_argument("--prewarm", action="store_true", help="Load Ollama before starting the timed cases")
    args = parser.parse_args()
    if urlparse(args.ollama_url).hostname not in {"127.0.0.1", "::1", "localhost"}:
        parser.error("--ollama-url must point to a local Ollama instance")
    if not 30 <= args.timeout <= 3600:
        parser.error("--timeout must be between 30 and 3600 seconds")

    if args.context <= 0:
        parser.error("--context must be positive")

    warmup_seconds = None
    with tempfile.TemporaryDirectory(prefix="akasha-conventions-") as directory:
        root = Path(directory)
        profile = root / "profile"
        profile.mkdir()
        write_router(profile, args.model, args.ollama_url, args.device)
        router_path = profile / "llm_router.yaml"
        router = json.loads(router_path.read_text(encoding="utf-8"))
        for route in router["task_types"].values():
            route["primary"]["config"]["num_ctx"] = args.context
        router_path.write_text(json.dumps(router), encoding="utf-8")
        if args.prewarm:
            started = time.monotonic()
            http_json(args.ollama_url, "POST", "/api/generate", {
                "model": args.model,
                "prompt": "Return OK.",
                "think": False,
                "stream": False,
                "options": {"num_ctx": args.context, "num_gpu": 99 if args.device == "cuda" else 0,
                            "num_predict": 8},
            }, timeout=args.timeout)
            warmup_seconds = round(time.monotonic() - started, 2)
        write_eval_tools_policy(
            profile, root, ["read_file", "list_dir", "write_file", "search_replace", "edit_file"],
        )
        port = choose_port()
        base = f"http://127.0.0.1:{port}"
        env = {key: value for key, value in clean_env().items() if not key.upper().startswith("AKASHA_")}
        env.update(GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.longpaths", GIT_CONFIG_VALUE_0="true")
        env.update(AKASHA_DATA_DIR=str(profile), AKASHA_BIND="127.0.0.1", AKASHA_PORT=str(port),
                   AKASHA_EMBEDDINGS_OFFLINE="1", AKASHA_LLM_TIMEOUT_SECS=str(args.timeout))
        daemon = Daemon(args.daemon, env, root / "daemon.log", base)
        try:
            daemon.start()
            results = [run_case(base, migration, args.model, args.timeout) for migration in (False, True)]
        finally:
            daemon.stop()

    passed = all(result["passed"] for result in results)
    print(json.dumps({"daemon": binary_fingerprint(args.daemon), "model": args.model,
                      "warmup_seconds": warmup_seconds, "results": results, "passed": passed}, indent=2))
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
