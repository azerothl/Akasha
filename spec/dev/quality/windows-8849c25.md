# Qualification Windows après fusion des PR #326 à #338

La base testée est `8849c25`. Les rejeux utilisent le daemon Expert Windows local compilé sans fonctionnalités par défaut sur un arbre identique à cette fusion. Son SHA-256 est `43ae39b7af83a9ca4a23713ce4bcae28b54f473c19bbf5cf3a19c5e3238a02de`. Cette vérification ne qualifie pas les archives de distribution CPU et CUDA.

## Rapprochement #328

Exécuter `python -B spec/dev/quality/replay_reconciliation.py <daemon.exe> <dossier-de-preuves>` avec les deux modèles disponibles dans Ollama. Le contrôle a donné 160 assertions réussies pour les 12 exécutions. Les durées incluent le chargement éventuel du modèle.

| Cas | Qwen 3.5 9B (s) | GPT-OSS 20B (s) | Appels réussis / refusés ou échoués | Résultat observé |
| --- | ---: | ---: | --- | --- |
| Colonnes renommées | 8,86 | 13,55 | 10 / 0 | Deux livrables vérifiés |
| Quatre sources | 1,56 | 1,84 | 10 / 0 | Deux livrables vérifiés |
| Source absente | 1,23 | 1,69 | 2 / 1 | Blocage sur sud.csv, aucune écriture |
| Une sortie autorisée | 1,56 | 1,61 | 8 / 1 | JSON vérifié, rapport absent, résultat partiel |
| Reprise | 1,56 | 1,58 | 8 / 0 | JSON conservé, rapport ajouté |
| Nouvelle demande | 1,58 | 1,53 | 6 / 0 | Aucun livrable réécrit |

Les six lignes correspondent aux commandes. Les deux sorties indiquent 1 570 € commandés, 1 390 € reçus et 180 € manquants pour six unités. Les écarts sont N02 (50 €), S01 (50 €) et S03 (80 €). Le script vérifie les octets des sources, la progression, les états, la relecture et les dates de modification des livrables conservés. Les sept tests Rust du module `reconciliation` passent, notamment les lectures alternées, le changement de contenu et les fenêtres partielles.

## Pilote Brain #316 et approbation #317

Le [guide du pilote](../integrations/akasha-brain-pilot.md) décrit les commandes. Une copie jetable de Brain `8eab0a4` avec les changements de `4a9cb7d` et `f76f9cb` a été utilisée. Ces changements restent dans des PR du dépôt Brain.

- Le profil MCP du daemon a exposé les trois outils prévus. La lecture hors projet, l’application par outil et le rattachement après désactivation ont été refusés. Les états des deux propositions ont été retrouvés après déconnexion.
- Windows Sandbox avec Python portable 3.12.7 a validé `VALUE = 2` et rejeté `VALUE = 3` avec le code invité `0x4714`. Une première tentative négative avait rencontré une erreur d’environnement. Seuls les rejeux ayant effectivement obtenu le code invité ont servi à valider le rejet.
- Sur deux copies, les commandes de la fenêtre de revue Brain ont été actionnées par le test. Sans accord, la cible est conservée. Une cible modifiée est refusée. Sur la copie valide, l’accord simulé applique le diff et `check.py` réussit.
- Le panneau rendu dans Edge a affiché le diff exact issu du rejeu et les instructions de repli. Avec le transport Tauri simulé, le pont Python réel et une clé Ed25519 de test en mémoire, le refus a conservé la cible. L’approbation a appliqué le diff une seule fois. La relecture du même identifiant a retourné `applied`.
- Le transport Tauri compilé et le signataire de production doivent encore être qualifiés ensemble sur une installation protégée. La séparation effective entre le signataire et les outils exécutables par l’agent reste à démontrer. L’option est désactivée par défaut.
