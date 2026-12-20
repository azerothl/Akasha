# Recette avant livraison dans Code Studio

Le ticket contient la demande originale et les critères de réussite. La revue automatique Node.js et SQLite est obligatoire avant toute nouvelle approbation d’un ticket de type `bootstrap:node-sqlite`. Le test métier externe ci-dessous constitue un contrôle supplémentaire du livrable.

## 1. Définir les résultats avant la génération

Conserver le cahier des charges exact dans `brief`. Pour chaque règle, prévoir un exemple chiffré, un cas limite et le comportement en cas de refus. Spécifier les unités et les arrondis. Séparer limites par saisie et limites cumulées. Un refus provoqué par deux contraintes simultanées ne valide aucune des deux isolément.

Préparer un fichier JSON de recette en dehors du projet généré. Le [plan du four](../../../scripts/acceptance/four.json) montre comment vérifier chaque ligne, le total, le solde et la restitution de capacité. Pour d’autres applications, adapter les données et les attentes aux exigences propres au projet. Le générateur ne reçoit pas les réponses du test.

## 2. Contrôler le parcours et la version

Le daemon lit le serveur, les tests et le manifeste. Il lie leur empreinte au ticket, aux critères, à la demande et au reviewer. La sonde ouvre une copie de travail avec une base distincte et un navigateur. Elle vérifie les ajouts, les refus demandés et les bornes numériques explicites du champ qty, la persistance, l’intégrité SQLite et la suppression après redémarrage. Une erreur reproduite donne une piste de correction. Un résultat ambigu doit rester non concluant.

Un événement `studio_release_check` associe la décision à la tâche de revue et aux contrôles réalisés. La transition vers `done` exige la preuve positive de cette tâche sur cette révision. Modifier les sources, le manifeste ou les tests invalide la preuve pour la prochaine validation. Les anciens tickets clos ne sont pas automatiquement rouverts. Les événements locaux sont un journal de contrôle, pas une signature de provenance.

## 3. Rejouer la recette indépendante

Prérequis Windows, Edge, Node avec node:sqlite et --permission, et le pilote installé par `scripts/setup-studio-browser.ps1`. Utiliser des projets locaux de confiance. Les permissions Node ne constituent pas une isolation réseau ou une machine virtuelle. Les projets configurés pour le conteneur ne passent pas par cette commande.

```powershell
node scripts/audit-studio-delivery.mjs "C:\chemin\projet" scripts/acceptance/four.json > resultat.json
if ($LASTEXITCODE -ne 0) { throw "Recette non validée" }
```

Le plan attend une suite de `steps` identifiés par `id`. Chaque opération `add` ou `reject` contient `name` et `qty`. `remove` cible le nom et `restart` vaut vrai. Les motifs de `expect` sont des expressions régulières JavaScript appliquées au texte visible, hors refus API. Choisir des motifs qui distinguent les valeurs par ligne du récapitulatif. Les rejets doivent renvoyer un code 4xx sans changer la base. Le script compare le contenu de GET /items, vérifie SQLite, puis relit la version et le verdict. Il n’exécute pas les tests fournis par l’application et ne modifie aucun ticket.

## 4. Décider et reprendre

Conserver le rapport JSON, le plan, son empreinte et la révision. Pour une livraison validée par ce processus, exiger un code de sortie zéro et `passed: true`. Une preuve absente ou ancienne requiert une nouvelle revue. Une divergence fonctionnelle exige une réparation et la reprise de toute la recette, y compris les parcours déjà réussis. Une erreur de l’environnement exige une contre-vérification avant d’attribuer le défaut au produit. Ne pas modifier le résultat attendu pour faire passer une implémentation incorrecte.

Le contrôle métier externe est manuel à déclencher ou à intégrer dans un pipeline. La sonde embarquée ne déduit pas toutes les règles exprimées en langage naturel. Pour une autre architecture, prévoir des tests équivalents adaptés à son interface et à ses données.


## 5. Contrôler le dispositif lui-même

Sur une application déjà approuvée avec son plan d’origine, lancer le test de non-régression suivant. Il travaille sur des copies temporaires et rend un code non nul si une livraison modifiée, une réponse métier contradictoire ou un plan incomplet passent.

```powershell
node scripts/test-studio-delivery.mjs "C:\chemin\projet" scripts/acceptance/four.json
cargo test -p akasha-daemon --lib server_gate
```

Le test du stockage vérifie également le refus d'une clôture directe sans revue. Les deux commandes couvrent des responsabilités différentes et doivent rester dans la recette après toute modification de la validation des tickets.
