"""Check the agenda catalogue recorded by a local simulated Ollama provider."""

import argparse
import json
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from real_agentic_eval import Daemon, choose_port, clean_env, http_json, write_router

MODEL = "calendar-fixture"
TITLE = "Injected fixture appointment"
QUESTION = "Check my calendar between 1 March and 5 March 2026 and tell me the name of the appointment."
ICS = "\r\n".join((
    "BEGIN:VCALENDAR", "BEGIN:VEVENT", "UID:mock-agenda", f"SUMMARY:{TITLE}",
    "DTSTART:20260303T090000Z", "DTEND:20260303T100000Z", "END:VEVENT", "END:VCALENDAR", "",
))


class CalendarModel(BaseHTTPRequestHandler):
    requests = []

    def log_message(self, *_):
        pass

    def send_json(self, body):
        data = (json.dumps(body) + "\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        self.send_json({"models": [{"name": MODEL, "model": MODEL}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/api/show":
            self.send_json({"capabilities": ["completion", "tools"], "template": "{{ .Messages }}"})
            return
        text = json.dumps(body, ensure_ascii=False)
        advertised = "calendar_query <from_iso>" in text or "read_file, calendar_query" in text
        hint = "[Calendar hint]" in text
        unavailable = "[Calendar access]" in text
        self.requests.append((advertised, hint, unavailable))
        if "strict routing selector" in text:
            answer = json.dumps({"answer_mode": "direct", "task_type": "conversation", "reason": "single task"})
        elif unavailable:
            answer = "Calendar reading is unavailable for this task."
        elif TITLE in text:
            answer = f"The event is {TITLE}."
        elif hint:
            answer = "TOOL: calendar_query 2026-03-01T00:00:00Z 2026-03-05T00:00:00Z"
        else:
            answer = "conversation"
        self.send_json({
            "model": MODEL, "done": True, "done_reason": "stop",
            "message": {"role": "assistant", "content": answer}, "response": answer,
        })


def qualify(binary, model_base, mode, enabled, in_profile):
    permit = enabled and in_profile
    port = choose_port()
    base = f"http://127.0.0.1:{port}"
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        write_router(root, MODEL, model_base, "cpu")
        tools = ["read_file", "calendar_query"] if in_profile else ["read_file"]
        policy = {"calendar_read_enabled": enabled, "default_profile": "fixture",
                  "tool_profiles": {"fixture": tools}}
        (root / "tools_policy.yaml").write_text(json.dumps(policy), encoding="utf-8")
        env = {key: value for key, value in clean_env().items() if not key.upper().startswith("AKASHA_")}
        env.update(AKASHA_DATA_DIR=work, AKASHA_BIND="127.0.0.1", AKASHA_PORT=str(port),
                   AKASHA_EMBEDDINGS_OFFLINE="1", AKASHA_LLM_TIMEOUT_SECS="10")
        daemon = Daemon(binary, env, root / "daemon.log", base)
        try:
            daemon.start()
            assert http_json(base, "POST", "/api/calendar/ics", {"ics": ICS})["imported"] == 1
            CalendarModel.requests.clear()
            submission = http_json(base, "POST", "/api/message", {
                "message": QUESTION, "incognito": True, "composer_mode": mode,
            })
            endpoint = f'/api/tasks/{submission["task_id"]}'
            deadline = time.monotonic() + 25
            while True:
                task = http_json(base, "GET", endpoint)
                if task["status"] in {"completed", "failed", "waiting_user_input", "interrupted"}:
                    break
                assert time.monotonic() < deadline, task
                time.sleep(0.25)
            events = http_json(base, "GET", endpoint + "/events")["events"]
            calls = [e["payload"] for e in events if e["event_type"] == "tool_call_finished"
                     and (e.get("payload") or {}).get("tool") == "calendar_query"]
            response = (task.get("outcome") or {}).get("response") or ""
            observed = CalendarModel.requests
            assert task["status"] == "completed", task
            if permit:
                assert any(advertised and hint for advertised, hint, _ in observed), observed
                assert any(call.get("success") for call in calls), calls
                assert TITLE in response, response
            else:
                assert any(unavailable for _, _, unavailable in observed), observed
                assert not any(advertised or hint for advertised, hint, _ in observed), observed
                assert not calls, calls
                assert "unavailable" in response, response
            print(f"{mode}: read enabled={enabled}, in profile={in_profile}, accepted={permit}", flush=True)
        finally:
            daemon.stop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", required=True, type=lambda s: Path(s).resolve(strict=True))
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), CalendarModel) as model:
        threading.Thread(target=model.serve_forever, daemon=True).start()
        try:
            for enabled, in_profile in [(True, True), (True, False), (False, True)]:
                for mode in ["ask", "agent"]:
                    qualify(args.daemon, f"http://127.0.0.1:{model.server_port}", mode, enabled, in_profile)
        finally:
            model.shutdown()


if __name__ == "__main__":
    main()
