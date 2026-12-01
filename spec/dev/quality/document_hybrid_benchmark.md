# Comparatif de recherche documentaire ciblée, 1er décembre 2026

Le script [document_hybrid_benchmark.py](document_hybrid_benchmark.py) utilise 18 passages de trois documents synthétiques. Neuf questions en français et en anglais couvrent trois correspondances littérales, quatre paraphrases et deux informations absentes de la sélection. Les deux réponses absentes figurent dans un document exclu. Le script contrôle le périmètre des passages dans les deux variantes. Le corpus, les réponses attendues et les paramètres de génération font partie du script.

La recherche lexicale utilise SQLite FTS5 avec `unicode61 remove_diacritics 2`, les mêmes règles de requête et le même maximum de 64 candidats que la recherche ciblée du daemon. Le bras hybride combine BM25 et le classement par cosinus des embeddings locaux `bge-m3` avec Reciprocal Rank Fusion (`k=60`). Les deux bras transmettent au plus trois passages au même modèle `qwen3.5:9b`. Une citation est correcte si les identifiants correspondent aux passages attendus et figuraient dans le contexte. Pour une absence, le modèle doit déclarer l'information introuvable avec une liste de citations vide.

```bash
python spec/dev/quality/document_hybrid_benchmark.py --ollama http://127.0.0.1:11434 \
  --model qwen3.5:9b --embed bge-m3 --top-k 3 --output document-hybrid.json
```

Relevé de référence sur RTX 4080 SUPER avec Ollama 0.40.19. Indexer les embeddings, chargement à froid compris, a pris 27,3 s. Les temps de recherche excluent l'indexation et incluent l'embedding de la requête côté hybride. Le temps de bout en bout inclut la génération via Ollama.

| Mesure | BM25 | Hybride |
| --- | ---: | ---: |
| Passages attendus retrouvés dans le top 3 | 5/7 | 6/7 |
| Paraphrases avec passage attendu dans le top 3 | 2/4 | 3/4 |
| Cas avec citations ou absence correctes | 7/9 | 7/9 |
| Absences détectées | 2/2 | 1/2 |
| Médiane de recherche | 0,207 ms | 138,604 ms |
| Médiane de bout en bout | 883,3 ms | 1 809,7 ms |
| Médiane de jetons d'entrée rapportés | 184 | 188 |

L'hybride retrouve le passage attendu pour une paraphrase française sur un délai de remboursement. Il dégrade la réponse à une question sur le rangement de vélos dont le prix figure seulement dans le document exclu. La paraphrase anglaise sur les tâches d'entretien reste manquée dans les deux bras.

BM25 reste actif pour la recherche ciblée et continue donc à fonctionner sans embeddings. Sur ce corpus, le gain de rappel ne se retrouve pas dans le taux final de réponses correctement sourcées et s'accompagne d'une latence médiane accrue. Ces mesures testent un classement contrôlé à trois passages. Elles ne couvrent pas les seuils de sélection automatique ni l'ensemble des documents et formats rencontrés en production.
