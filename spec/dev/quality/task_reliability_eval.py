
"""Qualify file I/O and an end-to-end reconciliation on an isolated Akasha daemon."""

import argparse
import hashlib
import json
import tempfile
import time
from pathlib import Path
from urllib.parse import urlparse

from real_agentic_eval import Daemon, choose_port, clean_env, http_json, write_eval_tools_policy, write_router

ORDERS = {
    "nord": [("N01", "cuivre", 12, 40), ("N02", "zinc", 8, 25), ("N03", "cuivre", 5, 40)],
    "sud": [("S01", "zinc", 6, 25), ("S02", "étain", 7, 60), ("S03", "cuivre", 3, 40)],
}
RECEIVED = {"N01": 12, "N02": 6, "N03": 5, "S01": 4, "S02": 7, "S03": 1}


def expected_reconciliation():
    lines = []
    ordered = received = 0
    for orders in ORDERS.values():
        for ref, _, quantity, price in orders:
            accepted = RECEIVED[ref]
            missing = quantity - accepted
            ordered += quantity * price
            received += accepted * price
            lines.append({"ref": ref, "commande": quantity, "recu": accepted,
                          "manque": missing, "manque_eur": missing * price})
    return {"lignes": lines, "commande_eur": ordered, "reception_eur": received,
            "manque_eur": ordered - received, "manque_unites": sum(line["manque"] for line in lines)}


def unique_json_object(pairs):
    """Reject ambiguous reconciliation objects instead of accepting the last value."""
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def verify_outputs(directory):
    expected = expected_reconciliation()
    json_passed = report_passed = False
    try:
        actual = json.loads(
            (directory / "rapprochement.json").read_text(encoding="utf-8-sig"),
            object_pairs_hook=unique_json_object,
        )
        actual["lignes"] = sorted(actual["lignes"], key=lambda line: line["ref"])
        keys = ("commande_eur", "reception_eur", "manque_eur", "manque_unites")
        json_passed = (actual == expected and all(type(actual[key]) is int for key in keys)
                       and all(type(line[key]) is int for line in actual["lignes"]
                               for key in ("commande", "recu", "manque", "manque_eur")))
    except (OSError, UnicodeError, ValueError, TypeError, KeyError):
        pass
    try:
        report = (directory / "rapport.txt").read_text(encoding="utf-8-sig")
        entries = [line.split(":", 1) for line in report.splitlines() if line.strip()]
        fields = {key.strip(): value.strip() for key, value in entries}
        keys = ("commande_eur", "reception_eur", "manque_eur", "manque_unites")
        refs = [ref.strip() for ref in fields.get("references_en_ecart", "").split(",")]
        report_passed = (
            len(entries) == len(fields) == 5
            and sorted(refs) == sorted(line["ref"] for line in expected["lignes"] if line["manque"])
            and all(fields.get(key) == str(expected[key]) for key in keys)
        )
    except (OSError, UnicodeError, ValueError):
        pass
    return {"json_exact": json_passed, "report_totals_and_refs": report_passed}


def run_case(base, name, message, timeout, **fields):
    started = time.monotonic()
    task_id = http_json(base, "POST", "/api/message", {
        "message": message, "session_id": name, "incognito": True, **fields,
    })["task_id"]
    states = []
    task = {}
    while True:
        task = http_json(base, "GET", f"/api/tasks/{task_id}")
        status = task["status"]
        if not states or states[-1] != status:
            states.append(status)
        if status in {"completed", "failed", "cancelled", "interrupted", "waiting_user_input"}:
            break
        if time.monotonic() - started >= timeout:
            status = "timeout"
            break
        time.sleep(0.35)
    events = http_json(base, "GET", f"/api/tasks/{task_id}/events").get("events", [])
    return {"name": name, "task_id": task_id, "status": status, "states": states,
            "seconds": round(time.monotonic() - started, 2),
            "tool_calls": sum(event["event_type"] == "tool_call_finished" for event in events),
            "model_calls": sum(event["event_type"] == "llm_call_started" for event in events),
            "response": (task.get("outcome") or {}).get("response", "")}


def run(args):
    with tempfile.TemporaryDirectory(prefix="akasha-qualification-") as work:
        root = Path(work)
        profile, inputs = root / "profile", root / "inputs"
        outputs = profile / "outputs"
        for directory in (profile, inputs, outputs):
            directory.mkdir()
        sources = {}
        for region, orders in ORDERS.items():
            sources[f"commandes-{region}.txt"] = "".join(
                f"{ref} | {article} | {quantity} | {price}\n" for ref, article, quantity, price in orders
            ).encode("utf-8")
        sources["receptions.txt"] = "".join(f"{key} | {value}\n" for key, value in RECEIVED.items()).encode()
        sources["colonnes.txt"] = "Commandes : référence, article, quantité commandée, prix unitaire EUR.\nRéceptions : référence, quantité reçue.\n".encode()
        fixture = "Livraison le 18 décembre.\r\nPénalité : 75 EUR par jour.\r\n".encode()
        sources["contrat avec espaces.txt"] = fixture
        for name, content in sources.items():
            (inputs / name).write_bytes(content)
        write_router(profile, args.model, args.ollama_url, args.device)
        write_eval_tools_policy(profile, root, ["read_file", "write_file", "calendar_query"], [outputs])
        policy = json.loads((profile / "tools_policy.yaml").read_text(encoding="utf-8"))
        policy.update(allowed_read_paths=[str(inputs), str(outputs)], calendar_read_enabled=True)
        (profile / "tools_policy.yaml").write_text(json.dumps(policy), encoding="utf-8")
        port = choose_port()
        base = f"http://127.0.0.1:{port}"
        env = {key: value for key, value in clean_env().items() if not key.upper().startswith("AKASHA_")}
        env.update(AKASHA_DATA_DIR=str(profile), AKASHA_BIND="127.0.0.1", AKASHA_PORT=str(port),
                   AKASHA_EMBEDDINGS_OFFLINE="1", AKASHA_LLM_TIMEOUT_SECS=str(args.timeout))
        daemon = Daemon(args.daemon, env, root / "daemon.log", base)
        results = []
        try:
            daemon.start()
            source = (inputs / "contrat avec espaces.txt").as_posix()
            destination = (outputs / "contrat copie.txt").as_posix()
            reading = run_case(base, "lecture", f'Reproduis mot pour mot le contenu du fichier "{source}".', 45)
            reading["passed"] = reading["status"] == "completed" and reading["response"] == fixture.decode()
            results.append(reading)
            copied = run_case(base, "copie", f'Copie le fichier "{source}" vers "{destination}".', 45)
            target = Path(destination)
            copied["passed"] = copied["status"] == "completed" and target.is_file() and target.read_bytes() == fixture
            results.append(copied)
            paths = "\n".join((inputs / name).as_posix() for name in sources if name != "contrat avec espaces.txt")
            prompt = f"""Rapproche les commandes. Lis les quatre sources et joins leurs lignes par référence :
{paths}
Crée workspace:/outputs/rapprochement.json avec les clés lignes, commande_eur, reception_eur, manque_eur, manque_unites.
Chaque objet de lignes contient ref, commande, recu, manque, manque_eur. Inclure les six lignes.
Crée aussi workspace:/outputs/rapport.txt avec cinq lignes au format clé: valeur. Clés : references_en_ecart (références séparées par une virgule), commande_eur, reception_eur, manque_eur, manque_unites.
Relis les deux sorties avant de répondre. Les sources sont en lecture seule."""
            long_run = run_case(base, "rapprochement", prompt, args.timeout)
            checks = verify_outputs(outputs)
            checks["inputs_unchanged"] = all((inputs / name).read_bytes() == data for name, data in sources.items())
            long_run.update(checks=checks, passed=long_run["status"] == "completed" and all(checks.values()))
            results.append(long_run)
        finally:
            daemon.stop()
        with args.daemon.open("rb") as binary:
            fingerprint = hashlib.file_digest(binary, "sha256").hexdigest()
        return {"daemon_sha256": fingerprint, "model": args.model, "results": results,
                "passed": all(result["passed"] for result in results)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", required=True, type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    parser.add_argument("--model", required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--timeout", type=int, default=240)
    args = parser.parse_args()
    if urlparse(args.ollama_url).hostname not in {"127.0.0.1", "::1", "localhost"}:
        parser.error("--ollama-url must point to a local Ollama instance")
    report = run(args)
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
