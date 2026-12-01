#!/usr/bin/env python3
"""Compare scoped FTS5 with FTS5 + local embeddings using one Ollama model."""
import argparse
import json
import math
import re
import sqlite3
import statistics
import time
import urllib.request

# Each document is represented by distinct passages, including near distractors.
PASSAGES = {
    "lease-01": ("lease", "The tenancy ends on 17 June 2027. Submit the final meter reading in writing."),
    "lease-02": ("lease", "The security deposit will be returned within 28 days of handing over the keys."),
    "lease-03": ("lease", "Household waste is collected on Friday. The blue bin is for cardboard."),
    "lease-04": ("lease", "The occupant is responsible for replacing broken light bulbs and cleaning air filters."),
    "lease-05": ("lease", "Rent must clear by the fifth business day. The payment reference is TS-401."),
    "lease-06": ("lease", "Visitor parking is limited to 90 minutes on weekdays."),
    "lease-07": ("lease", "The account for rent payments is detailed in the welcome letter."),
    "lease-08": ("lease", "Security checks are performed every six months by the caretaker."),
    "guide-01": ("guide", "En cas de fuite au plafond, coupez l'arrivée d'eau et contactez la permanence au 01 44 00 09 21."),
    "guide-02": ("guide", "Les demandes écrites de remboursement sont traitées dans les 14 jours ouvrés."),
    "guide-03": ("guide", "Le prêt d'outillage est gratuit pendant 48 heures. Restituez le matériel au guichet nord."),
    "guide-04": ("guide", "L'accueil du bâtiment ferme à 18 heures. Une boîte sécurisée recueille les clés."),
    "guide-05": ("guide", "Le montant de l'adhésion annuelle est de 72 euros. Le règlement se fait par virement."),
    "guide-06": ("guide", "Le contact de l'atelier est disponible après 9 heures. Ne transmettez aucun mot de passe."),
    "guide-07": ("guide", "Le délai d'envoi d'un accusé de réception est de deux jours."),
    "guide-08": ("guide", "Les demandes d'accès à la salle doivent être signées le premier lundi du mois."),
    "other-01": ("excluded", "The annual bicycle storage fee is 62 euros and the master code for the garage is 4281."),
    "other-02": ("excluded", "Envoyez un justificatif pour récupérer votre argent, sous 48 heures."),
}
# ID, selected documents, question, expected evidence IDs.
CASES = [
    ("literal-en-1", ["lease"], "What is the payment reference for rent?", ["lease-05"]),
    ("literal-fr-1", ["guide"], "Quelle est la durée du prêt d'outillage ?", ["guide-03"]),
    ("literal-fr-2", ["guide", "lease"], "Quel est le montant de l'adhésion annuelle ?", ["guide-05"]),
    ("paraphrase-en-1", ["lease"], "How long do I wait to get my bond back after vacating?", ["lease-02"]),
    ("paraphrase-en-2", ["lease", "guide"], "Which everyday upkeep jobs are mine as the tenant?", ["lease-04"]),
    ("paraphrase-fr-1", ["guide"], "J'ai un dégât des eaux au-dessus de moi. Qui dois-je prévenir et que faire d'abord ?", ["guide-01"]),
    ("paraphrase-fr-2", ["guide", "lease"], "Combien de temps faut-il pour récupérer mon argent après avoir envoyé un courrier ?", ["guide-02"]),
    ("absence-en-1", ["lease"], "What is the master code for the garage?", []),
    ("absence-fr-1", ["guide"], "Quel est le prix annuel du rangement pour vélos ?", []),
]


def api(base, endpoint, payload):
    request = urllib.request.Request(
        f"{base.rstrip('/')}/api/{endpoint}", json.dumps(payload).encode(),
        {"Content-Type": "application/json"},
    )
    with urllib.request.urlopen(request, timeout=150) as response:
        return json.load(response)


def rank_lexical(index, scope, question):
    terms = list(dict.fromkeys(t.lower() for t in re.findall(r"[^_\W]+", question)
                               if len(t) > 2 or any(c.isascii() and c.isdigit() for c in t)))[:32]
    placeholders = ",".join("?" for _ in scope)
    rows = index.execute(
        f"SELECT id FROM passages WHERE passages MATCH ? AND doc IN ({placeholders}) ORDER BY rank, id LIMIT 64",
        [" OR ".join(f'"{term}"' for term in terms), *scope],
    ).fetchall() if terms else []
    if not rows:
        rows = index.execute(f"SELECT id FROM passages WHERE doc IN ({placeholders}) ORDER BY id", scope)
    return [row[0] for row in rows]


def normalize(vector):
    length = math.sqrt(sum(x * x for x in vector))
    if not length:
        raise ValueError("Empty embedding norm")
    return [x / length for x in vector]


def rank_hybrid(lexical, semantic):
    scores = {}
    for ranking in [lexical, semantic]:
        for rank, passage_id in enumerate(ranking, start=1):
            scores[passage_id] = scores.get(passage_id, 0) + 1 / (60 + rank)
    return sorted(scores, key=lambda passage_id: (-scores[passage_id], passage_id))


def generate(args, question, ranked, expected):
    system = ("Use only the supplied passages. Return JSON with answer (string), citations "
              "(array of passage IDs), and not_found (boolean). Cite every factual answer. "
              "If the passages do not answer the question, set not_found true and citations [].")
    source = [{"id": passage_id, "text": PASSAGES[passage_id][1]} for passage_id in ranked]
    started = time.perf_counter()
    result = api(args.ollama, "generate", {
        "model": args.model, "system": system, "prompt": json.dumps({"question": question, "sources": source}, ensure_ascii=False),
        "format": "json", "think": False, "stream": False, "keep_alive": "10m",
        "options": {"seed": 42, "temperature": 0, "num_ctx": 4096, "num_predict": 192},
    })
    elapsed = (time.perf_counter() - started) * 1000
    try:
        answer = json.loads(result["response"])
        citations = answer.get("citations", [])
        if not isinstance(citations, list) or not all(isinstance(item, str) for item in citations):
            raise ValueError("Invalid citation list")
    except (ValueError, KeyError, AttributeError):
        return {"citation_correct": False, "answer": None, "prompt_tokens": result.get("prompt_eval_count", 0), "generation_ms": elapsed}
    citation_correct = (answer.get("not_found") is True and not citations) if not expected else (
        answer.get("not_found") is False and set(citations) == set(expected) and set(citations) <= set(ranked)
    )
    return {"citation_correct": citation_correct, "answer": answer,
            "prompt_tokens": result.get("prompt_eval_count", 0), "generation_ms": elapsed}


def summarize(rows):
    return {
        "recall_at_k": round(statistics.mean(row["recall"] for row in rows if row["recall"] is not None), 3),
        "paraphrase_recall_at_k": round(statistics.mean(row["recall"] for row in rows if row["case"].startswith("paraphrase")), 3),
        "citation_checks_passed": sum(row["citation_correct"] for row in rows),
        "absence_checks_passed": sum(row["citation_correct"] for row in rows if row["case"].startswith("absence")),
        "retrieval_median_ms": round(statistics.median(row["retrieval_ms"] for row in rows), 3),
        "end_to_end_median_ms": round(statistics.median(row["retrieval_ms"] + row["generation_ms"] for row in rows), 1),
        "median_prompt_tokens": statistics.median(row["prompt_tokens"] for row in rows),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ollama", default="http://127.0.0.1:11434")
    parser.add_argument("--model", default="qwen3.5:9b")
    parser.add_argument("--embed", default="bge-m3")
    parser.add_argument("--top-k", type=int, default=3, choices=range(1, 9))
    parser.add_argument("--output", help="Save per-case JSON alongside the summary")
    args = parser.parse_args()
    index = sqlite3.connect(":memory:")
    index.execute("CREATE VIRTUAL TABLE passages USING fts5(content, id UNINDEXED, doc UNINDEXED, tokenize='unicode61 remove_diacritics 2')")
    index.executemany("INSERT INTO passages VALUES (?, ?, ?)", [(text, passage_id, doc) for passage_id, (doc, text) in PASSAGES.items()])
    indexed = time.perf_counter()
    embedded = api(args.ollama, "embed", {"model": args.embed, "input": [text for _, text in PASSAGES.values()], "keep_alive": "10m"})
    vectors = dict(zip(PASSAGES, map(normalize, embedded["embeddings"]), strict=True))
    embedding_index_ms = round((time.perf_counter() - indexed) * 1000, 1)
    api(args.ollama, "generate", {"model": args.model, "stream": False, "keep_alive": "10m"})
    results = {"bm25": [], "hybrid": []}
    for number, (case, scope, question, expected) in enumerate(CASES):
        start = time.perf_counter()
        lexical = rank_lexical(index, scope, question)
        lexical_ms = (time.perf_counter() - start) * 1000
        start = time.perf_counter()
        query = normalize(api(args.ollama, "embed", {"model": args.embed, "input": question, "keep_alive": "10m"})["embeddings"][0])
        semantic = sorted((p for p, (doc, _) in PASSAGES.items() if doc in scope),
                          key=lambda p: (-sum(a * b for a, b in zip(vectors[p], query, strict=True)), p))
        choices = {"bm25": (lexical, lexical_ms),
                   "hybrid": (rank_hybrid(lexical, semantic), lexical_ms + (time.perf_counter() - start) * 1000)}
        # Alternate calls to distribute any runtime caching or warm-up effects.
        for arm in (list(choices) if number % 2 == 0 else list(reversed(choices))):
            ranking, retrieval_ms = choices[arm]
            selected = ranking[:args.top_k]
            assert all(PASSAGES[p][0] in scope for p in selected)
            row = generate(args, question, selected, expected)
            row.update(case=case, expected=expected, passages=selected, retrieval_ms=retrieval_ms,
                       recall=len(set(selected) & set(expected)) / len(expected) if expected else None)
            results[arm].append(row)
        print(f"Completed {case}", flush=True)
    summary = {"model": args.model, "embedding": args.embed, "top_k": args.top_k,
               "cases": len(CASES), "embedding_index_ms": embedding_index_ms,
               **{arm: summarize(rows) for arm, rows in results.items()}}
    if args.output:
        with open(args.output, "w", encoding="utf-8") as file:
            json.dump({"summary": summary, "results": results}, file, ensure_ascii=False, indent=2)
            file.write("\n")
    print(json.dumps(summary, indent=2))


if __name__ == "__main__":
    main()
