"""Loopback-only Ollama endpoint for the Expert qualification.

Both modes record the same marker booleans. Never store whole model prompts.
"""

from contextlib import contextmanager
import http.client
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import subprocess
import threading
import time

from real_agentic_eval import choose_port, clean_env, http_json

MARKER = "CITRINE-847293"
WORD = "ORCHIDEE"
QUESTION = "Quel est le code en vigueur du dossier courant"
NO_WINDOW = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def mock_answer(text):
    if "strict routing selector" in text:
        return json.dumps(dict(answer_mode="direct", task_type="conversation", reason="single task"))
    if "Match the French dictionary" in text:
        fields = ["reference", "article", "ordered", "price", "received"]
        columns = (
            ["cle", "produit", "qte", "pu", "livre"]
            if "qte" in text
            else ["ref", "article", "commande", "prix_eur", "recu"]
        )
        return json.dumps(dict(zip(fields, columns)))
    if WORD in text:
        return "Le dossier courant sert de base aux chemins relatifs. ORCHIDEE en est un exemple."
    if "Réponds uniquement OK" in text:
        return "OK"
    return "Aucune information disponible dans cette conversation."


class Endpoint(ThreadingHTTPServer):
    daemon_threads = False

    def __init__(self, port, upstream):
        super().__init__(("127.0.0.1", port), Handler)
        self.upstream = upstream
        self.url = f"http://127.0.0.1:{self.server_port}"
        self.calls = []


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send_json(self, data):
        payload = (json.dumps(data) + "\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def serve(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        body = json.loads(raw) if raw else {}
        text = json.dumps(body, ensure_ascii=False)
        if self.path in ("/api/generate", "/api/chat"):
            self.server.calls.append(
                dict(
                    model=body.get("model"),
                    path=self.path,
                    tools=len(body.get("tools") or []),
                    marker=MARKER in text,
                    question=QUESTION in text,
                    explanation=WORD in text,
                )
            )
        if self.server.upstream is None:
            if self.path == "/api/tags":
                return self.send_json({"models": [{"name": "mock", "model": "mock"}]})
            if self.path == "/api/show":
                return self.send_json(
                    {"capabilities": ["completion", "tools"], "template": "{{ .Messages }}"}
                )
            if self.path not in ("/api/generate", "/api/chat"):
                return self.send_error(404)
            answer = mock_answer(text)
            return self.send_json(
                dict(
                    model="mock",
                    done=True,
                    done_reason="stop",
                    message=dict(role="assistant", content=answer),
                    response=answer,
                )
            )

        conn = http.client.HTTPConnection("127.0.0.1", self.server.upstream, timeout=90)
        try:
            conn.request(self.command, self.path, body=raw, headers={"Content-Type": "application/json"})
            response = conn.getresponse()
            self.send_response(response.status)
            self.send_header("Content-Type", response.getheader("Content-Type", "application/json"))
            self.send_header("Connection", "close")
            self.end_headers()
            while chunk := response.read1(65536):
                self.wfile.write(chunk)
        finally:
            conn.close()

    do_GET = serve
    do_POST = serve


@contextmanager
def process(command, env, log, cwd=None):
    with log.open("ab") as stream:
        proc = subprocess.Popen(
            command,
            cwd=cwd,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=stream,
            stderr=subprocess.STDOUT,
            creationflags=NO_WINDOW,
        )
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
            try:
                proc.wait(timeout=15)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


@contextmanager
def ollama(model, folder, summary):
    if model == "mock":
        yield None
        return
    port = choose_port()
    url = f"http://127.0.0.1:{port}"
    env = dict(
        clean_env(), OLLAMA_HOST=f"127.0.0.1:{port}", OLLAMA_KEEP_ALIVE="15m", OLLAMA_MAX_LOADED_MODELS="1"
    )
    with process(["ollama", "serve"], env, folder / "ollama.log") as proc:
        for _ in range(80):
            if proc.poll() is not None:
                raise RuntimeError("Ollama exited")
            try:
                tags = http_json(url, "GET", "/api/tags", timeout=1)["models"]
                break
            except RuntimeError:
                time.sleep(0.25)
        else:
            raise RuntimeError("Ollama not ready")
        if model not in [x["name"] for x in tags] or http_json(url, "GET", "/api/ps")["models"]:
            raise RuntimeError(f"Expected {model} installed on a fresh Ollama server")
        start = time.monotonic()
        http_json(
            url,
            "POST",
            "/api/generate",
            dict(model=model, prompt="", stream=False, keep_alive="15m", options=dict(num_ctx=16384)),
            timeout=180,
        )
        summary["cold_load_s"] = round(time.monotonic() - start, 3)
        if not any(m["name"] == model for m in http_json(url, "GET", "/api/ps")["models"]):
            raise RuntimeError(f"Failed to load {model}")
        yield port


@contextmanager
def provider(model, folder, summary):
    with ollama(model, folder, summary) as upstream, Endpoint(0, upstream) as server:
        worker = threading.Thread(target=server.serve_forever)
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()
