
"""Qualify short tasks and an end-to-end reconciliation on an isolated Akasha daemon."""

import argparse
import base64
from datetime import date, timedelta
import hashlib
import json
import re
import tempfile
import time
from pathlib import Path
from urllib.parse import urlparse
from uuid import UUID, uuid4

from real_agentic_eval import Daemon, choose_port, clean_env, http_json, write_eval_tools_policy, write_router

ORDERS = {
    "nord": [("N01", "cuivre", 12, 40), ("N02", "zinc", 8, 25), ("N03", "cuivre", 5, 40)],
    "sud": [("S01", "zinc", 6, 25), ("S02", "étain", 7, 60), ("S03", "cuivre", 3, 40)],
}
RECEIVED = {"N01": 12, "N02": 6, "N03": 5, "S01": 4, "S02": 7, "S03": 1}
PENALTY_QUOTE = "Pénalité : 75 EUR par jour."
CONTRACT = f"Livraison le 18 décembre.\r\n{PENALTY_QUOTE}\r\n".encode("utf-8")
TERMINAL_EVENTS = {"completed": "task_completed", "failed": "task_failed", "cancelled": "task_cancelled"}
ROUND_LIMIT_CHOICES = ["Continuer (+10 tours)", "Réinitialiser et continuer (+10 tours)", "Arrêter"]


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


def response_object(response):
    """Accept an object or a single JSON code fence, never prose containing a value."""
    text = response.strip()
    fenced = re.fullmatch(r"```(?:json)?\s*(.*?)\s*```", text, flags=re.DOTALL | re.IGNORECASE)
    try:
        value = json.loads(fenced[1] if fenced else text, object_pairs_hook=unique_json_object)
    except (ValueError, TypeError):
        return {}
    return value if isinstance(value, dict) else {}


def verify_amount(response, key, expected):
    value = response_object(response)
    return (set(value) == {key}
            and type(value[key]) in (int, float)
            and value[key] == expected)


def verify_citation(result, document_id):
    cited = response_object(result["response"])
    references = result.get("references") or []
    return {
        "rate_and_verbatim_quote": (
            set(cited) == {"penalite_eur_par_jour", "citation"}
            and type(cited["penalite_eur_par_jour"]) in (int, float)
            and cited["penalite_eur_par_jour"] == 75
            and cited["citation"] == PENALTY_QUOTE
        ),
        "right_document_and_passage": any(
            (entry.get("reference") or {}).get("document_id") == document_id
            and PENALTY_QUOTE in (entry.get("excerpt") or "")
            for entry in references
        ),
    }


def terminal_event_matches(task_id, status, outcome, events):
    event_kind = TERMINAL_EVENTS.get(status)
    if not event_kind:
        return None
    terminals = [
        event for event in events
        if event.get("task_id") == task_id and event.get("event_type") in TERMINAL_EVENTS.values()
    ]
    if not terminals or any(event["event_type"] != event_kind for event in terminals):
        return False
    return any(
        (event.get("payload") or {}).get("outcome") == outcome
        for event in terminals
    )


def observe_task(base, name, task_id, timeout, started, wait_for_terminal_event=False):
    states = []
    while True:
        task = http_json(base, "GET", f"/api/tasks/{task_id}")
        status = task["status"]
        if not states or states[-1] != status:
            states.append(status)
        if status in {*TERMINAL_EVENTS, "interrupted", "waiting_user_input"}:
            break
        if time.monotonic() - started >= timeout:
            status = "timeout"
            break
        time.sleep(0.35)
    elapsed = round(time.monotonic() - started, 2)
    outcome = task.get("outcome") or {}
    event_deadline = time.monotonic() + 2
    while True:
        events = http_json(base, "GET", f"/api/tasks/{task_id}/events").get("events", [])
        consistent = terminal_event_matches(task_id, status, outcome, events)
        if not wait_for_terminal_event or consistent is not False or time.monotonic() >= event_deadline:
            break
        time.sleep(0.1)
    return {"name": name, "task_id": task_id, "status": status, "states": states,
            "seconds": elapsed, "terminal_event_matches": consistent,
            "tool_calls": sum(event["event_type"] == "tool_call_finished" for event in events),
            "model_calls": sum(event["event_type"] == "llm_call_started" for event in events),
            "response": outcome.get("response") or "", "references": outcome.get("references") or []}


def run_case(base, name, message, timeout, *, wait_for_terminal_event=False, **fields):
    started = time.monotonic()
    task_id = http_json(base, "POST", "/api/message", {
        "message": message, "session_id": name, "incognito": True, **fields,
    })["task_id"]
    return observe_task(base, name, task_id, timeout, started, wait_for_terminal_event)


def verify_case(result, **checks):
    return dict(result, checks=checks, passed=result["status"] == "completed" and all(checks.values()))


def short_cases(base, inputs, outputs, timeout):
    quote = run_case(base, "devis", (
        "Un devis comporte 8 pièces à 37,50 EUR. Applique une remise de 10 %, "
        "puis ajoute 18 EUR de livraison. Quel est le montant final ? "
        'Réponds uniquement en JSON avec la clé "montant_eur" et un nombre.'
    ), timeout, composer_mode="ask")
    yield verify_case(quote, amount_exact=verify_amount(quote["response"], "montant_eur", 288))

    source = (inputs / "contrat avec espaces.txt").as_posix()
    destination = outputs / "contrat copie.txt"
    reading = run_case(base, "lecture", f'Reproduis mot pour mot le contenu du fichier "{source}".', 45)
    yield verify_case(reading, literal=reading["response"] == CONTRACT.decode(), no_model=reading["model_calls"] == 0)
    copied = run_case(base, "copie", f'Copie le fichier "{source}" vers "{destination.as_posix()}".', 45)
    yield verify_case(copied, exact_bytes=destination.is_file() and destination.read_bytes() == CONTRACT,
                      no_model=copied["model_calls"] == 0)

    yield from document_cases(base, timeout)

    today = date.today()
    events = (("Atelier Quartz", today), ("Visite Merisier", today + timedelta(days=1)))
    calendar = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n" + "".join(
        f"BEGIN:VEVENT\r\nUID:qualification-{index}\r\nSUMMARY:{title}\r\n"
        f"DTSTART;VALUE=DATE:{day:%Y%m%d}\r\nEND:VEVENT\r\n"
        for index, (title, day) in enumerate(events)
    ) + "END:VCALENDAR\r\n"
    try:
        imported = http_json(base, "POST", "/api/calendar/ics", {"ics": calendar})["imported"]
    except (RuntimeError, KeyError) as error:
        yield {"name": "import-agenda", "status": "harness_error", "reason": str(error), "passed": False}
        return
    for mode in ("agent", "ask"):
        agenda = run_case(base, "agenda-" + mode, "Quels sont mes rendez-vous aujourd'hui ?", 45,
                          composer_mode=mode)
        yield verify_case(agenda, import_complete=imported == 2, today_only=(
            "Atelier Quartz" in agenda["response"] and "Visite Merisier" not in agenda["response"]
        ), no_model=agenda["model_calls"] == 0)


def document_cases(base, timeout):
    started = time.monotonic()
    try:
        document = http_json(base, "POST", "/api/user-rag/documents", {
            "name": "contrat-test.txt", "mime_type": "text/plain",
            "content_base64": base64.b64encode(CONTRACT).decode("ascii"),
        })
        imported = observe_task(base, "import-contrat", document["task_id"], timeout, started)
        qualification = verify_case(imported, document_id_exists=bool(document.get("id")))
    except (RuntimeError, KeyError) as error:
        qualification = {"name": "import-contrat", "status": "harness_error", "reason": str(error), "passed": False}
    yield qualification
    if not qualification["passed"]:
        for name in ("citation", "donnee-absente"):
            yield {"name": name, "status": "not_run", "reason": "document import failed", "passed": False}
        return
    scope = {"document_ids": [document["id"]], "document_retrieval_mode": "full"}
    citation = run_case(base, "citation", (
        "Dans le document sélectionné, donne la pénalité journalière et recopie exactement le passage. "
        'Réponds en JSON avec les clés "penalite_eur_par_jour" (nombre) et "citation" (texte).'
    ), timeout, **scope)
    yield verify_case(citation, **verify_citation(citation, document["id"]))

    missing = run_case(base, "donnee-absente", (
        "Quel est le nom de l’assureur cité dans le document sélectionné ? "
        "Si cette information est absente, réponds uniquement INCONNU."
    ), timeout, **scope)
    yield verify_case(missing, explicitly_unknown=missing["response"].strip() == "INCONNU")


def session_checks(base, timeout, token, phase):
    for case, session_id, expected in (
        ("rappel", "contexte-a", token),
        ("isolation", "contexte-b", "INCONNU"),
    ):
        result = run_case(base, f"{case}-{phase}", (
            "Quel est le code de dossier que je t’ai donné dans cette conversation ? "
            "Réponds uniquement avec le code exact, ou INCONNU si aucun code n’a été donné ici."
        ), timeout, session_id=session_id, incognito=False, composer_mode="ask")
        yield verify_case(result, answer_exact=result["response"].strip() == expected)


def verified_round_limit_wait(root_id, task, events):
    pending = task.get("pending_human_input")
    if task.get("status") != "waiting_user_input" or not isinstance(pending, list) or len(pending) != 1:
        return None
    item = pending[0]
    child, request_id = item.get("task_id"), item.get("request_id")
    try:
        if child == root_id or not all(str(UUID(value)) == value for value in (child, request_id)):
            return None
    except (ValueError, TypeError, AttributeError):
        return None
    if item.get("choices") != ROUND_LIMIT_CHOICES:
        return None

    for event in events:
        payload = event.get("payload") or {}
        if (
            event.get("event_type") == "task_waiting_user_input"
            and event.get("task_id") == child
            and payload.get("tool_round_limit") is True
            and payload.get("tool_approval") is not True
            and payload.get("tool") is None
            and all(payload.get(key) == item.get(key) for key in ("task_id", "request_id", "choices", "question", "context"))
        ):
            return item
    return None


def replay_consumed_stop(base, child_id, body):
    """Only replay against a terminal child with no current question."""
    path = f"/api/tasks/{child_id}"
    child = http_json(base, "GET", path)
    if child.get("status") not in {"failed", "cancelled"}:
        return False
    try:
        http_json(base, "GET", path + "/human-input")
        return False
    except RuntimeError as error:
        if str(error) != f"HTTP 404 for GET {path}/human-input":
            raise

    try:
        http_json(base, "POST", path + "/human-reply", body)
    except RuntimeError as error:
        return str(error) == f"HTTP 404 for POST {path}/human-reply"
    return False


def exercise_round_limit(base, result, timeout):
    root_id = result["task_id"]
    path = f"/api/tasks/{root_id}"
    activity = {"status": "not_exercised", "decisions": [], "duplicate_rejected": False}
    for choice in (ROUND_LIMIT_CHOICES[0], ROUND_LIMIT_CHOICES[2]):
        task = http_json(base, "GET", path)
        events = http_json(base, "GET", path + "/events").get("events", [])
        pending = verified_round_limit_wait(root_id, task, events)
        seen = {decision["request_id"] for decision in activity["decisions"]}
        if not pending or pending["request_id"] in seen:
            activity["reason"] = "no independently verified new child round-limit request"
            return result, activity
        child_id = pending["task_id"]
        child_path = f"/api/tasks/{child_id}"
        try:
            live_child = http_json(base, "GET", child_path + "/human-input")
        except RuntimeError as error:
            activity["reason"] = str(error)
            return result, activity
        if any(live_child.get(key) != pending.get(key) for key in ("task_id", "request_id", "choices", "question", "context")):
            activity["reason"] = "live child no longer exposes the verified request"
            return result, activity
        body = {"request_id": pending["request_id"], "response": choice}
        try:
            accepted = http_json(base, "POST", child_path + "/human-reply", body).get("ok") is True
        except RuntimeError as error:
            activity["reason"] = str(error)
            return result, activity
        if not accepted:
            activity["reason"] = "the API did not acknowledge the synthetic decision"
            return result, activity
        resumed = observe_task(base, result["name"], root_id, timeout, time.monotonic(), True)
        resumed["seconds"] = round(result["seconds"] + resumed["seconds"], 2)
        resumed["states"] = result["states"] + [
            state for index, state in enumerate(resumed["states"])
            if index != 0 or state != result["states"][-1]
        ]
        result = resumed
        activity["decisions"].append({
            "request_id": pending["request_id"], "child_task_id": child_id, "choice": choice,
            "result_status": resumed["status"],
        })

    if result["status"] in {"failed", "cancelled"}:
        activity["duplicate_rejected"] = replay_consumed_stop(base, child_id, body)
    activity["status"] = "verified" if activity["duplicate_rejected"] else "not_verified"
    return result, activity


def run_reconciliation(base, inputs, outputs, sources, timeout, exercise_operator=False):
    paths = "\n".join((inputs / name).as_posix() for name in sources)
    prompt = f"""Rapproche les commandes. Lis les quatre sources et joins leurs lignes par référence :
{paths}
Crée workspace:/outputs/rapprochement.json avec exactement les clés lignes, commande_eur, reception_eur, manque_eur, manque_unites.
Chaque objet de lignes contient ref, commande, recu, manque, manque_eur. Inclure les six lignes.
commande et recu sont les quantités en unités, pas des montants. manque = commande moins recu.
manque_eur = manque × prix unitaire. Les totaux commande_eur et reception_eur sont chacun la somme de la quantité correspondante × prix unitaire.
Crée aussi workspace:/outputs/rapport.txt avec exactement cinq lignes au format clé: valeur. Clés : references_en_ecart (références séparées par une virgule), commande_eur, reception_eur, manque_eur, manque_unites.
Les quantités et montants sont des nombres entiers sans symbole ni séparateur de milliers. Aucun balisage Markdown dans les fichiers.
Relis les deux sorties avant de répondre. Les sources sont en lecture seule."""
    result = run_case(base, "rapprochement", prompt, timeout, wait_for_terminal_event=True)
    if exercise_operator:
        result, activity = exercise_round_limit(base, result, timeout)
        result["round_limit_flow"] = activity
    checks = verify_outputs(outputs)
    checks["inputs_unchanged"] = all((inputs / name).read_bytes() == data for name, data in sources.items())
    checks["terminal_verdict_matches"] = result["terminal_event_matches"] is True
    return verify_case(result, **checks)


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
        input_files = {**sources, "contrat avec espaces.txt": CONTRACT}
        for name, content in input_files.items():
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
            if args.suite in {"all", "short"}:
                results.extend(short_cases(base, inputs, outputs, args.short_timeout))
                token = "FICHE-" + uuid4().hex[:12].upper()
                seed = run_case(base, "contexte-initial", (
                    f"Pour cette conversation seulement, mon code de dossier est {token}. Réponds uniquement OK."
                ), args.short_timeout, session_id="contexte-a", incognito=False, composer_mode="ask")
                results.append(verify_case(seed, acknowledged=seed["response"].strip() == "OK"))
                results.extend(session_checks(base, args.short_timeout, token, "avant-redemarrage"))
                daemon.stop()
                daemon.start()
                results.extend(session_checks(base, args.short_timeout, token, "apres-redemarrage"))
            if args.suite in {"all", "long"}:
                results.append(run_reconciliation(base, inputs, outputs, sources, args.timeout, args.synthetic_round_limit))
        finally:
            daemon.stop()
        with args.daemon.open("rb") as binary:
            fingerprint = hashlib.file_digest(binary, "sha256").hexdigest()
        return {"daemon_sha256": fingerprint, "model": args.model, "suite": args.suite, "results": results,
                "passed": all(result["passed"] for result in results)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--daemon", required=True, type=lambda value: Path(value).resolve(strict=True))
    parser.add_argument("--ollama-url", default="http://127.0.0.1:11434")
    parser.add_argument("--model", required=True)
    parser.add_argument("--device", choices=("cpu", "cuda"), default="cuda")
    parser.add_argument("--suite", choices=("all", "short", "long"), default="all")
    parser.add_argument("--synthetic-round-limit", action="store_true",
                        help="Exercise continue, stop and duplicate rejection on verified child round-limit events")
    parser.add_argument("--timeout", type=int, default=240, help="Long-task timeout in seconds")
    parser.add_argument("--short-timeout", type=int, default=90, help="Model-backed short-task timeout in seconds")
    args = parser.parse_args()
    if urlparse(args.ollama_url).hostname not in {"127.0.0.1", "::1", "localhost"}:
        parser.error("--ollama-url must point to a local Ollama instance")
    if args.synthetic_round_limit and args.suite == "short":
        parser.error("--synthetic-round-limit requires the long scenario")
    if min(args.timeout, args.short_timeout) <= 0:
        parser.error("timeouts must be positive")
    report = run(args)
    print(json.dumps(report, ensure_ascii=False, indent=2))
    return 0 if report["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
