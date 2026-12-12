# Qualification Expert avant publication (#332)

Le script [qualify332.py](qualify332.py) exécute les 27 scénarios principaux et 7 contrôles complémentaires
par les API ordinaires du daemon. Il génère les données dans des profils temporaires distincts.
Les redémarrages réutilisent le profil du groupe en cours. Aucun compte externe ni agenda personnel
n’est nécessaire. Python 3.11 ou supérieur suffit pour les scripts.

## Parcours déterministe

Depuis la racine du dépôt, après `cargo build --locked -p akasha-daemon` sous Linux, lancer

```sh
python3 -B -m unittest discover -s spec/dev/quality -p 'test_qualify332.py' -v
python3 -B spec/dev/quality/qualify332.py --daemon target/debug/akasha-daemon \
  --model mock --evidence target/qualification-332/mock
```

Le job `ui-e2e` de [CI](../../../.github/workflows/ci.yml) réutilise le daemon compilé et conserve les JSON
dans `qualification-332-attempt-N`. Le serveur local [qualification_provider.py](qualification_provider.py)
simule les réponses Ollama. Le routage, la politique d’accès, les fichiers, l’agenda, les tâches et
les événements sont gérés par le vrai daemon.

## Qualification Windows avec Ollama

Extraire les deux ZIP, repérer les répertoires contenant `release-beta-package.json` et installer
les deux modèles dans Ollama au préalable. Adapter les deux chemins dans cet exemple PowerShell.
Utiliser un nouveau dossier de preuves à chaque campagne.

```powershell
$packages = @{ cpu = 'D:\Expert\cpu'; cuda = 'D:\Expert\cuda' }
$run = Get-Date -Format yyyyMMdd-HHmmss
foreach ($variant in 'cpu','cuda') {
    foreach ($model in 'qwen3.5:9b','gpt-oss:20b') {
        $out = "target/qualification-332/$run/$variant-" + $model.Split(':')[0]
        python -B spec/dev/quality/qualify332.py --package $packages[$variant] --model $model --evidence $out
        if ($LASTEXITCODE -ne 0) { throw "Échec de $variant avec $model" }
    }
}
```

Le script compare le SHA-256 du daemon au manifeste, contrôle sa version au démarrage et lance son
propre serveur Ollama sur la boucle locale. Il vérifie le nom du modèle chargé. CPU et CUDA désignent les
variantes du paquet. Ollama choisit son matériel indépendamment. Cette campagne ne teste ni l’inférence
embarquée ni l’interface graphique. Indiquer « non exécuté » pour toute combinaison indisponible.

## Critères et lecture des résultats

| Groupe | Cas | Attentes principales |
| --- | ---: | --- |
| Réponses courtes | 18 | Devis à 288 €, citation exacte de la ligne 2 à 75 €/jour, recherche sans résultat, lecture et copie octet par octet, refus d’écriture, agenda vide, filtré ou interdit, codes A et B avant et après redémarrage. |
| Achats | 9 | Succès, répétition, alias, source absente, sortie partielle, reprise, deux approbations, interruption puis récupération. Vérifier les sources, les sorties et les écritures évitées, les états d’attente et les événements. |
| Isolation et routage | 7 | Mémorisation et rappel en A, absence du marqueur dans les autres conversations avant et après redémarrage, deux explications sans outil ni catalogue, lecture explicite de CODE.md. |

[replay_reconciliation.py](replay_reconciliation.py) génère les quatre sources et calcule les montants
indépendamment du daemon. Sur 1 570 € commandés et 1 390 € reçus, les six unités manquantes représentent
180 € répartis entre N02 (50 €), S01 (50 €) et S03 (80 €).

Le fichier `summary.json` identifie le binaire, le modèle et les démarrages du daemon. Le champ
`cold_load_s` mesure le chargement du modèle sur un serveur neuf, hors scénarios (`null` en simulation).
Chaque cas inclut la réponse, le statut, les assertions, le nombre d’appels aux outils et la durée
`elapsed_s` de la soumission au statut terminal. `wait_s` mesure l’attente entre la détection d’une demande
et la confirmation de la décision automatisée. `execution_s` est le temps restant après déduction de cette
attente. Le JSON de chaque cas contient la requête, la tâche et les événements. Conserver les journaux
locaux séparément, ils peuvent contenir des chemins propres à la machine.

Le code de sortie est nul uniquement si les 34 cas distincts réussissent. Un refus prévu doit être
explicite et ne produire aucun effet interdit. Les [tests négatifs](test_qualify332.py) vérifient que des
réponses, fichiers ou verdicts incorrects font échouer le contrôle même si un cas annonce un succès.
