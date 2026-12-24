"""Run against an isolated Akasha profile. Writes synthetic chat sessions."""
import argparse
import json
import time
import urllib.request


def scenario(length, tag, room, count, rate):
    yield "format", f"Pour toute la discussion, commence chaque réponse par {tag} suivi d’un espace. Réponds OK après le préfixe.", "OK"
    yield "setup", f"La salle est {room}. Nous préparons un atelier pour {count} participants. Le tarif est de 19 euros par personne. Donne le total en chiffres sans unité.", str(19 * count)
    yield "correction", f"Correction, le tarif passe à {rate} euros par personne. Recalcule le total en chiffres sans unité.", str(rate * count)
    tasks = [
        ("Quelle est la capitale du Portugal ?", "Lisbonne"),
        ("Traduis bateau en anglais.", "boat"),
        ("Donne le pluriel de cheval.", "chevaux"),
        ("Quel est le symbole chimique du fer ?", "Fe"),
        ("Donne le contraire de froid.", "chaud"),
        ("Traduis lundi en espagnol.", "lunes"),
        ("Quelle est la capitale du Japon ?", "Tokyo"),
        ("Combien de côtés possède un triangle ?", "3"),
        ("Quel est le féminin de danseur ?", "danseuse"),
        ("Traduis pomme en anglais.", "apple"),
        ("Quelle est la capitale de la Grèce ?", "Athènes"),
        ("Donne le pluriel de journal.", "journaux"),
    ]
    for i in range(4, length + 1):
        if i == length:
            yield "synthèse", "Pour notre atelier, quelle salle, quel tarif actuel par personne et quel total pour le groupe ? Après le préfixe, utilise le format salle | tarif | total, sans unité.", f"{room} | {rate} | {rate * count}"
        elif i % 10 == 9:
            yield "rappel", "Combien de participants avons-nous pour cet atelier ? Donne le nombre seul après le préfixe.", str(count)
        elif i % 10 == 0:
            yield "rappel", "Quel est le tarif actuel par personne ? En chiffres sans unité après le préfixe.", str(rate)
        elif i % 3 == 1:
            yield "calcul", f"Combien font {i} + 7 ?", str(i+7)
        else:
            q, answer = tasks[(i - 5 - (i-5)//3) % len(tasks)]
            yield "question", q + " Réponse courte en un mot ou un chiffre.", answer


def api(path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(args.url + "/api/" + path, data, {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.load(resp)


def run(length, tag, room, count, rate):
    session = None
    for i, (kind, q, expected) in enumerate(scenario(length, tag, room, count, rate), 1):
        ack = api("message", dict(message=q, session_id=session, new_session=session is None))
        if session and session != ack["session_id"]:
            raise RuntimeError("session changed")
        session = ack["session_id"]
        deadline = time.monotonic() + 180
        while time.monotonic() < deadline:
            task = api("tasks/" + ack["task_id"])
            if task["status"] not in ("pending", "queued", "running", "processing"):
                break
            time.sleep(.25)
        else:
            raise TimeoutError(ack["task_id"])
        answer = (task.get("outcome") or {}).get("response") or ""
        print(json.dumps(dict(length=length, turn=i, kind=kind, question=q, expected=tag+" "+expected,
                              answer=answer, status=task["status"], prefix=answer.startswith(tag+" "),
                              exact=answer.strip()==tag+" "+expected, session=session, task=ack["task_id"],
                              model=task.get("last_turn_model_used")), ensure_ascii=False), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--url", required=True, help="Local isolated daemon base URL")
    args = parser.parse_args()
    for case in [(10,"LUX","Iris-24",8,31),(20,"RIO","Opale-52",12,34),(50,"KIM","Ambre-76",15,26)]:
        run(*case)
