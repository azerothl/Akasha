# Akasha

[![License](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)

Akasha vous aide à **comprendre vos documents**, **préparer des actions à partir de vos notes** et **suivre les sujets qui vous intéressent**. Chaque réponse documentaire renvoie aux passages du fichier original ; les actions et dates sont vérifiées avant enregistrement.

La **préversion Windows 0.13.0-beta.1 pour particuliers** propose deux paquets CPU et NVIDIA : [premier lancement, démonstration et limites](spec/consumer-beta-windows.md). Modèles locaux par défaut, mémoire long terme et sauvegardes chiffrées. Conversations, notes et documents importés restent hors du chiffrement applicatif pendant la bêta.

**Candidat technique : le pilote avec données personnelles n’est pas encore ouvert.** La diffusion attend les qualifications Windows sans GPU, NVIDIA, du paquet et de la restauration sur un autre compte. [Preuves et contrôles restants](spec/dev/quality/CONSUMER_BETA_DELIVERY.md).

L’édition de développement conserve orchestration d’agents spécialisés, multi-canaux, coffre et routeur LLM. Les instructions de compilation et de configuration suivent ci-dessous.

**Vision et principes** : [spec/00_vision.md](spec/00_vision.md)

---

## Sommaire

- [Prérequis](#prérequis)
- [Structure du projet](#structure-du-projet)
- [Démarrage rapide](#démarrage-rapide)
- [Interfaces](#interfaces)
- [Configuration](#configuration)
- [Documentation](#documentation)
- [Phases (état d’avancement)](#phases-état-davancement)
- [Licence](#licence)

---

## Prérequis

- **Rust** 1.70+ ([rustup](https://rustup.rs))
- **Node.js** 18+ et npm (pour l’UI Tauri)
- **Tauri CLI** (installé via npm dans `apps/akasha-ui`)
- **Modèles locaux** : à l’init, choix entre **Ollama** (GPU, nombreux modèles) et **modèles locaux Akasha** (Qwen3 0.6B, Baguettotron intégrés). Voir [spec/user_guide.md](spec/user_guide.md).

**Utilisateurs sans Rust (binaires tout prêts)** : téléchargez l’archive pour votre OS depuis la page **Releases** du dépôt, décompressez, puis lancez `akasha init` puis `akasha start`. Voir [spec/distribution.md](spec/distribution.md).

---

Voir le [guide de generation locale d'images](docs/create-image.md).

## Structure du projet

```
akasha/
├── crates/
│   ├── akasha-core/         # Types partagés, Event Envelope, Spec Loader, sécurité
│   ├── akasha-embedded-llm/ # POC : LLM intégré (Qwen3 0.6B ou Baguettotron 321M) — onboarding, diagnostics, conversation ; WSL2 recommandé sous Windows
│   ├── akasha-embeddings/   # Embeddings locaux (fastembed/ONNX, modèle porté par l’app)
│   ├── akasha-store/        # SQLite (tâches, mémoire long terme), log immuable
│   ├── akasha-calendar/     # Calendrier, schedules, wakeups, exceptions
│   ├── akasha-vault/        # Secrets (keyring OS + fichier chiffré)
│   ├── akasha-tools/        # Outils machine (fichiers, commandes, diff, conteneur), politique
│   ├── akasha-plugin-api/   # Plugin API (channel, tool, skill, manifest)
│   ├── akasha-plugin-host/  # Sandbox WASM (Wasmtime)
│   ├── akasha-llm/          # LLM Router (classifier, providers, fallback, métriques)
│   ├── akasha-rag/          # RAG : spec + runbooks, retrieval
│   ├── akasha-cluster/      # Mode cluster : NATS, élection de leader, mTLS
│   ├── akasha-daemon/       # Daemon 24/7, API, agents, canaux, plugins, skills
│   ├── akasha-cli/          # CLI : start, stop, doctor, vault, config, router, plugin, init, tui
│   ├── akasha-tui/          # Interface terminal (7 onglets : Chat, Retours planifiés, Routeur, Doc, Tâches, Calendrier, Mémoire)
│   ├── akasha-workspace-graph/ # Graphes de connaissance projet (indexation, recherche)
│   └── akasha-evals/        # Suite d’évals (sécurité, runbooks, hallucinations)
├── apps/
│   └── akasha-ui/           # Application Tauri (React + TypeScript)
├── spec/                    # Spécifications, guide utilisateur, runbooks
└── docs/                    # Point d’entrée vers la doc (voir spec/ et guide)
```

---

## Démarrage rapide

```bash
# 1. Build
cargo build
# Binaires : target/debug/akasha (CLI), target/debug/akasha-daemon

# Sous Windows : si la liaison du daemon échoue (ort_sys / ONNX Runtime), compiler sans la mémoire long terme :
#   cargo build -p akasha-daemon --no-default-features
#   cargo build -p akasha-cli -p akasha-tui
# Pour avoir la mémoire long terme sur Windows : utiliser WSL2 ou voir spec/06_memory_model.md (§ Mémoire long terme sur Windows).

# 2. Premier lancement (recommandé)
.\target\debug\akasha.exe init
# Configure LLM (Ollama/OpenAI/OpenRouter), vault, connecteurs ; crée llm_router.yaml, connectors.env
# En fin de wizard : option d'installer les services Docker (Ollama, TTS/STT, BitNet) depuis akasha-models
# Ou plus tard : akasha services install --ollama --voice --bitnet (voir AKASHA_MODELS_DIR)

# 3. Démarrer le daemon
.\target\debug\akasha.exe start
# ou en premier plan (logs visibles) :
.\target\debug\akasha.exe start --foreground

# 4. Vérifier
.\target\debug\akasha.exe doctor
.\target\debug\akasha.exe doctor --advice   # conseil basé sur les runbooks + LLM (daemon requis)
```

**Arrêter** : `akasha stop`

**État et instances locales** :

```powershell
akasha status                    # état du daemon configuré, sans le démarrer
akasha info                      # alias de status
akasha status --port 4000 --json  # autre port ; sortie exploitable par script
akasha daemon list               # PID, parent, superviseur, mémoire, exécutable
akasha daemon list --json        # inventaire local (même si l'API est bloquée)
akasha daemon kill 12345         # arrêt forcé d'une instance précise
```

`status` utilise le port explicite, puis `AKASHA_PORT` dans le shell ou `akasha.env`, puis 3876. Il renvoie un code de sortie non nul si le daemon est inaccessible. Les versions récentes du daemon exposent aussi leur PID, version, durée de fonctionnement, dossier de données et état dégradé dans `GET /api/status` ; les anciennes versions peuvent seulement répondre `status: ok`.

`daemon list` interroge les processus locaux ; sous Windows, il indique aussi les ports d'écoute accessibles. `daemon kill` vérifie le PID, le chemin et l'identité de l'instance avant l'arrêt. Lorsqu'un superviseur Akasha est associé, il est arrêté avant son daemon pour éviter une relance automatique. Un PID étranger ou une identité inaccessible est refusé. L'arrêt est forcé et peut interrompre le travail en cours. `akasha stop` conserve son comportement global (toutes les instances Akasha locales), mais utilise désormais cette vérification plutôt qu'une terminaison par nom d'image ou recherche de texte.
Le dossier persistant est `%USERPROFILE%\akasha` sous Windows, ou `~/akasha` sous Linux/macOS. `AKASHA_DATA_DIR`, lorsqu'il est défini **dans l'environnement avant le lancement**, permet de choisir un autre dossier absolu ; `~/...` et `~\...` sont développés vers le dossier utilisateur. Les chemins relatifs et les valeurs vides sont refusés. Le CLI transmet le même chemin absolu au superviseur, au daemon et aux modèles embarqués ; Pour compatibilit�, une ancienne ligne `AKASHA_DATA_DIR` du profil par d�faut est lue une seule fois au d�marrage et normalis�e ; les fichiers du dossier final ne peuvent pas d�clencher une nouvelle redirection. `GET /api/config` expose le dossier réellement utilisé dans `data_dir`.

Une ancienne version pouvait transmettre littéralement `AKASHA_DATA_DIR=~\akasha` depuis `akasha.env` et créer un dossier `~\akasha` sous le répertoire de lancement. Si l'historique semble vide après une mise à jour, vérifier d'abord le dossier utilisé : ne pas supprimer ni fusionner automatiquement les bases existantes. Relancer avec le bon chemin absolu permet de réutiliser leurs données.

**Toujours actif (one-command)** : `akasha up` démarre le daemon si nécessaire puis vérifie l’état via `/api/status`.

**Chemins** : `akasha paths` affiche le répertoire de données et les fichiers de config (utile sous WSL).

Détail de l’onboarding : [spec/onboarding.md](spec/onboarding.md).

---

## Interfaces

### Interface terminal (TUI)

```bash
cargo build -p akasha-cli -p akasha-tui
akasha tui
```

- **Onglets** : Chat, **Retours planifiés** (réponses des tâches récurrentes / planifiées), Routeur (métriques LLM), Doc (guide servi par le daemon), Tâches, Calendrier, Mémoire.
- **Chat** : envoi de messages au daemon ; réponses via l’orchestrateur (ack immédiat, traitement en arrière-plan). Défilement : ↑↓, PgUp/PgDn, Home/End.
- **Commandes slash** (dans le chat, identiques en TUI et Tauri) : `/help`, `/status`, `/doctor`, `/advice`, `/embedded`, `/embedded reload`, `/metrics`, `/models`, `/models list`, `/models set CATÉGORIE PROVIDER MODÈLE`, `/routes`, `/config list` / `get` / `set`, `/vault list`, `/plugins`, `/reload`, `/skills reload`, `/skills uninstall <nom>`, `/restart`, `/task create "msg"`, `/schedule create` / `delete`, `/stop TASK_ID`, `/cancel TASK_ID`, `/newsession`. Liste complète : taper `/help` dans le chat.
- **Commandes cross-channel (Telegram)** : `/status`, `/budget`, `/permissions` (`ask_me` / `allow_all`), `/memory`, `/tasks`, en plus de `/akasha`.
- **Raccourcis** : Tab = changer d’onglet ; R = rafraîchir (Routeur, Retours planifiés ou liste des tâches selon l’onglet) ; Échap / Ctrl+Q = quitter. **Tâches** : ↑/↓ pour sélectionner, D = filtrer les racines. **Mémoire** : / ou S = recherche, G = vue graphe, D ou Suppr = supprimer une entrée long terme. Détail : [docs/user_guide_final.md](docs/user_guide_final.md) § 6.

### Interface web (Tauri)

```bash
cd apps/akasha-ui
npm install
npm run tauri dev
```

- Connexion au daemon sur le port **3876** (`AKASHA_PORT`).
- **Onglets** : Chat, **Retours planifiés**, Routeur, Documentation, Tâches, Calendrier, Mémoire, Paramètres.
- Mêmes commandes slash que la TUI dans le champ de chat. Raccourcis **1–8** pour changer d’onglet lorsque le focus n’est pas dans un champ de saisie.

### Flux des demandes (orchestrateur)

L’utilisateur ne parle qu’à l’**orchestrateur**. À chaque message (TUI, Web ou canal) :

1. Le daemon renvoie immédiatement « Je prends en compte votre demande » avec un `task_id`.
2. La demande est déléguée à l’agent adéquat (ex. conversation/LLM) de façon **non bloquante**.
3. La réponse finale est affichée dans le Chat (ou le canal) lorsque la tâche est terminée.

Feuille de route agents/outils/skills : [spec/33_agents_tools_orchestrator_skills.md](spec/33_agents_tools_orchestrator_skills.md).

---

### Démarrer Rbitnet depuis Akasha

Dans **Plus d’outils → Cookbook → Modèles**, cliquez sur **Télécharger et démarrer Rbitnet**.
Akasha vérifie le SHA-256 de l’archive [v0.3.2](https://github.com/azerothl/Rbitnet/releases/tag/v0.3.2)
et réutilise ensuite le moteur installé dans `~/akasha/runtimes/rbitnet/v0.3.2/`.

- **Windows x64 avec NVIDIA**. Akasha sélectionne le paquet CUDA (474 Mo) si `nvidia-smi`
  indique une capacité de calcul d’au moins 7.5 sur le premier GPU et un pilote compatible
  CUDA 13.3 ou ultérieur. Les DLL accompagnent le moteur dans `cuda-win64/`.
  Voir les [prérequis Windows](https://github.com/azerothl/Rbitnet/blob/v0.3.2/docs/WINDOWS_CUDA.md).
- **CPU**. Akasha utilise la commande installée ou celle du `PATH` si la détection échoue
  ou si vous lancez le démon avec `RBITNET_BACKEND=cpu`. Le téléchargement CPU est disponible
  sous Windows et Linux x86-64 et macOS Apple Silicon.

Laissez **Utiliser pour le chat** coché pour télécharger le modèle et son tokenizer depuis
Hugging Face. Akasha vérifie leurs empreintes SHA-256, puis réutilise les fichiers sous
`models/rbitnet/`. La sélection dépend de la VRAM libre du premier GPU CUDA au lancement.

| Ressources disponibles | Modèle | Téléchargement | Calcul |
| --- | --- | --- | --- |
| Au moins 12 Gio de VRAM libre et 32 Gio de RAM totale | [Qwen4 35B A3B UD-IQ2_XXS](https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF) | 23,41 Go | CUDA hybride |
| Sinon, au moins 8 Gio de VRAM libre | [Llama 3.2 3B Instruct Q4_K_M](https://huggingface.co/unsloth/Llama-3.2-3B-Instruct-GGUF) | 2,04 Go | CUDA |
| 4 à moins de 8 Gio de VRAM libre | [Llama 3.2 1B Instruct Q4_K_M](https://huggingface.co/unsloth/Llama-3.2-1B-Instruct-GGUF) | 825 Mo | CUDA |
| Moins de 4 Gio de VRAM libre ou CUDA indisponible | Llama 3.2 1B Instruct Q4_K_M | 825 Mo | CPU |

Ces seuils sont des estimations. Vous pouvez choisir un modèle plus léger avant le démarrage.
Pour Qwen4, Akasha vérifie l’espace disque, télécharge les deux parties GGUF et le
[tokenizer compatible](https://huggingface.co/Qwen/Qwen4-35B-A3B/tree/main/tokenizer-compat),
puis vérifie à nouveau la VRAM libre. Le Cookbook affiche la progression du transfert.
En cas de coupure pendant le téléchargement d’un modèle, Akasha tente jusqu’à dix
reprises par fichier pendant la même installation. Le serveur doit confirmer la
plage d’octets demandée. Le délai total reste limité à 90 minutes par fichier.

Si vous fermez Akasha pendant le transfert, relancez l’application avec le même
profil. Le Cookbook se rouvre et reprend automatiquement l’installation avec le
modèle choisi. Les fichiers `.part` sous `models/rbitnet/` conservent les octets
déjà écrits. Akasha les relit pour reconstruire le calcul SHA-256 avant de demander
la suite à Hugging Face. Le compteur peut donc progresser pendant cette relecture.
Seuls les fichiers complets dont l’empreinte est correcte sont installés.
Si le stockage local de l’interface a été effacé, relancez le même modèle depuis
le Cookbook pour réutiliser les fragments présents sur disque.

Pendant le téléchargement, Akasha enregistre une empreinte SHA-256 tous les 16 Mio
dans un fichier `.part.sha256`. Au redémarrage, si un bloc a changé, Akasha conserve
les blocs précédents et reprend au début du premier bloc endommagé.
Le dernier bloc incomplet et les anciens fragments sans empreinte sont couverts par
la vérification finale du fichier. Si celle-ci échoue, Akasha retélécharge une fois
le fichier concerné depuis le début. Un second échec bloque son installation.
Akasha utilise un format compact pour respecter la limite de 8 192 tokens de Rbitnet pour Llama.
Une fois le serveur prêt, Akasha définit Rbitnet comme modèle principal de
`conversation` dans `llm_router.yaml`. Sur un profil neuf, vous pouvez décocher
**Utiliser aussi pour les tâches système** pour conserver le modèle interne du sélecteur.
Cliquez sur **Ouvrir le chat** et envoyez votre premier message.
Lors d’un arrêt normal, Akasha ferme le serveur Rbitnet qu’il a lancé.
Au démarrage suivant, il tente de relancer le modèle local si une route principale
l’utilise toujours et si le serveur et les poids sont encore installés.
Une nouvelle installation interrompue garde la priorité sur l’ancien modèle.
Si la VRAM disponible a diminué, Akasha conserve le modèle installé et peut
l’exécuter sur CPU. Pour Qwen4, ce repli requiert au moins 32 Gio de RAM
et peut être sensiblement plus lent.
En cas de fichiers manquants, relancez l’installation depuis le Cookbook.


Pour utiliser vos propres poids, configurez `RBITNET_MODEL` et `RBITNET_TOKENIZER`
avant de lancer le démon. La présence de `RBITNET_MODEL` ou de `RBITNET_MODEL_REGISTRY`
désactive la proposition automatique. Le bouton de démarrage utilise l’adresse locale
de `providers.bitnet.base_url` (par défaut `http://127.0.0.1:8080`) et reste masqué
pour un serveur distant.

Pour configurer Qwen4 35B A3B manuellement, placez les deux fichiers GGUF UD-IQ2_XXS dans le même dossier.
Définissez `RBITNET_MODEL` sur le premier fichier et `RBITNET_TOKENIZER` sur
`tokenizer-compat/tokenizer.json`. Choisissez `RBITNET_BACKEND=cpu` ou
`RBITNET_BACKEND=hybrid` pour le [profil CUDA hybride de la v0.3.2](https://github.com/azerothl/Rbitnet/blob/v0.3.2/docs/WINDOWS_CUDA.md#qwen4-35b-a3b).
Le modèle Qwen4 dispose
de 2 048 tokens de contexte dans ce moteur. Akasha limite la réponse du chat à 512 tokens.

## Configuration

| Variable | Description | Défaut |
|----------|-------------|--------|
| `AKASHA_PORT` | Port du daemon | 3876 |
| `AKASHA_DATA_DIR` | Répertoire de données (vault, plugins, config) — shell / `akasha start` ; ignorée dans `akasha.env` | %USERPROFILE%\akasha (Windows) / ~/akasha (Linux/macOS) |
| `AKASHA_LOG` | Niveau de log (trace, debug, info, warn, error) | info |
| `AKASHA_MAX_RESPONSE_TOKENS` | Tokens max pour les réponses chat | 4096 |
| `AKASHA_MAX_CONTEXT_TOKENS` | Contexte max (déclenchement compaction mémoire court terme) | 8192 |
| `OLLAMA_HOST` | URL Ollama si pas de llm_router.yaml | http://localhost:11434 |
| `AKASHA_SLACK_ENABLED` | 1 = activer Slack | — |
| `AKASHA_DISCORD_ENABLED` | 1 = activer Discord | — |
| `AKASHA_TELEGRAM_ENABLED` | 1 = activer Telegram | — |
| `AKASHA_DEGRADED_MODE` | 1 = routeur limité aux providers locaux | — |
| `AKASHA_CLUSTER_ENABLED` | 1 = mode cluster (NATS) | — |
| `NATS_URL` | URL NATS (cluster) | nats://127.0.0.1:4222 |

**Variables persistantes** : `akasha config env set KEY [value]` écrit dans `data_dir/akasha.env`, chargé au démarrage du daemon. Voir aussi `akasha config env list`, `get KEY`.

**Fichiers principaux** :

- **llm_router.yaml** (data_dir ou racine) : providers (Ollama, OpenAI, OpenRouter, akasha_embedded), modèles par type de tâche. Par défaut le routeur utilise le modèle embarqué (akasha_embedded/default). Exemple : [spec/llm_router.example.yaml](spec/llm_router.example.yaml). Depuis la TUI : `/models set CATÉGORIE PROVIDER MODÈLE` pour changer à chaud.
- **connectors.env** : activation des canaux ; chargé par `akasha start`.
- **akasha.env** : variables persistantes (config env).
- **tools_policy.yaml** (data_dir, optionnel) : politique des outils machine (chemins/autorisations). Exemple : [spec/tools_policy.example.yaml](spec/tools_policy.example.yaml).
- **voice_router.yaml** (data_dir, optionnel) : TTS/STT — URLs des services synthèse et transcription ; active le bouton message vocal dans l’interface web quand STT est configuré. Exemple : [spec/voice_router.example.yaml](spec/voice_router.example.yaml).

Liste complète des commandes et options : [spec/user_guide.md](spec/user_guide.md) (également accessible dans la TUI et l’UI web via l’onglet Doc).

---

## Documentation

| Document | Contenu |
|----------|---------|
| [spec/README.md](spec/README.md) | Index des spécifications et de la doc technique |
| [spec/00_vision.md](spec/00_vision.md) | Vision et principes du projet |
| [spec/user_guide.md](spec/user_guide.md) | **Guide utilisateur** : commandes, config, interfaces, slash, canaux |
| [spec/onboarding.md](spec/onboarding.md) | Premier lancement pas à pas |
| [spec/33_agents_tools_orchestrator_skills.md](spec/33_agents_tools_orchestrator_skills.md) | Feuille de route agents, outils machine, skills, conteneur, UI |
| [spec/runbooks/](spec/runbooks/) | Runbooks (diagnostic, redémarrage daemon) |
| [docs/user_guide.md](docs/user_guide.md) | Renvoi vers le guide complet (spec + API) |
| [spec/feature_evolution_tracking.md](spec/feature_evolution_tracking.md) | **Registre des fonctionnalités** (statuts impl + doc user/dev, preuves de release) |

Quand le daemon tourne, le guide utilisateur est servi en markdown via **GET /api/docs** (onglet Doc de la TUI et de l’UI web).

**Versions** : [derniere stable publiee](https://github.com/azerothl/Akasha/releases/latest) et [notes de version](docs/user/nouveautes.md).

---

## Phases (état d’avancement)

- **Phase 0** — Workspace, Spec Loader, Event Envelope, CLI start/stop/doctor, Tauri skeleton, daemon + healthcheck ✅  
- **Phase 1** — Watchdog, crash loop detection, SQLite tâches, log append-only ✅  
- **Phase 2** — Main Agent (ack &lt; 500 ms), Orchestrator, workers, POST /api/message, GET /api/tasks/:id, event bus ✅  
- **Phase 3** — Vault (keyring + fichier chiffré), RBAC, redaction, prompt injection, trust store, CLI vault ✅  
- **Phase 4** — Canaux Slack, Discord, Telegram (slash / commande, vault, polling tâche) ✅  
- **Gouvernance Telegram** — Pairing code, pending approvals, rôles admin/member, promote/demote/remove/reset via API et CLI `akasha telegram ...` ✅
- **Phase 5** — Plugin API, sandbox WASM, registre, réputation, CLI plugin ✅  
- **Phase 6** — LLM Router (classifier, Ollama/OpenAI/OpenRouter, fallback, métriques, mode dégradé) ✅  
- **Phase 7** — Cluster NATS, élection de leader, mTLS optionnel, réplication log ✅  
- **Phase 8** — RAG (spec + runbooks), doctor --advice, evals (sécurité, runbooks, hallucinations) ✅  
- **Phase 9** — Polish UI : TUI (Chat, Routeur, Doc, slash), UI Tauri (Chat, Routeur, Doc, Paramètres), commandes slash ✅  
- **Agents / outils / skills** — Orchestrateur seul point d’entrée, délégation non bloquante, outils machine (akasha-tools), politique, skills chargeables, conteneur pour code, API /api/router/models, GET /api/tasks, /api/tasks/:id/events. Voir [spec/33_agents_tools_orchestrator_skills.md](spec/33_agents_tools_orchestrator_skills.md). ✅
- **Voix (TTS/STT)** — Synthèse et transcription via services HTTP externes (voice_router.yaml) ; outils `speech_synthesize` / `speech_transcribe` ; API `/api/voice/status`, `/api/voice/tts`, `/api/voice/stt` ; bouton message vocal dans l’interface web lorsque STT est configuré ; réponse en texte + audio si la question est envoyée en vocal (TTS configuré). Voir [spec/35_configuration_reference.md](spec/35_configuration_reference.md) et [akasha-models/README.md](akasha-models/README.md). ✅
- **Mémoire** — Court terme (session, compaction par résumé LLM), long terme (SQLite `memory.db`, embeddings **portés par l’app** via `akasha-embeddings` / fastembed, pas d’app tierce), promotion automatique des résumés, récupération par similarité. Voir [spec/06_memory_model.md](spec/06_memory_model.md). ✅

---

## Licence

Ce projet est publié sous [Apache License, Version 2.0](LICENSE).
