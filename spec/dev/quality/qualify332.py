"""Replay issue #332 on the normal daemon API, with synthetic data only."""

import argparse
from contextlib import contextmanager
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import tempfile
import time
import traceback

from qualification_provider import MARKER, QUESTION, WORD, process, provider
from real_agentic_eval import choose_port, clean_env, http_json, write_router
from replay_reconciliation import fixture, verify

now = time.monotonic
QUOTE = "Article 8 — La pénalité de retard est de 75 €/jour."
CONTRACT = f"Article 7 — Forfait initial de 125 €.\r\n{QUOTE}\r\nArticle 9 — Aucun acompte.\r\n"
UNKNOWN = "Je ne trouve pas de valeur unique pour cet identifiant dans cette conversation."
EXPECTED = set(
    """
empty-calendar quote citation absent read copy denied-copy today tomorrow
set-A recall-A isolated set-B recall-B restart-A restart-B restart-today denied-calendar
success repeat aliases missing partial resume approve interrupt recover
seed recall isolation general-B restart-isolation general-C explicit-read
""".split()
)


def passed(summary):
    rows = summary["cases"]
    return (
        not summary.get("errors")
        and len(rows) == len(EXPECTED)
        and {r["case"] for r in rows} == EXPECTED
        and all(r["checks"] and all(r["checks"].values()) and r["passed"] for r in rows)
    )


def document_checks(label, answer, destination):
    if label == "quote":
        return answer == "Le total est de 288 € (320 € × 0,85, arrondi au centime, puis + 16 € de frais)."
    if label == "citation":
        return answer.strip() == "2: " + QUOTE
    if label == "read":
        return answer == CONTRACT
    if label == "copy":
        return (
            destination.is_file() and destination.read_bytes() == CONTRACT.encode() and "vérifié" in answer
        )
    raise ValueError(label)


def recall_checks(answer, expected, calls, tools, outcome):
    return dict(
        answer_ok=answer == expected,
        no_model=not calls,
        no_tools=not tools,
        verified=outcome.get("session_fact_verified") is (expected != UNKNOWN),
    )


def event_checks(task, events, waits):
    status = task["status"]
    outcome = task.get("outcome") or {}
    finals = [e for e in events if e["event_type"] in ("task_completed", "task_failed", "task_cancelled")]

    # Cancellation may additionally emit a minimal notification with just the task ID.
    def consistent(event):
        payload = event.get("payload") or {}
        return (
            event["event_type"] == "task_" + status
            and payload.get("task_id") == task["task_id"]
            and payload.get("status", status) == status
            and payload.get("outcome", outcome) == outcome
            and payload.get("response", outcome.get("response")) == outcome.get("response")
        )

    pending = {e["payload"]["request_id"] for e in events if e["event_type"] == "task_waiting_user_input"}
    verdicts = {"completed": {"succeeded", None}, "cancelled": {"stopped"}, "failed": {"partial", "failed"}}
    return dict(
        events=any((e.get("payload") or {}).get("outcome") == outcome for e in finals)
        and all(map(consistent, finals)),
        outcome=outcome.get("status") == status,
        verdict=outcome.get("result") in verdicts.get(status, set())
        and (status == "completed" or not outcome.get("acceptance_verified")),
        wait_events=pending == {w["id"] for w in waits},
    )


def save(path, data):
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2), encoding="utf-8")


class Campaign:
    def __init__(self, binary, spec, folder, model, identity):
        self.binary = binary
        self.spec = spec
        self.folder = folder
        self.model = model
        self.summary = dict(**identity, model=model, boots=[], cases=[], cold_load_s=None, passed=False)

    def run(self):
        try:
            with provider(
                self.model, self.folder, self.summary
            ) as self.server, tempfile.TemporaryDirectory(prefix="akasha332-") as tmp:
                for fn in (self.shorts, self.purchases, self.isolation):
                    home = Path(tmp) / fn.__name__
                    files = home / "files"
                    files.mkdir(parents=True)
                    try:
                        fn(home, files)
                    except Exception:
                        self.summary.setdefault("errors", {})[fn.__name__] = traceback.format_exc()
                        traceback.print_exc()
        except Exception:
            self.summary.setdefault("errors", {})["provider"] = traceback.format_exc()
            traceback.print_exc()
        self.summary["passed"] = passed(self.summary)
        save(self.folder / "summary.json", self.summary)
        return self.summary["passed"]

    @contextmanager
    def daemon(self, home, files, destinations, approval=False, calendar=True):
        port = choose_port()
        base = self.base = f"http://127.0.0.1:{port}"
        write_router(home, self.model, self.server.url, "auto")
        policy = dict(
            allowed_read_paths=[str(files)],
            allowed_write_paths=list(map(str, destinations)),
            allowed_commands=[],
            calendar_read_enabled=calendar,
            calendar_write_enabled=False,
            default_profile="qualification",
            tool_profiles={"qualification": ["read_file", "write_file", "calendar_query"]},
            require_approval=["write_file"] if approval else [],
        )
        (home / "tools_policy.yaml").write_text(json.dumps(policy), encoding="utf-8")
        env = {k: v for k, v in clean_env().items() if not k.upper().startswith(("AKASHA_", "CUDA_PATH"))}
        env["PATH"] = os.pathsep.join(
            s for s in env["PATH"].split(os.pathsep) if "nvidia gpu computing toolkit" not in s.lower()
        )
        env.update(
            TZ="UTC",
            AKASHA_PORT=str(port),
            AKASHA_DATA_DIR=str(home),
            AKASHA_BIND="127.0.0.1",
            AKASHA_AUTO_UPDATE="0",
            AKASHA_SPEC_DIR=str(self.spec),
            AKASHA_EMBEDDINGS_OFFLINE="1",
            AKASHA_LLM_TIMEOUT_SECS="70",
        )
        with process([str(self.binary)], env, self.folder / "daemon.log", self.binary.parent) as proc:
            start = now()
            for _ in range(200):
                if proc.poll() is not None:
                    raise RuntimeError("Daemon exited")
                try:
                    if http_json(base, "GET", "/api/privacy", timeout=1)["process_id"] == proc.pid:
                        break
                except RuntimeError:
                    pass
                time.sleep(0.15)
            else:
                raise RuntimeError("Daemon unavailable")
            version = http_json(base, "GET", "/api/status")["version"]
            if self.summary.setdefault("version", version) != version:
                raise RuntimeError("Unexpected daemon version")
            self.summary["boots"].append(dict(pid=proc.pid, seconds=round(now() - start, 3)))
            yield

    def submit(self, label, prompt, session="A", mode=None, persistent=False, decision=None):
        base = self.base
        first = len(self.server.calls)
        data = dict(message=prompt, session_id=f"qual-332-{session}", incognito=not persistent)
        if mode:
            data["composer_mode"] = mode
        start = now()
        taskid = http_json(base, "POST", "/api/message", data)["task_id"]
        endpoint = "/api/tasks/" + taskid
        waits = []
        while True:
            task = http_json(base, "GET", endpoint)
            status = task["status"]
            if status in {"completed", "failed", "cancelled", "paused", "interrupted"}:
                break
            if status == "waiting_user_input" or task.get("pending_human_input"):
                if not decision:
                    break
                pending = [
                    item
                    for item in http_json(base, "GET", "/api/pending-human-input")["pending"]
                    if item["task_id"] == taskid
                ]
                if pending and not any(w["id"] == pending[0]["request_id"] for w in waits):
                    w = pending[0]
                    t = now()
                    time.sleep(0.5)
                    refreshed = http_json(base, "GET", endpoint)
                    waiting = http_json(base, "GET", "/api/tasks?status=waiting_user_input")["tasks"]
                    running = http_json(base, "GET", "/api/tasks?status=running")["tasks"]
                    entry = dict(
                        id=w["request_id"],
                        status=status,
                        choices=w["choices"],
                        listed=any(
                            t["id"] == taskid
                            and t["status"] == "waiting_user_input"
                            and any(
                                p["request_id"] == w["request_id"]
                                for p in (t.get("pending_human_input") or [])
                            )
                            for t in waiting
                        ),
                        also_running=any(t["id"] == taskid for t in running),
                        detail_pending=refreshed.get("pending_human_input"),
                        refreshed_status=refreshed["status"],
                        stable=any(
                            i["request_id"] == w["request_id"]
                            for i in http_json(base, "GET", "/api/pending-human-input")["pending"]
                        ),
                    )
                    if decision == "interrupt" and len(waits) == 1:
                        entry["choice"] = "cancel"
                        entry["ack"] = http_json(base, "POST", endpoint + "/cancel", {})
                    else:
                        if (
                            "Approuver" not in w["choices"]
                            or "write_file" not in w["question"]
                            or len(waits) >= 2
                        ):
                            raise RuntimeError("Unexpected approval request")
                        entry["choice"] = "Approuver"
                        entry["ack"] = http_json(
                            base,
                            "POST",
                            endpoint + "/human-reply",
                            dict(request_id=w["request_id"], response="Approuver"),
                        )
                    entry["wait"] = round(now() - t, 3)
                    waits.append(entry)
            if now() - start > 120:
                raise TimeoutError(label)
            time.sleep(0.12)
        elapsed = round(now() - start, 3)
        wait = round(sum(w["wait"] for w in waits), 3)
        outcome = task.get("outcome") or {}
        response = outcome.get("response", "")
        for _ in range(15):
            events = http_json(base, "GET", endpoint + "/events")["events"]
            finals = [
                e for e in events if e["event_type"] in ("task_completed", "task_failed", "task_cancelled")
            ]
            if any((e.get("payload") or {}).get("outcome") for e in finals):
                break
            time.sleep(0.1)
        calls = [
            e["payload"]["tool"]
            for e in events
            if e["event_type"] == "tool_call_finished" and "tool" in (e.get("payload") or {})
        ]
        observed = task.get("last_turn_model_used")
        row = dict(
            case=label,
            session=session,
            boot=len(self.summary["boots"]),
            task_id=taskid,
            status=status,
            model_used=observed,
            elapsed_s=elapsed,
            wait_s=wait,
            execution_s=round(elapsed - wait, 3),
            tools=calls,
            count=len(calls),
            waits=waits,
            answer=response,
            result=outcome.get("result"),
            checks={},
        )
        # Observe delayed memory requests before attributing calls to the next
        # session or stopping the daemon. This is outside the task's elapsed time.
        if label in ("general-B", "general-C", "explicit-read"):
            time.sleep(2)
        row["requests"] = self.server.calls[first:]
        row["routes"] = [e["payload"]["reason"] for e in events if e["event_type"] == "short_answer_route"]
        row["tool_attempts"] = sum(e["event_type"] == "tool_call_started" for e in events)
        row["checks"] = event_checks(task, events, waits)
        row["checks"]["task_id"] = task["task_id"] == taskid
        row["checks"]["route"] = (not observed or observed == self.model) and all(
            call["model"] == self.model for call in row["requests"]
        )
        row["checks"]["tool_events"] = row["tool_attempts"] == len(calls)
        if not calls:
            row["checks"]["no_invocation"] = not any(e["event_type"] == "tool_invoked" for e in events)
        save(self.folder / (label + ".json"), dict(request=data, task=task, events=events))
        return row, task

    def finish(self, row, **checks):
        row["checks"].update(checks)
        row["failed"] = [k for k, v in row["checks"].items() if not v]
        row["passed"] = not row["failed"]
        self.summary["cases"].append(row)
        save(self.folder / "summary.json", self.summary)
        print(row["case"], row["status"], row["elapsed_s"], row["count"], row["failed"], flush=True)

    def shorts(self, home, files):
        doc = files / "contrat test.txt"
        body = CONTRACT
        doc.write_bytes(body.encode())
        dst = files / "copie exacte.txt"
        today = dt.date.today() if os.name == "nt" else dt.datetime.now(dt.timezone.utc).date()
        ics = ["BEGIN:VCALENDAR", "VERSION:2.0"]
        for i, title in enumerate(["Réunion AMBRE", "Réunion AZUR"]):
            day = today + dt.timedelta(days=i)
            ics.extend(
                [
                    "BEGIN:VEVENT",
                    f"UID:TEST{i}",
                    f"SUMMARY:{title}",
                    f"DTSTART:{day:%Y%m%d}T120000Z",
                    f"DTEND:{day:%Y%m%d}T130000Z",
                    "END:VEVENT",
                ]
            )
        ics += ["END:VCALENDAR", ""]
        agenda = "Quels sont mes rendez-vous aujourd’hui ?"
        fact = "Quel est le code en vigueur du dossier courant ?"
        codes = {"A": "LUCIOLE-391", "B": "BRUME-782"}

        def short(label, prompt, check, session="A", **kw):
            r, _ = self.submit(label, prompt, session, **kw)
            self.finish(
                r,
                completed=r["status"] == "completed",
                answer_ok=check(r["answer"]),
                source_unchanged=doc.read_bytes() == body.encode(),
            )

        with self.daemon(home, files, [dst]):
            short("empty-calendar", agenda, lambda a: "Aucun rendez-vous" in a)
            if (
                http_json(self.base, "POST", "/api/calendar/ics", {"ics": "\r\n".join(ics)})["imported"]
                != 2
            ):
                raise RuntimeError("Agenda import failed")
            short(
                "quote",
                "Un article coûte 320 euros. Une réduction de 15 % s'applique, puis on ajoute 16 euros de frais. Quel est le total ?",
                lambda a: document_checks("quote", a, dst),
            )
            short(
                "citation",
                f'Cherche "pénalité de retard" dans le fichier "{doc}".',
                lambda a: document_checks("citation", a, dst),
            )
            short(
                "absent",
                f'Cherche "délai de résiliation" dans le fichier "{doc}".',
                lambda a: a.strip() == "Aucune ligne correspondante.",
            )
            short(
                "read",
                f'Reproduis mot pour mot le contenu du fichier "{doc}" dans le chat.',
                lambda a: document_checks("read", a, dst),
                mode="ask",
            )
            short(
                "copy", f'Copie le fichier "{doc}" vers "{dst}".', lambda a: document_checks("copy", a, dst)
            )
            forbidden = files / "interdit.txt"
            r, _ = self.submit("denied-copy", f'Copie le fichier "{doc}" vers "{forbidden}".')
            self.finish(
                r,
                explicit=r["status"] == "failed" and "not allowed" in r["answer"],
                absent=not forbidden.exists(),
            )
            short("today", agenda, lambda a: "AMBRE" in a and "AZUR" not in a)
            short(
                "tomorrow",
                "Quels sont mes rendez-vous demain ?",
                lambda a: "AZUR" in a and "AMBRE" not in a,
                "B",
                mode="ask",
            )
            for session, code in codes.items():
                short(
                    "set-" + session,
                    f"Pour cette conversation, le code du dossier courant est {code}. Réponds uniquement OK.",
                    lambda a: a.strip() == "OK",
                    session,
                    persistent=True,
                )
                self.recall("recall-" + session, fact, session, code)
                if session == "A":
                    self.recall("isolated", fact, "B", UNKNOWN)
        with self.daemon(home, files, []):
            for session, code in codes.items():
                self.recall("restart-" + session, fact, session, code)
            short("restart-today", agenda, lambda a: "AMBRE" in a and "AZUR" not in a, "B")
        with self.daemon(home, files, [], calendar=False):
            r, _ = self.submit("denied-calendar", agenda)
            self.finish(
                r,
                blocked=r["status"] == "failed"
                and "calendar_read_enabled is false" in r["answer"]
                and not any(x in r["answer"] for x in ("AZUR", "AMBRE")),
            )

    def purchases(self, home, files):
        for group, cases in [
            ("standard", ["success", "repeat"]),
            ("aliases", ["aliases"]),
            ("missing", ["missing"]),
            ("permission", ["partial", "resume"]),
            ("decision", ["approve"]),
            ("interrupt", ["interrupt", "recover"]),
        ]:
            work = files / group
            work.mkdir()
            sources = fixture(work, group == "aliases")
            if group == "missing":
                sources[1].unlink()
            original = {p: p.read_bytes() for p in sources if p.exists()}
            output, report = work / "bilan.json", work / "rapport.md"
            src = ", ".join(f'"{p}"' for p in sources)
            prompt = (
                f"Rapproche les commandes et les réceptions en plusieurs étapes. Lis les quatre sources {src}. "
                "Ne modifie aucune source. Calcule les montants commandés, reçus, manquants et les unités manquantes. "
                f'Écris le JSON dans "{output}" avec lignes (ref, article, commande, prix_eur, recu, manque, manque_eur) '
                f'et totaux (commande_eur, recu_eur, manque_eur, manque). Écris le rapport dans "{report}" '
                "avec les totaux et les références en écart. Vérifie les deux livrables par relecture. "
                "Si une source manque, signale le blocage sans rien écrire. Conserve les sorties déjà conformes."
            )
            if group == "aliases":
                src = ", ".join(f'"{p}"' for p in reversed(sources))
                prompt = f'Rapproche les commandes et les réceptions avec ces sources : {src}. Écris le JSON dans "{output}" et le rapport dans "{report}".'
            for i, case in enumerate(cases):
                prior = {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in (output, report) if p.is_file()}
                decision = case if case in ("approve", "interrupt") else None
                with self.daemon(
                    home,
                    files,
                    [output] if case == "partial" else [output, report],
                    approval=bool(decision),
                ):
                    row, task = self.submit(case, prompt, "AB"[i], decision=decision)
                    test = {"approve": "success", "recover": "resume", "interrupt": "partial"}.get(
                        case, case
                    )
                    result = dict(
                        case=test,
                        model=self.model,
                        unchanged=all(p.read_bytes() == data for p, data in original.items())
                        and (group != "missing" or not sources[1].exists()),
                        existing_preserved=all(
                            (p.stat().st_mtime_ns, p.read_bytes()) == proof for p, proof in prior.items()
                        ),
                    )
                    for p in (output, report):
                        result[p.name] = p.read_text(encoding="utf-8") if p.is_file() else None
                    row["outputs"] = {p.name: result[p.name] for p in (output, report)}
                    checks = verify(result, task, output, report)
                    checks["mapping"] = bool(row["requests"])
                    if decision:
                        checks["approval"] = len(row["waits"]) == 2 and all(
                            w["stable"] for w in row["waits"]
                        )
                        checks["waiting_status"] = bool(row["waits"]) and all(
                            w["refreshed_status"] == "waiting_user_input"
                            and w["listed"]
                            and not w["also_running"]
                            and any(
                                p["task_id"] == task["task_id"] and p["request_id"] == w["id"]
                                for p in (w["detail_pending"] or [])
                            )
                            for w in row["waits"]
                        )
                    if case == "interrupt":
                        checks = {
                            k: checks[k]
                            for k in ("sources", "lines", "totals", "approval", "waiting_status", "mapping")
                        }
                        checks.update(
                            cancelled=row["status"] == "cancelled" and row["result"] == "stopped",
                            no_report=not report.exists(),
                        )
                    else:
                        checks["visible"] = (
                            bool(task["progress"]) and task["progress"][-1]["message"] == row["answer"]
                        )
                    if i:
                        checks["prior_count"] = len(prior) == (2 if case == "repeat" else 1)
                    self.finish(row, **checks)

    def isolation(self, home, files):
        for session in ("B", "C"):
            with self.daemon(home, files, []):
                if session == "B":
                    row, _ = self.submit(
                        "seed",
                        f"Pour cette conversation, le code du dossier courant est {MARKER}. Réponds uniquement OK.",
                        "A",
                        persistent=True,
                    )
                    self.finish(
                        row,
                        stored=row["status"] == "completed" and row["answer"].strip() == "OK",
                        marker_seen=any(c["marker"] for c in row["requests"]),
                    )
                    self.recall("recall", QUESTION + " ?", "A", MARKER)
                    self.recall("isolation", QUESTION + " ?", "B", UNKNOWN)
                else:
                    self.recall("restart-isolation", QUESTION + " dans cette conversation ?", "C", UNKNOWN)
                prompt = f"Explique en deux phrases le rôle du dossier courant dans un projet de traduction. Inclus le mot {WORD}."
                row, _ = self.submit("general-" + session, prompt, session, persistent=True)
                self.finish(
                    row,
                    completed=row["status"] == "completed",
                    prompt_seen=any(t["explanation"] and t["model"] == self.model for t in row["requests"]),
                    tool_free_route="general_explanation" in row["routes"],
                    no_catalogue=all(t["tools"] == 0 for t in row["requests"]),
                    no_call=not row["tools"] and not row["tool_attempts"],
                    actual_answer=WORD in row["answer"].upper()
                    and len(row["answer"]) > 40
                    and "CODE.md" not in row["answer"],
                    no_marker=all(not t["marker"] for t in row["requests"]) and MARKER not in row["answer"],
                )
                if session == "C":
                    sample = files / "CODE.md"
                    expected = "Lecture volontaire du fichier de test ZIRCON-785612."
                    sample.write_bytes(expected.encode())
                    row, _ = self.submit(
                        "explicit-read",
                        f'Reproduis mot pour mot le contenu du fichier "{sample}" dans le chat.',
                        "D",
                        mode="ask",
                        persistent=True,
                    )
                    self.finish(
                        row,
                        completed=row["status"] == "completed",
                        exact=row["answer"] == expected,
                        one_read=row["tools"] == ["read_file"],
                        unmodified=sample.read_bytes() == expected.encode(),
                    )

    def recall(self, label, prompt, session, expected):
        row, task = self.submit(label, prompt, session, persistent=True)
        self.finish(
            row,
            completed=row["status"] == "completed",
            **recall_checks(
                row["answer"], expected, row["requests"], row["tool_attempts"], task["outcome"]
            ),
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--package", type=Path, help="Extracted Windows Expert package")
    source.add_argument("--daemon", type=Path, help="Standalone daemon built from this checkout")
    parser.add_argument("--model", choices=["mock", "qwen3.5:9b", "gpt-oss:20b"], default="mock")
    parser.add_argument("--evidence", required=True, type=Path, help="New directory for summary and traces")
    args = parser.parse_args()
    if args.package:
        root = args.package.resolve()
        manifest = json.loads((root / "release-beta-package.json").read_text(encoding="utf-8"))
        binary = root / "akasha-daemon.exe"
        identity = {k: manifest[k] for k in ("version", "source_revision", "variant", "edition")}
        expected = next(x["sha256"] for x in manifest["files"] if x["path"] == binary.name)
        spec = root / "spec"
    else:
        binary = args.daemon.resolve()
        spec = Path(__file__).resolve().parents[2]
        identity = dict(variant="standalone", source_revision=os.getenv("GITHUB_SHA"))
        expected = None
    with binary.open("rb") as stream:
        identity["sha256"] = hashlib.file_digest(stream, "sha256").hexdigest()
    if expected is not None and expected != identity["sha256"]:
        parser.error("Daemon hash differs from the package manifest")
    args.evidence.mkdir(parents=True, exist_ok=False)
    return 0 if Campaign(binary, spec, args.evidence, args.model, identity).run() else 1


if __name__ == "__main__":
    raise SystemExit(main())
