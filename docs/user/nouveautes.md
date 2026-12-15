## Nouveautés 0.13.0

- **Tâches longues** : les étapes intermédiaires, fichiers produits et décisions humaines sont mieux pris en compte lors de la reprise d’une tâche.
- **Chat** : meilleur suivi des demandes courtes, des approbations en attente et des actions réellement vérifiées.
- **Akasha Brain** : une intégration locale facultative permet de consulter des propositions et de décider de leur application. Akasha Brain reste un projet séparé.
- **Windows** : deux paquets, CPU et NVIDIA CUDA.

---

## Nouveautés 0.12.1

- **Modules complémentaires** : le catalogue présente les modules Akasha disponibles, leurs prérequis et leur état d’installation ; Code Studio peut être lancé depuis l’application. Une skill explique aussi aux agents comment concevoir un module intégrable à Akasha.
- **Modèles gratuits** : catalogue actualisé automatiquement et routage strict vers des modèles compatibles sans coût déclaré. Tant que le mode gratuit est activé, Akasha bloque les routes payantes au lieu de s’y rabattre.
- **Contexte Ollama** : meilleure détection de la taille de contexte réellement allouée et découpage des sources trop volumineuses.
- **Fiabilité du chat** : correction de dialogues de réponse humaine obsolètes ou dont l’échec restait silencieux.
- **Mises à jour Windows** : sélection des composants à mettre à jour avec confirmation explicite ; améliorations des diagnostics de publication et de démarrage desktop Linux/macOS.

---

## Nouveautés 0.12.0

- **Code Studio et Kanban** : les demandes de développement sont suivies par des tickets liés au projet. Le daemon peut planifier les phases, dispatcher les tickets prêts et conserver leur état lors d'une reprise.
- **Exécution plus vérifiable** : contrôles des effets des outils, permissions mieux limitées au projet, progression et résultats de vérification conservés. Les blocages et reprises sont présentés sans les confondre avec une tâche terminée.
- **Socle web** : création d'applications Vite, React et TypeScript strict avec dépendances verrouillées et configuration Vitest ; installation et réparation des dépendances et du build dans la boucle de travail de l'agent.
- **Fournisseurs LLM** : qualification des routes d'outils, récupération bornée après erreurs de contexte et meilleure séparation entre une erreur de modèle et une indisponibilité de service.
- **Companion LAN** : appairage protégé par un secret et authentification des appareils.
- **Recherche et maintenance** : citations de recherche mieux contrôlées, diagnostics `akasha doctor` plus fidèles et dépendances mises à jour.

---
# Nouveautés

## Nouveautés 0.11.0

- **Modèle embarqué** : le daemon expose un statut plus précis sur ce que votre modèle local prend en charge (texte, vision, preuves de compatibilité) ; le modèle CUDA proposé par défaut à l’installation reste **Qwen2.5-1.5B**, comme en 0.10.
- **Serveurs MCP** : connectez des outils externes via `mcp.json`, validez-les avec `akasha mcp validate` / `probe` / `status`, et contrôlez quels serveurs l’agent peut utiliser dans `tools_policy.yaml` (voir **Configuration**, §8bis).
- **Cockpit** : surveillez la fin d’une tâche planifiée (cron) et déclenchez un wakeup agent (Paramètres → Life layer) ; dans **Travail actif**, inspectez et annulez un arbre de sous-tâches en cours.
- **Skills** : format `SKILL.md` compatible avec akasha-os (produit distinct) — page **Extensions vs akasha-os** et exemple partagé type brief matinal.
- **Companion** : aucun boîtier ESP32 ni avatar livré avec cette version ; le daemon conserve les API réseau local (appairage, découverte) pour un futur client.

---

## Nouveautés 0.10.0

- **First-use embarqué** : wizard UI (statut, download GGUF, multi-modèle, premier message test)
- **Artefacts** : zip CPU (Candle) + CUDA / full CUDA (llama-cpp-4 + GGUF)
- **Cockpit** : Active work, modes composer, Usage 7/30 j, pin/fork/dual-pane
- **Life layer** : overnight, brief matinal Telegram, OAuth Connectors, schedules en langage naturel
- **Companion LAN** : APIs daemon (pairing / discovery) — voir la page **Companion LAN** ; le matériel ESP32 reste **non livré**


---

## Nouveautés 0.9.0

- **Workspace** : Cookbook (Modèles + Recettes), Comparer, Recherche approfondie, Notes
- **Navigation** : barre latérale par groupes (Principal, Workspace, Opérations, Données, Aide)
- **Documentation** : pages thématiques dans l'onglet Doc
- **Plugins canaux** : Matrix et CalDAV (sidecar) dans le catalogue public
- **Code Studio** : `npx akasha-code-studio@0.9.0`

---

## 14. Nouveautés depuis la version 0.7.0 (version 0.8.0)

### Mission autonome

- **Objectif périodique** : définissez une mission de fond (objectif, contexte, règles, rôles) et une fréquence de **heartbeat** ; le daemon lance des cycles d’orchestration tant que la mission est active. Rapports Markdown dans le répertoire configuré ; fichier **`autonomous_mission.yaml`** dans le data_dir.
- **Interface** : onglet **Mission** (application web / desktop) pour configurer, suivre l’activité, mettre en pause ou reprendre. API : **`GET` / `PUT /api/autonomous-mission`**, **`POST .../pause`** et **`.../resume`**, journal **`GET /api/autonomous-mission/events`**.
- **Chat aligné sur la mission** : en réutilisant le même **`session_id`** que la mission, le comportement « sans questions inutiles » du mode mission s’applique aussi aux messages du chat.

### Graphe projet et mémoire

- **Plusieurs dossiers projet** : enregistrez plusieurs **workspaces** (nom + chemin racine) ; chaque indexation produit un graphe (fichiers sous `workspace_graph/out/<id>/` dans le data_dir, dont une visualisation HTML).
- **Aide à l’agent** : l’agent reçoit automatiquement des extraits pertinents du graphe quand votre question touche des fichiers ou symboles indexés ; l’outil **`workspace_graph_search`** permet une recherche ciblée (voir la politique d’outils si vous restreignez les outils).
- **Interface** : sous Paramètres → Données → **Graphe projet**, gestion des espaces, reconstruction et ouverture du rapport HTML ; présentation des résultats de recherche en **Mémoire** améliorée.

### Profil de l’agent

- **Tutoiement / vouvoiement** : réglage explicite (formel, informel ou par défaut) pour que l’agent vous parle avec le registre souhaité.

### Fiabilité et expérience

- **Orchestration et outils** : mode **outils d’abord** renforcé lorsque la configuration l’exige — premier appel d’outil plus prévisible pour certaines tâches.
- **Réponses plus lisibles** : lorsque le modèle termine par un bloc JSON de « contrat » technique, l’interface peut n’afficher dans le résumé que la partie utile pour vous, sans ce bloc brut.
- **Suggestions de projet** : meilleure détection et suivi lorsque l’agent propose d’associer un dossier à un graphe projet.
- **`akasha doctor`** : diagnostics et **`doctor --fix`** mieux adaptés aux installations à partir du **zip** (dossier `spec`, chemins à côté des binaires).
- **Vérification de version** : le produit et le site des releases doivent afficher la même version ; en cas de bannière de mise à jour incohérente, vérifiez que vous avez bien installé l’archive correspondant à la version annoncée.

### Pour les utilisateurs avancés (ligne de commande)

- Les invites intégrées à l’agent peuvent recommander des **CLI orientés agent** (par ex. pour GitHub ou le navigateur) si vous les installez vous-même — ce n’est pas obligatoire ; Akasha conserve ses outils intégrés navigateur et `run_command` habituels.

### Rappel — nouveautés déjà présentes en 0.7.0

- Route **`orchestrator`** dans `llm_router.yaml`, livrables vérifiés sur disque, sécurité des chemins de livrables, retry ciblé, fichier de plan `.akasha/plan_<id>.md`, politique de chemins renforcée pour les fichiers, uploads RAG/contrat pièces jointes, limites sûres sur les paramètres numériques du routeur LLM.
