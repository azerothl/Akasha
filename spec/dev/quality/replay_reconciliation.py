"""Replay #328 through the ordinary daemon API against a local Ollama server."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from real_agentic_eval import choose_port, clean_env, http_json, write_router

ORDERS = [
    ("N01", "cuivre", 12, 40, 12), ("N02", "zinc", 8, 25, 6), ("N03", "cuivre", 5, 40, 5),
    ("S01", "zinc", 6, 25, 4), ("S02", "étain", 7, 60, 7), ("S03", "cuivre", 3, 40, 1),
]


def fixture(root, aliases=False):
    paths = [root / name for name in ("nord.csv", "sud.csv", "receptions.csv", "colonnes.txt")]
    for path, group in zip(paths[:2], ("N", "S")):
        path.write_text("ref,article,commande,prix_eur\n" + "".join(
            f"{ref},{item},{qty},{price}\n" for ref, item, qty, price, _ in ORDERS if ref.startswith(group)
        ), encoding="utf-8")
    paths[2].write_text("ref,recu\n" + "".join(f"{r},{q}\n" for r, *_, q in ORDERS), encoding="utf-8")
    dictionary = ("ref = référence unique, commande = quantité commandée, prix_eur = prix unitaire en euros, "
                  "recu = quantité reçue. Valoriser les réceptions au prix de la commande.")
    if aliases:
        # Nonstandard identifiers require a real interpretation of the supplied dictionary.
        for path in paths[:3]:
            header, rows = path.read_text(encoding="utf-8").split("\n", 1)
            header = "cle,produit,qte,pu" if "article" in header else "cle,livre"
            path.write_text(header + "\n" + rows, encoding="utf-8")
        dictionary = ("cle = référence unique, produit = désignation de l'article, qte = quantité commandée, "
                      "pu = prix unitaire en euros, livre = quantité reçue.")
    paths[3].write_text(dictionary, encoding="utf-8")
    return paths


def verify(result, task, output, report):
    case = result["case"]
    outcome = task.get("outcome") or {}
    text = outcome.get("response", "")
    expected = {"missing": "failed", "partial": "partial"}.get(case, "succeeded")
    status = "completed" if expected == "succeeded" else "failed"
    checks = {
        "sources": result["unchanged"], "prior_outputs": result["existing_preserved"],
        "status": task["status"] == outcome.get("status") == status,
        "result": outcome.get("result") == expected,
        "acceptance": outcome.get("acceptance_verified") == (status == "completed"),
        "mutation": outcome.get("confirmed_file_mutation") == (case not in {"repeat", "missing"}),
        "tool_counts": (outcome.get("successful_tool_calls"), outcome.get("failed_tool_calls")) == {
            "missing": (2, 1), "partial": (8, 1), "resume": (8, 0), "repeat": (6, 0), "success": (10, 0), "aliases": (10, 0)
        }[case],
        "model": task.get("last_turn_model_used") == result["model"],
        "verification": any(c.get("kind") == "reconciliation" and len(c["verified"]) ==
                            {"missing": 0, "partial": 1}.get(case, 2) for c in outcome.get("verification", [])),
    }
    progress = [p for p in task["progress"] if p["message"].startswith("Sources lues")]
    percentages = [p["progress_pct"] for p in progress]
    checks["progress"] = (bool(progress) and percentages == sorted(percentages)
                          and all(any(f"Sources lues {n}/4" in p["message"] for p in progress)
                                  for n in range(3 if case == "missing" else 5)))
    if case == "missing":
        checks["blocked"] = "sud.csv" in text and not output.exists() and not report.exists()
        return checks
    try:
        data = json.loads(result[output.name] or "")
    except ValueError:
        data = {}
    lines = [dict(ref=r, article=a, commande=q, prix_eur=p, recu=g, manque=q-g, manque_eur=(q-g)*p)
             for r, a, q, p, g in ORDERS]
    ordered = sum(q*p for _, _, q, p, _ in ORDERS)
    received = sum(g*p for _, _, _, p, g in ORDERS)
    units = sum(q-g for _, _, q, _, g in ORDERS)
    checks["lines"] = data.get("lignes") == lines
    checks["totals"] = data.get("totaux") == dict(commande_eur=ordered, recu_eur=received,
                                                  manque_eur=ordered-received, manque=units)
    if case == "partial":
        checks["partial"] = not report.exists() and "1/2" in text and report.name in text
    else:
        body = result[report.name] or ""
        checks["report"] = all(term in body for term in [
            f"Commandé : {ordered} €", f"Reçu : {received} €", f"Manquant : {ordered-received} € ({units} unités)",
            *(f"{r} : {q-g} unités, {(q-g)*p} €" for r, _, q, p, g in ORDERS if q != g)])
        checks["response"] = "2/2" in text and output.name in text and report.name in text
    return checks


def run(args, model, case):
    with tempfile.TemporaryDirectory(prefix="akasha-328-") as tmp:
        root = Path(tmp)
        paths = fixture(root, case == "aliases")
        if case == "missing":
            paths[1].unlink()
        original = {p: p.read_bytes() for p in paths if p.exists()}
        passed = attempt(args, model, case, root, paths, original)
        if case == "partial" and passed:
            # Restart the daemon with both destinations authorized, then replay
            # once more with both verified files already present.
            return (attempt(args, model, "resume", root, paths, original)
                    and attempt(args, model, "repeat", root, paths, original))
        return passed


def attempt(args, model, case, root, paths, original):
    tmp = str(root)
    output, report = root / "bilan.json", root / "rapport.md"
    prior = {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in (output, report) if p.exists()}
    port = choose_port()
    base = f"http://127.0.0.1:{port}"
    write_router(root, model, args.ollama, "auto")
    (root / "tools_policy.yaml").write_text(json.dumps({
        "allowed_read_paths": [tmp], "allowed_write_paths": [str(output)] if case == "partial" else [str(output), str(report)],
        "allowed_commands": [], "allowed_tools": ["read_file", "write_file"]
    }), encoding="utf-8")
    env = {k: v for k, v in clean_env().items() if not k.upper().startswith("AKASHA_")}
    env.update(AKASHA_DATA_DIR=tmp, AKASHA_PORT=str(port), AKASHA_BIND="127.0.0.1",
               AKASHA_SPEC_DIR=str(Path(__file__).resolve().parents[2]), AKASHA_AUTO_UPDATE="0",
               AKASHA_EMBEDDINGS_OFFLINE="1", AKASHA_LLM_TIMEOUT_SECS="90")
    log = args.out / f"{model.replace(':', '-')}-{case}.log"
    with log.open("wb") as stream:
        daemon = subprocess.Popen([str(args.binary)], cwd=args.binary.parent, env=env, stdout=stream,
                                  stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                                  creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        try:
            for _ in range(120):
                try:
                    if http_json(base, "GET", "/api/privacy", timeout=1)["process_id"] == daemon.pid:
                        break
                except RuntimeError:
                    pass
                time.sleep(.25)
            else:
                raise RuntimeError(f"Daemon unavailable, see {log}")
            sources = ", ".join(f'"{p}"' for p in paths)
            prompt = (f'Rapproche les commandes et les réceptions en plusieurs étapes. Lis les quatre sources {sources}. '
                      'Ne modifie aucune source. Calcule les montants commandés, reçus, manquants et les unités manquantes. '
                      f'Écris le JSON dans "{output}" avec lignes (ref, article, commande, prix_eur, recu, manque, manque_eur) '
                      f'et totaux (commande_eur, recu_eur, manque_eur, manque). Écris le rapport dans "{report}" '
                      'avec les totaux et les références en écart. Vérifie les deux livrables par relecture. '
                      'Si une source manque, signale le blocage sans rien écrire. Conserve les sorties déjà conformes.')
            if case == "aliases":
                sources = ", ".join(f'"{p}"' for p in reversed(paths))
                prompt = (f'Rapproche les commandes et les réceptions avec ces sources : {sources}. '
                          f'Écris le JSON dans "{output}" et le rapport dans "{report}".')
            start = time.monotonic()
            ack = http_json(base, "POST", "/api/message", {"message": prompt, "session_id": f"test-{case}", "incognito": True})
            endpoint = "/api/tasks/" + ack["task_id"]
            while True:
                task = http_json(base, "GET", endpoint)
                if task["status"] in {"completed", "failed", "cancelled", "waiting_user_input", "paused", "interrupted"} or time.monotonic() - start > 150:
                    break
                time.sleep(.3)
            result = dict(model=model, case=case, status=task["status"], elapsed=round(time.monotonic()-start, 2),
                          unchanged=all(p.read_bytes() == b for p, b in original.items()),
                          versions=http_json(args.ollama, "GET", "/api/ps")["models"])
            for p in (output, report):
                result[p.name] = p.read_text(encoding="utf-8") if p.is_file() else None
            result["existing_preserved"] = all((p.stat().st_mtime_ns, p.read_bytes()) == proof for p, proof in prior.items())
            result["binary_sha256"] = args.sha256
            result["checks"] = verify(result, task, output, report)
            print(model, case, result["status"], result["elapsed"], [k for k, v in result["checks"].items() if not v], flush=True)
            result["prompt"] = prompt
            result["task"] = task
            result["children"] = http_json(base, "GET", endpoint + "/children")
            log.with_suffix(".json").write_text(json.dumps(result, indent=2, ensure_ascii=False), encoding="utf-8")
            return all(result["checks"].values())
        finally:
            daemon.terminate()
            daemon.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--ollama", default="http://127.0.0.1:11434")
    parser.add_argument("--models", nargs="+", default=["qwen3.5:9b", "gpt-oss:20b"])
    parser.add_argument("--cases", nargs="+", choices=["success", "missing", "partial", "aliases"], default=["aliases", "success", "missing", "partial"])
    args = parser.parse_args()
    args.binary = args.binary.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    args.sha256 = hashlib.sha256(args.binary.read_bytes()).hexdigest()
    passed = True
    for name in args.models:
        for scenario in args.cases:
            passed &= run(args, name, scenario)
    raise SystemExit(0 if passed else 1)
