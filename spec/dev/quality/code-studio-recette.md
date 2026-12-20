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

## Livraison locale après validation

Pour les tickets Node et SQLite à serveur unique, le développeur exécute un contrôle navigateur après les contrôles mécaniques. Les erreurs observées alimentent la reprise avant la revue. Le modèle peut proposer jusqu’à huit remplacements exacts sur la version lue. Un extrait absent, ambigu ou en conflit invalide le lot entier et permet une nouvelle tentative avec le fichier complet.

Fournir un plan indépendant du code généré et un dossier de sortie inexistant dont le parent existe.

```powershell
node scripts/audit-studio-delivery.mjs "C:\chemin\projet" scripts/acceptance/four.json "C:\Livraisons\Four"
```

Le troisième argument active l’export en ligne de commande. Le dossier contient les sources contrôlées, le test, le plan, le rapport et un lanceur Windows. Aucune base du projet n’est copiée. Vérifier le contenu du plan avant partage. Avec Node.js 22.13 ou supérieur, lancer Lancer.cmd, ouvrir le lien indiqué puis arrêter avec Ctrl+C. Pour la recette, travailler sur une copie et vérifier la persistance après redémarrage. Ces contrôles ne couvrent que les règles exprimées par les scénarios.

## Reprise après interruption du daemon

Tester dans un répertoire de données isolé avec le Kanban activé. Conserver les identifiants de tâche et de ticket, le nombre de tâches, les opérations et la consommation du budget avant chaque interruption.

- Interrompre le daemon pendant un appel au modèle. Au retour, vérifier la succession des événements studio_restart_interrupted et studio_restart_resumed sur le même identifiant et la conservation de la demande d’origine. Pour une réparation planifiée, contrôler aussi le maintien de la clé de budget par projet, ticket et rôle.
- Pour une tâche en attente sans point de reprise ni effet, vérifier la création d’une seule tâche de remplacement liée au ticket. Elle doit suivre les contrôles ordinaires du Kanban.
- Dans une copie de test, simuler une opération commencée sans résultat enregistré. Le projet reste suspendu pour vérification manuelle. Aucune nouvelle écriture ni nouvelle tâche ne doit apparaître.
- Vérifier le résultat final sur une copie de chaque serveur avec les plans indépendants dans scripts/acceptance. Les plans tirages, navettes et reliure couvrent respectivement les paliers, les arrondis par ligne et les lots complets. Ils ne sont jamais fournis au modèle.

Une reprise automatique du même point interrompu est tentée au plus une fois par tâche et par démarrage. Les conditions de version des fichiers, de périmètre et de budget restent applicables.

## Mesurer le premier essai et les corrections du reviewer

Utiliser des projets vides et conserver le même modèle. Ne fournir au générateur que le texte de la demande. Pour chaque projet, compter séparément les propositions avant écriture, les fichiers réellement écrits et les demandes de correction après revue.

- Le premier événement studio_candidate_started marque la première proposition exécutable. Une réponse du modèle mal formée peut précéder cet événement. Compter aussi les appels au modèle.
- Un événement studio_candidate_rejected signale un échec en environnement temporaire. Aucun succès au premier jet ne doit être compté si une proposition a été rejetée. Le meilleur brouillon local est conservé en mémoire pendant la tâche. Les corrections restent soumises à la version du fichier réel.
- Après studio_candidate_checked, vérifier la première écriture effective et la comparer au fichier final. Une écriture reste soumise aux permissions et au contrôle de version. Rejouer les tests métier indépendants sur les deux si elles diffèrent.
- Pour des montants par ligne identifiables, la première estimation de la revue reçoit seulement la demande et les entrées. Le verdict suivant reçoit les observations. Si les contrôles exécutables étaient tous au vert, les deux estimations doivent concorder pour autoriser le changement d’un montant observé. L’autorisation ne vaut que pour la ligne, la quantité et les deux montants concernés. Un accord entre deux appels au même modèle reste faillible.
- Quand la capacité et la quantité utilisent explicitement la même unité et que la limite est atteignable en cinq ajouts au plus, la sonde vérifie le remplissage exact puis tente une entrée supplémentaire via HTTP. Pour les conversions et règles métier, les plans indépendants restent nécessaires.

Une validation complète exige une revue liée à la révision actuelle et une recette indépendante. Conserver les échecs de campagne même si une génération ultérieure passe.

### Génération des règles de calcul pour le modèle Node.js et SQLite

Sur une amorce vide reconnue, le générateur local peut isoler les règles de calcul par entrée. Le modèle fournit la fonction JavaScript `rules(qty)`. Le fichier commun `api_llm_loop/collection.mjs` apporte le serveur HTTP, la persistance SQLite, le formulaire, la liste et les totaux. Le modèle fournit les unités, les prix, les quantités consommées, les limites et les mesures intermédiaires. Le serveur valide les entrées et effectue la lecture de capacité et l’insertion dans une transaction. Une demande qui sort de ce contrat peut revenir à la génération classique.

Ce chemin vise une collection de noms uniques et de quantités entières avec plafond cumulé et prix par entrée. Il ne valide pas les applications à plusieurs tables, les comptes utilisateurs ou les workflows complexes. Pour une réparation, les deux parties fixes du fichier doivent correspondre à la version embarquée. Un changement extérieur au bloc de règles désactive ce remplacement ciblé. Le contrôle de version avant écriture et les tests sur copie restent actifs.

Utiliser les plans `festival`, `lithographies` et `tissage` dans `scripts/acceptance`. Soumettre uniquement le champ `brief` depuis la création de projet. Vérifier séparément le nombre de demandes au modèle, les candidats rejetés, le résultat de la revue et la recette indépendante après redémarrage. Pour tester une réparation, utiliser une copie isolée, rendre les règles incohérentes et comparer les parties fixes avant et après. Conserver les originaux.

### Dossiers privés avec historique et transitions

Le modèle de projet Node.js et SQLite dispose d’un parcours spécialisé pour les demandes en français avec inscription locale, premier compte responsable, membres et quantité entière. Décrire le rôle de chaque transition et les alternatives. Le modèle local produit le titre, la référence, l’unité, les bornes, l’état initial et les transitions. Les mêmes fonctions HTTP et SQLite servent tous les projets de cette famille. Les dossiers ont un propriétaire et un numéro de version. Chaque changement accepté ajoute un événement dans la même transaction. Les dossiers privés sont accessibles via la session. Le catalogue public de compatibilité reste vide.

Ces exemples sont conçus pour une machine locale de confiance. Inscrire immédiatement le premier responsable sur une base neuve. L’inscription est ouverte et le premier compte n’exige aucune invitation. Les mots de passe utilisent scrypt avec un sel aléatoire par compte. Les sessions restent en mémoire, expirent après une heure et sont perdues au redémarrage. Le serveur écoute en HTTP sur 127.0.0.1. Ne pas publier sur le réseau. Les cookies sont nommés par port pour éviter les collisions de noms. Les ports ne constituent pas une frontière de sécurité entre services sur un même hôte. Il n’y a ni limitation de fréquence, ni récupération de mot de passe, ni provisionnement de rôles personnalisés.

Tester à partir des plans `scripts/acceptance/workflow-1.json`, `workflow-2.json` et `workflow-3.json`. Déposer uniquement le texte de `brief` dans le formulaire de création. Le contrat de génération prend en charge deux rôles et deux à douze transitions. Le test indépendant attend un parcours principal suivi d’une branche alternative en dernière position dans le plan. Les transitions du projet peuvent être rendues dans un ordre différent.

```powershell
node scripts/audit-studio-workflow.mjs PROJET scripts/acceptance/workflow-1.json capture.png
node scripts/audit-studio-delivery.mjs PROJET scripts/acceptance/workflow-1.json DOSSIER_NEUF
```

Le premier test utilise trois sessions et une copie du serveur, compare les actions au plan, contrôle les refus, le journal et le redémarrage. Le second contrôle aussi la preuve de revue liée à la révision avant export. Les bases des essais et les comptes créés restent hors des livraisons.

Le reviewer compare les transitions sans tenir compte de leur ordre dans le JSON. Pour une demande structurée, employer des phrases de la forme « Référence : libellé. Valeur : unité de 1 à 20. Parcours : créé puis soumis par le membre puis validé par le responsable. Alternative : soumis vers refusé par le responsable. » La sonde reconstruit ces règles depuis la demande initiale et les compare à la configuration réellement chargée. En dehors de cette forme, le reviewer extrait le parcours sans voir celui du serveur. L’accord sur les transitions ne remplace ni les contrôles d’exécution, ni le verdict explicite lié au fichier lu.
