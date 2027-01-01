# Guide utilisateur Akasha

Ce guide s'adresse aux utilisateurs qui ont téléchargé les **binaires précompilés** d'Akasha (sans compiler l'application). Il décrit les commandes, la configuration et les interfaces disponibles. Cette documentation est affichée dans l'onglet **Doc** des interfaces lorsque le daemon est démarré depuis le dossier d'extraction contenant le dossier `docs`.

**Maintenance** : le workflow Release copie ce fichier vers `docs/user_guide.md` dans les archives. Le site public **Akasha_app** (`docs.html`, anglais) est tenu manuellement ; une checklist de synchronisation figure dans le dépôt **Akasha_app** (`docs/DOCUMENTATION_SYNC.md`).

---

## 1. Obtenir et lancer Akasha

### Téléchargement

1. Rendez-vous sur la page **Releases** du dépôt Akasha (ex. GitHub).
2. Pour une installation complète en une étape, téléchargez l'archive **« Akasha full »** correspondant à votre système (ex. `akasha-full-windows-x86_64.zip`, `akasha-full-linux-x86_64.zip`, `akasha-full-macos-x86_64.zip`). Sinon, téléchargez l'archive CLI (akasha, daemon, TUI) et, si besoin, l'archive de l'application desktop (Tauri) séparément.
3. Décompressez l'archive dans un dossier (ex. `C:\Akasha` ou `~/Akasha`).

Vous obtenez les exécutables **akasha** (ou akasha.exe), **akasha-daemon** et **akasha-tui**, le dossier **scripts** (install et setup), **docs**, un sous-dossier **spec/** (fichiers d'exemple pour la configuration), et dans le zip « full » un sous-dossier **ui** contenant l'installateur de l'application desktop.

### Installation recommandée (installeur unifié)

Après avoir extrait le zip **full** :

- **Windows** : après extraction, double-cliquez sur `INSTALL.cmd` à la racine de l’archive. Le lanceur contourne uniquement pour ce processus le blocage PowerShell des scripts non signés, sans changer le réglage permanent de Windows. Le setup vous demandera : installer l'application desktop (interface web) ? Démarrer le daemon à chaque connexion ? Il installe les binaires, lance le premier `akasha init`, démarre le daemon une fois et, si vous le souhaitez, enregistre le daemon au démarrage de Windows et installe l'app Tauri.
- **Linux / macOS** : exécutez `./scripts/setup.sh` (ou `bash scripts/setup.sh`). Mêmes choix (application desktop, daemon au démarrage). Le script installe les binaires, lance l'init, démarre le daemon une fois et, sous Linux (systemd) ou macOS (launchd), peut enregistrer le daemon pour qu'il démarre à chaque connexion.

**Redémarrage en cas de crash** : si vous avez activé le démarrage automatique, le daemon est relancé en cas d'arrêt — sous Windows via le superviseur intégré à `akasha start`, sous Linux/macOS via systemd ou launchd.

### Installation manuelle (sans setup)

**Windows (PowerShell ou CMD)**  
Ouvrez un terminal dans le dossier où vous avez extrait l'archive, puis :

```
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\install.ps1
.\akasha.exe start
```

(Optionnel : `-NoAutoStart` pour ne pas enregistrer le daemon à la connexion.)

**Linux / macOS**  
Dans un terminal, depuis le dossier d'extraction :

```bash
chmod +x akasha akasha-daemon akasha-tui scripts/*.sh
./scripts/install.sh
./akasha start
```

(Optionnel : `--no-auto-start` pour ne pas enregistrer le daemon au démarrage.)

Pour afficher l'interface en terminal : `akasha tui` (ou `.\akasha.exe tui` sous Windows).

### Prérequis

- **Modèle embarqué CPU** : le zip full CPU inclut Candle (Qwen3 0.6B) — aucun téléchargement obligatoire ; le premier appel peut être lent (1–3 min).
- **Modèle embarqué GPU (CUDA)** : archive `akasha-windows-x86_64-cuda` / `akasha-full-windows-x86_64-cuda` — pilotes NVIDIA récents ; pas de CUDA Toolkit. Téléchargez le GGUF (~1 Go) via `akasha config models embedded-download` ou l'assistant UI.
- **Ollama** (optionnel) : pour utiliser d'autres modèles locaux. Configurez-le lors de l'initialisation ou plus tard via `akasha config models set conversation ollama <modèle>`.
- **Cloud** (optionnel) : OpenAI ou OpenRouter, configurés lors de l'init (clés dans le vault ou variables d'environnement).
- **Rust** : inutile pour les binaires précompilés.
- **Node.js** (optionnel) : nécessaire seulement pour l’outil **navigateur géré** (Playwright). Les archives de release incluent le dossier `playwright-runner` à côté des exécutables ; installez [Node.js](https://nodejs.org/) (npm inclus) si vous utilisez cette fonctionnalité. Au premier lancement d’une tâche navigateur, le daemon peut exécuter `npm install` et télécharger Chromium — cela peut prendre plusieurs minutes selon la connexion. Pour désactiver l’installation automatique des dépendances Playwright, définissez `AKASHA_PLAYWRIGHT_AUTO_INSTALL=0` (variable d’environnement ou entrée dans `akasha.env`). Le diagnostic `akasha doctor` (daemon actif) indique si le runner, Node/npm et le paquet Playwright sont détectés.

**Important** : lancez `akasha start` depuis le dossier d'installation (ou après avoir ajouté ce dossier au PATH) afin que l'onglet **Doc** des interfaces affiche cette documentation.

### Modèles embarqués (CPU vs CUDA)

| Archive | Backend | Premier usage |
|---------|---------|---------------|
| `akasha-full-windows-x86_64` (et équivalents Linux/macOS) | Candle (Qwen3 0.6B) | Immédiat ; 1er appel lent (1–3 min) |
| `akasha-windows-x86_64-cuda` / `akasha-full-windows-x86_64-cuda` | llama-cpp + GPU | Télécharger le GGUF (~1 Go) : `akasha config models embedded-download` ou l'assistant UI |

Après `setup.ps1` / `setup.sh`, l'**assistant de configuration** (wizard) guide le téléchargement, le statut embarqué et un **premier message test**.

Options setup : `-DownloadEmbedded` / `-SkipEmbeddedDownload` (Windows) ou `--download-embedded` / `--skip-embedded-download` (Linux/macOS).

Si le chat affiche que le **modèle embarqué n'est pas disponible**, exécutez `akasha config models embedded-download`, vérifiez avec `akasha doctor` (section `embedded_llm`) ou `/embedded`, ou configurez Ollama/cloud dans `llm_router.yaml`.

Des **captures d’écran** de l’interface (chat, onglet Doc) peuvent être incluses sous `docs/screenshots/` dans les archives de développement ; elles sont générées par la suite Playwright du dépôt source (`apps/akasha-ui`, `npm run test:e2e`) et servent aussi au site public Akasha_app.

---

## 2. Où se trouve la configuration

Tous les fichiers de configuration sont dans le **répertoire de données** (data_dir). Pour connaître son emplacement :

```
akasha paths
```

Affichage typique :  
- **Windows** : `C:\Users\<Vous>\akasha` (ou `%USERPROFILE%\akasha`)  
- **Linux / macOS** : `~/akasha`

Vous pouvez modifier les fichiers suivants dans ce répertoire (avec un éditeur de texte) :

| Fichier | Rôle |
|--------|------|
| `llm_router.yaml` | Fournisseurs LLM (Ollama, OpenAI, OpenRouter) et modèles par type de tâche (conversation, code_generation, etc.). |
| `tools_policy.yaml` | Autorisations des outils : chemins lecture/écriture (`allowed_read_paths`, `allowed_write_paths`), commandes autorisées (`allowed_commands`), recherche web (Brave), hôtes pour l'installation de skills (`allowed_skill_install_hosts`). |
| `voice_router.yaml` | (Optionnel) Voix TTS/STT : URLs des services de synthèse (`tts.base_url`) et de transcription (`stt.base_url`). Si STT est configuré, l’interface web affiche un bouton **Message vocal** (micro). Si TTS est aussi configuré, la réponse à un message vocal est affichée en texte et lue en audio. |
| `akasha.env` | Variables d'environnement persistantes (éditables aussi via `akasha config env`). |
| `connectors.env` | Activation des canaux (Telegram, Slack, Discord). |
| `agent_profile.json` | Profil de l'agent : nom, rôle, personnalité, règles, **formalité** (tutoiement / vouvoiement, champs optionnels). Éditable dans Paramètres → Profil de l'agent (interface web) ou en modifiant le fichier puis en redémarrant le daemon. |
| `autonomous_mission.yaml` | (Optionnel) **Mission autonome** : objectif, contexte, règles de fonctionnement, rôles, intervalle de heartbeat, répertoire des rapports, `session_id`, type d’agent pour le premier pas de chaque heartbeat. Éditable dans l’onglet **Mission** de l’interface web ou via `GET` / `PUT /api/autonomous-mission`. |

Le répertoire de données est créé automatiquement par `akasha init` ou `akasha doctor --fix` s'il est absent.

### Dossier `spec` à côté des binaires

Les archives de release incluent un sous-dossier **`spec/`** avec des **fichiers d'exemple** (politique d'outils, routeur vocal, routeur LLM) utilisés par `akasha init` pour générer la configuration par défaut lorsque ces fichiers sont présents. Le daemon résout le dossier `spec` utilisé à l'exécution dans cet ordre : variable d'environnement **`AKASHA_SPEC_DIR`** (si elle pointe vers un répertoire existant) → **`spec/` à côté du binaire `akasha-daemon`** → **`data_dir/spec`** s'il existe → sinon le chemin relatif **`spec`** (cas habituel du dépôt source lancé depuis la racine du projet). La commande **`akasha paths`** affiche le chemin retenu et la source (variable, binaire, données, ou relatif).

L'onglet **Doc** des interfaces charge le guide depuis **`docs/user_guide.md`** à côté des binaires (puis, si besoin, depuis `data_dir/docs/user_guide.md`).

---

## 2bis. Exemples et référence exhaustive des propriétés de configuration

Cette section complète la vue d’ensemble de la section 2 avec des **exemples de fichiers** et un **tableau exhaustif des propriétés** que vous pouvez définir dans les fichiers de configuration utilisateur.

### `llm_router.yaml`

Exemple minimal :

```yaml
version: "1.0"
global:
  enable_metrics: true
  enable_fallback: true
  default_timeout_secs: 300
  default_max_retries: 2
providers:
  ollama:
    base_url: "http://localhost:11434"
  openai:
    api_key_ref: "vault://openai_api_key"
task_types:
  conversation:
    primary:
      provider: akasha_embedded
      model: default
    fallback:
      - provider: akasha_core
        model: core
```

Propriétés supportées :

| Propriété | Type | Description |
|---|---|---|
| `version` | string | Version indicative du fichier. |
| `global.enable_metrics` | bool | Active les métriques du routeur. |
| `global.enable_fallback` | bool | Active le fallback entre providers. |
| `global.default_timeout_secs` | int | Timeout par requête LLM (secondes). |
| `global.default_max_retries` | int | Nombre de retries par requête. |
| `providers.<nom>.base_url` | string | URL du provider (`ollama`, `openai`, `azure_openai`, `openrouter`, `bitnet`). |
| `providers.<nom>.api_key_ref` | string | Référence de clé (`vault://...` ou nom de variable d’environnement). |
| `providers.<nom>.organization` | string | Organisation (provider compatible). |
| `providers.<nom>.version` | string | Version API (provider compatible). |
| `providers.openrouter.site_url` | string | HTTP-Referer OpenRouter (sinon `OPENROUTER_SITE_URL`). |
| `providers.openrouter.app_title` | string | X-Title OpenRouter (sinon `OPENROUTER_APP_TITLE`). |
| `model_options.<modele>.context_length_max` | int | Contexte max du modèle. |
| `model_options.<modele>.num_ctx` | int | Contexte effectif (notamment Ollama). |
| `model_options.<modele>.family` | string | Famille du modèle (ex. llama). |
| `model_options.<modele>.parameter_size` | string | Taille paramètre (ex. `3B`). |
| `task_types.<type>.primary.provider` | string | Provider principal (`akasha_embedded`, `akasha_core`, `ollama`, `openai`, `azure_openai`, `openrouter`, `bitnet`). |
| `task_types.<type>.primary.model` | string | Modèle principal. |
| `task_types.<type>.primary.config.<clé>` | objet libre | Paramètres provider (ex. `temperature`, `top_p`, `top_k`, `max_tokens`, `thinking_level`, etc.). |
| `task_types.<type>.fallback[]` | liste | Routes de secours (`provider`, `model`, `config?`). |
| `task_types.<type>.constraints.max_cost_per_request` | number | Coût max/requête. |
| `task_types.<type>.constraints.max_latency_secs` | int | Latence max/requête. |

Types de tâche reconnus : `conversation`, `code_generation`, `creative_writing`, `scientific_analysis`, `data_analysis`, `system_diagnostic`, `system`, `orchestrator`.

### `tools_policy.yaml`

Exemple minimal :

```yaml
allowed_read_paths:
  - "."
allowed_write_paths:
  - "."
allowed_commands:
  - "git"
  - "cargo"
command_timeout_secs: 60
web_search_enabled: false
browser_enabled: false
```

Propriétés supportées :

| Propriété | Type | Description |
|---|---|---|
| `allowed_read_paths` | list[string] | Préfixes autorisés en lecture. |
| `allowed_write_paths` | list[string] | Préfixes autorisés en écriture. |
| `allowed_commands` | list[string] | Exécutables autorisés (`run_command`). |
| `blocked_commands` | list[string] | Commandes interdites (prioritaires). |
| `command_timeout_secs` | int | Timeout commandes shell. |
| `run_command_default_cwd_workspace` | bool | Définit le cwd par défaut au workspace de tâche. |
| `allowed_web_domains` | list[string] | Domaines autorisés pour `web_fetch`. |
| `blocked_web_domains` | list[string] | Domaines interdits pour `web_fetch` (prioritaires). |
| `web_search_enabled` | bool | Active la recherche web (Brave). |
| `web_crawl_enabled` | bool | Active le crawl web Cloudflare (`web_crawl`). |
| `cloudflare_account_id` | string | Account ID Cloudflare Browser Rendering. |
| `cloudflare_api_key_ref` | string | Clé API Cloudflare (vault/env). |
| `tool_profiles` | map[string,list[string]] | Profils d’outils nommés. |
| `default_profile` | string | Profil d’outils actif par défaut. |
| `allowed_skill_install_hosts` | list[string] | Hôtes autorisés pour `install_skill`. |
| `allowed_device_interfaces` | list[string] | Interfaces appareil autorisées (`device_discover`/`device_invoke`). |
| `blocked_device_interfaces` | list[string] | Interfaces appareil interdites (prioritaires). |
| `browser_enabled` | bool | Active l’outil navigateur (`browser`). |
| `browser_allowed_domains` | list[string] | Domaines autorisés pour `browser navigate`. |
| `browser_blocked_domains` | list[string] | Domaines interdits navigateur (prioritaires). |
| `browser_headless` | bool | Exécution headless Playwright. |
| `browser_action_timeout_secs` | int | Timeout par action navigateur. |
| `browser_session_timeout_secs` | int | Timeout session navigateur. |
| `require_approval` | list[string] | Outils nécessitant approbation utilisateur. |

### `voice_router.yaml` (optionnel)

Exemple minimal :

```yaml
tts:
  base_url: "http://localhost:8765"
stt:
  base_url: "http://localhost:8766"
```

Propriétés supportées :

| Propriété | Type | Description |
|---|---|---|
| `tts.base_url` | string | URL du service TTS (`POST /tts`). |
| `stt.base_url` | string | URL du service STT (`POST /stt`). |

### `agent_profile.json`

Exemple minimal :

```json
{
  "name": "Akasha",
  "role": "concise technical assistant",
  "personality": "You are a concise technical assistant.",
  "gender": "neutral",
  "formality": "formal",
  "rules": [],
  "can_do": [],
  "cannot_do": []
}
```

Propriétés supportées :

| Propriété | Type | Description |
|---|---|---|
| `name` | string | Nom agent (défaut produit : `Akasha`). |
| `personality` | string | Description de ton/personnalité (anglais recommandé). |
| `role` | string | Rôle explicite de l’agent. |
| `gender` | string | `male`, `female`, `neutral`. |
| `formality` | string/null | `formal`, `informal`, ou null. |
| `avatar` | string | URL/data URL avatar (affichage UI). |
| `rules` | list[string] | Règles comportementales. |
| `can_do` | list[string] | Comportements autorisés. |
| `cannot_do` | list[string] | Comportements interdits. |
| `traits_override` | map[string,number] | Surcharge traits (0..1). |
| `preferred_mode` | string | `assistant`, `operator`, `architect`, `onboarding`. |

### `autonomous_mission.yaml` (optionnel)

Exemple minimal :

```yaml
enabled: false
global_context: ""
horizon: medium
objective: ""
heartbeat_interval_minutes: 120
report_dir: autonomous_mission/reports
session_id: autonomous:default
status: paused
```

Propriétés supportées :

| Propriété | Type | Description |
|---|---|---|
| `enabled` | bool | Active la mission autonome. |
| `global_context` | string | Contexte global injecté en mission. |
| `horizon` | string | `short`, `medium`, `long`. |
| `objective` | string | Objectif mission. |
| `heartbeat_interval_minutes` | int | Fréquence des cycles mission. |
| `report_dir` | string | Dossier de rapports (relatif data_dir). |
| `session_id` | string | Session associée à la mission. |
| `status` | string | `active`, `paused`, `completed`. |
| `operating_rules` | string | Règles d’exécution mission. |
| `role_definitions` | list[object] | Rôles d’orchestration (nom, responsabilité, type préféré). |
| `heartbeat_preferred_task_type` | string | Type d’agent privilégié au heartbeat. |

### `akasha.env`

Exemple minimal :

```env
AKASHA_PORT=3876
AKASHA_LOG=info
AKASHA_SYSTEM_TASK_MAX_TOKENS=4096
AKASHA_TELEGRAM_ENABLED=1
```

Clés supportées (principales et documentées) :

| Clé | Type / valeurs | Description |
|---|---|---|
| `AKASHA_PORT` | int | Port HTTP daemon. |
| `AKASHA_LOG` | string | Niveau log (`trace`,`debug`,`info`,`warn`,`error`). |
| `AKASHA_MAX_RESPONSE_TOKENS` | int | Tokens max réponses chat. |
| `AKASHA_SYSTEM_TASK_MAX_TOKENS` | int | Budget tokens tâches internes. |
| `AKASHA_LLM_TIMEOUT_SECS` | int | Timeout global LLM. |
| `AKASHA_LLM_STREAM_IDLE_SECS` | int | Timeout inactivité stream LLM. |
| `AKASHA_LLM_FIRST_CHUNK_SECS` | int | Timeout premier chunk stream LLM. |
| `AKASHA_LOG_LLM_RESPONSE` | `1`/vide | Log réponse LLM brute. |
| `AKASHA_EMBEDDED_MODEL` | string | Modèle embarqué (`qwen3_0_6b`, `baguettotron`). |
| `AKASHA_VAULT_MASTER_KEY` | string | Clé maître vault. |
| `AKASHA_SPEC_DIR` | path | Dossier `spec` forcé. |
| `AKASHA_APP_BASE_URL` | URL | Base URL vérification release. |
| `AKASHA_TELEGRAM_ENABLED` | `1`/vide | Active Telegram. |
| `AKASHA_SLACK_ENABLED` | `1`/vide | Active Slack. |
| `AKASHA_DISCORD_ENABLED` | `1`/vide | Active Discord. |
| `AKASHA_TELEGRAM_NOTIFY_CHAT_ID` | string | Chat de notification Telegram. |
| `AKASHA_DEGRADED_MODE` | `1`/vide | Mode dégradé local. |
| `AKASHA_CLUSTER_ENABLED` | `1`/vide | Active mode cluster. |
| `AKASHA_NODE_ID` | string | Identifiant nœud cluster. |
| `AKASHA_NATS_TLS_CA` | path | CA NATS TLS. |
| `AKASHA_NATS_CLIENT_CERT` | path | Certificat client NATS. |
| `AKASHA_NATS_CLIENT_KEY` | path | Clé client NATS. |

**`AKASHA_DATA_DIR`** : à définir dans le shell (ou l’environnement de `akasha start`), pas dans ce fichier. Si elle est présente dans `akasha.env`, elle est ignorée au démarrage du daemon.

### `connectors.env`

Exemple minimal :

```env
AKASHA_TELEGRAM_ENABLED=1
AKASHA_SLACK_ENABLED=
AKASHA_DISCORD_ENABLED=
```

Propriétés supportées :

| Clé | Type / valeurs | Description |
|---|---|---|
| `AKASHA_TELEGRAM_ENABLED` | `1`/vide | Active le connecteur Telegram. |
| `AKASHA_SLACK_ENABLED` | `1`/vide | Active le connecteur Slack. |
| `AKASHA_DISCORD_ENABLED` | `1`/vide | Active le connecteur Discord. |

### Où trouver les exemples complets officiels

- `spec/llm_router.example.yaml`
- `spec/tools_policy.example.yaml`
- `spec/autonomous_mission.example.yaml`
- `spec/35_configuration_reference.md` (référence technique complète)

---

## 3. Commandes principales

### Daemon

| Commande | Description |
|----------|-------------|
| `akasha start` | Démarre le daemon en arrière-plan (avec redémarrage automatique en cas de crash). |
| `akasha start --foreground` | Démarre le daemon au premier plan (logs dans le terminal). |
| `akasha stop` | Arrête le daemon. |

### Premier lancement et diagnostic

| Commande | Description |
|----------|-------------|
| `akasha init` | Assistant interactif : choix du fournisseur LLM, vault, canaux (Telegram, Slack, Discord). Crée les fichiers de config dans le data_dir. |
| `akasha init --defaults` | Initialisation minimale sans questions (modèle embarqué par défaut, aucun canal). |
| `akasha doctor` | Vérifie l'état du système et du daemon (binaires, Ollama, vault, modèle embarqué, etc.). |
| `akasha doctor --json` | Même vérifications, sortie en JSON. |
| `akasha doctor --advice` | Conseils de diagnostic (nécessite que le daemon tourne). |
| `akasha doctor --fix` | Corrige les éléments manquants : crée le data_dir si besoin, et des fichiers de config minimaux (llm_router.yaml, tools_policy.yaml, connectors.env) s'ils sont absents. |
| `akasha paths` | Affiche le data_dir et les chemins des fichiers de configuration. |

### Secrets (vault)

| Commande | Description |
|----------|-------------|
| `akasha vault list` | Liste les noms des clés enregistrées. |
| `akasha vault set KEY [value]` | Enregistre un secret ; si `value` est omis, la valeur est lue depuis l'entrée standard. |
| `akasha vault get KEY` | Affiche la valeur d'une clé (à utiliser avec précaution). |
| `akasha vault delete KEY` | Supprime une clé. |

### Config (modèles, variables, fournisseurs)

| Commande | Description |
|----------|-------------|
| `akasha config models get [CATEGORY]` | Affiche les modèles configurés par catégorie (primary et fallback). |
| `akasha config models routes` | Affiche pour chaque catégorie le modèle principal et les modèles de secours. |
| `akasha config models set CATEGORY PROVIDER MODEL` | Définit le modèle principal pour une catégorie (ex. `conversation ollama llama3.2`). |
| `akasha config models fetch` | Récupère les infos des modèles Ollama et les enregistre dans la config. |
| `akasha config models add MODEL [--ollama-url URL]` | Ajoute les infos d'un modèle Ollama. |
| `akasha config env list` | Liste les variables dans `akasha.env`. |
| `akasha config env get KEY` | Affiche la valeur d'une variable. |
| `akasha config env set KEY [value]` | Définit une variable (valeur optionnelle, lue depuis l'entrée standard si omise). |
| `akasha config provider list` | Liste les fournisseurs définis dans `llm_router.yaml`. |
| `akasha config provider set-ollama [--url URL] [--category CAT] [--model MODÈLE]` | Définit l'URL Ollama et optionnellement le modèle pour une catégorie. |
| `akasha config provider add-openai [--api-key KEY] [--category CAT] [--model MODÈLE]` | Ajoute OpenAI (clé dans le vault) et optionnellement une route. |
| `akasha config provider add-openrouter [--api-key KEY] [--category CAT] [--model MODÈLE]` | Ajoute OpenRouter (clé dans le vault) et optionnellement une route. |

### Routeur LLM et plugins

| Commande | Description |
|----------|-------------|
| `akasha router metrics` | Affiche les métriques du routeur (requêtes, latence, fallbacks). |
| `akasha router discover` | Découvre les instances Ollama (local et réseau local). |
| `akasha router show MODEL` | Affiche les infos d'un modèle Ollama. |
| `akasha plugin list` | Liste les plugins installés. |
| `akasha plugin reload` | Recharge les plugins sans redémarrer le daemon. |
| `akasha plugin install CHEMIN` | Installe un plugin depuis un répertoire. |
| `akasha plugin uninstall ID` | Désinstalle un plugin. |
| `akasha plugin catalog` | Affiche le catalogue local des plugins. |
| `akasha mcp validate FICHIER` | Valide un fichier `mcp.json` (schéma `mcpServers`). |
| `akasha mcp probe FICHIER [--name CLE] [--tools]` | Handshake stdio court (`initialize` [+ `tools/list`]). |
| `akasha mcp status [--json]` | Statut opérateur (config, allow-list policy, serveur stdio attaché). |
| `akasha mcp start --server CLE` | Attache un serveur MCP stdio longue durée (daemon requis). |
| `akasha mcp stop` | Détache le serveur MCP stdio attaché. |

**Sélection des plugins (daemon)** : pour chaque message utilisateur (hors petit-talk et tâches Code Studio disque), le daemon interroge brièvement le modèle configuré pour la route **`system`** dans `llm_router.yaml` afin de choisir quels plugins WASM (tool) sont pertinents d’après leur **description** ; un bloc récapitulatif est ajouté au prompt. Les anciennes règles `routing_rules` des manifests ne bloquent plus les autres outils (`write_file`, etc.) — seule la politique **`tools_policy.yaml`** s’applique à l’exécution.

### Interfaces

| Commande | Description |
|----------|-------------|
| `akasha tui` | Lance l'interface en terminal (Chat, Retours planifiés, Routeur, Doc, Tâches, Calendrier, Mémoire). |

Si vous avez installé l'**application desktop** (Akasha UI), lancez-la ; elle se connecte au daemon sur le port 3876 (configurable via la variable d'environnement `AKASHA_PORT`).

### Mise à jour

Sur Windows, ouvrez **Paramètres → Système → Général → Mises à jour**.
Choisissez le canal **Stable** ou **Preview**. Vous pouvez aussi cliquer sur
**Vérifier maintenant**. Sur les installations complètes CPU et CUDA, le moteur
cherche une nouvelle version au démarrage puis toutes les 24 heures. Par défaut,
il télécharge uniquement les composants modifiés et attend votre confirmation.
**Plus tard** masque la notification pendant cette session.

Pour installer sans confirmation à chaque fois, cochez **Installer et redémarrer
automatiquement au lancement si aucune activité n’a commencé**. Akasha peut
alors redémarrer pendant la première minute d’un lancement sans interaction.
Une tâche en cours, un brouillon ou une autre fenêtre ouverte reporte l’opération.
En cas d’erreur, vérifiez le message dans les paramètres avant de réessayer.
Vos modèles, vos plugins et vos documents restent dans votre profil.

| Commande | Description |
|----------|-------------|
| `akasha update check` | Sous Windows, vérifie le canal choisi et prépare les fichiers si le téléchargement automatique est activé. Sur les autres plateformes, vérifie la version stable sur le site. |
| `akasha update install` | Sous Windows, fermez d’abord l’interface. La commande demande confirmation et redémarre le moteur s’il était actif. Sous Linux et macOS, elle ouvre la page de la nouvelle version. |

Si vous avez installé l’interface séparément avec un MSI ou un programme
d’installation plus ancien, installez une fois l’archive complète Windows
avec l’option Desktop. Lancez ensuite **Akasha Desktop** depuis le menu Démarrer.
Le fichier `akasha-ui.exe` doit se trouver à côté de `akasha-daemon.exe`.

---

## 4. Parcours type (onboarding)

1. **Initialisation** : `akasha init` (ou `akasha init --defaults` pour une config minimale).
2. **Secrets** : si besoin, `akasha vault set KEY value` pour les clés API non demandées par init.
3. **Démarrer** : `akasha start` ou `akasha start --foreground`.
4. **Vérifier** : `akasha doctor`, puis `akasha doctor --advice` pour des conseils.
5. **Interface** : `akasha tui` pour le chat et la doc dans le terminal, ou l'application desktop si installée.

En cas de fichier manquant, `akasha doctor --fix` crée le data_dir et des fichiers de config minimaux.

---

## 5. Variables d'environnement utiles

| Variable | Description | Défaut |
|----------|-------------|--------|
| `AKASHA_PORT` | Port du daemon | 3876 |
| `AKASHA_DATA_DIR` | Répertoire de données (shell ou environnement de `akasha start` ; ignorée si présente dans `akasha.env`) | %USERPROFILE%\akasha (Windows) / ~/akasha (Linux/macOS) |
| `AKASHA_LOG` | Niveau de log (trace, debug, info, warn, error) | info |
| `AKASHA_LANG` | Langue de l'interface TUI (`en` = anglais, sinon français) | Détection via LANG / LC_ALL |
| `AKASHA_MAX_RESPONSE_TOKENS` | Nombre max de tokens pour les réponses chat | 4096 |
| `AKASHA_APP_BASE_URL` | URL du site des releases (pour `akasha update check`) | https://azerothl.github.io/Akasha_app |
| `AKASHA_SYSTEM_TASK_MAX_TOKENS` | Tokens max pour les tâches système (mémoire, décomposition). À augmenter (ex. 8192) si un modèle « thinking » renvoie des réponses vides | 4096 |
| `AKASHA_PLUGIN_SELECT_MAX_TOKENS` | Tokens max pour la réponse JSON du sélecteur de plugins (route `system`) | 512 |
| `OLLAMA_HOST` | URL d'Ollama si non configuré ailleurs | http://localhost:11434 |
| `AKASHA_TELEGRAM_ENABLED` | `1` pour activer Telegram | — |
| `AKASHA_DISCORD_ENABLED` | `1` pour activer Discord | — |
| `AKASHA_SLACK_ENABLED` | `1` pour activer Slack | — |
| `OPENROUTER_API_KEY` | Clé API OpenRouter | — |
| `OPENAI_API_KEY` | Clé API OpenAI | — |

Les variables définies via `akasha config env set` sont enregistrées dans le fichier `akasha.env` du data_dir et rechargées au démarrage du daemon. Exception : **`AKASHA_DATA_DIR`** (section `akasha.env` ci-dessus). Pour qu'OpenRouter affiche votre usage dans son dashboard, définissez `OPENROUTER_SITE_URL` et `OPENROUTER_APP_TITLE` (ou les champs correspondants dans `llm_router.yaml`).

---

## 6. Interfaces et onglets

### Interface terminal (TUI)

- **Onglets** : Chat, **Retours planifiés** (réponses des tâches récurrentes), Routeur (métriques), Doc (cette documentation), Tâches, Calendrier, Mémoire. L’onglet **Mission autonome** et les **Paramètres** complets sont disponibles dans l’interface web / desktop uniquement ; la mission peut toutefois être configurée via **`autonomous_mission.yaml`** ou l’API.
- **Chat** : uniquement la conversation avec l’agent (messages envoyés et réponses). **Retours planifiés** : uniquement les réponses de l’agent pour les rappels / tâches planifiées (schedules), sans les mélanger au fil du chat.
- **Raccourcis** : Tab (changer d'onglet), Entrée (envoyer un message), R (rafraîchir Routeur, Retours planifiés ou liste des tâches), ↑/↓ PgUp/PgDn Home/End (défilement), Échap ou Ctrl+Q (quitter). **Onglet Tâches** : ↑/↓ (sélectionner une tâche), D (filtrer racines uniquement). **Onglet Mémoire** : / ou S (recherche), G (basculer vue graphe), D ou Suppr (supprimer l'entrée long terme sélectionnée).

### Interface web / desktop (si installée)

- **Onglets** : Chat, **Retours planifiés**, Routeur, Documentation, Tâches, Calendrier, Mémoire, **Mission**, Paramètres. **Chat** = conversation uniquement ; **Retours planifiés** = réponses de l’agent pour les tâches planifiées (rappels récurrents), dans un onglet dédié.
- **Raccourcis** : touches **1 à 9** pour basculer vers l'onglet correspondant (Mission = **8**, Paramètres = **9** ; inactif si le focus est dans un champ de saisie ou une modale).
- **Pièces jointes** : dans le Chat, vous pouvez joindre des images ou des documents (texte, PDF) ; l'agent les reçoit pour analyse.
- **Modes composer (v0.10)** : barre sous le champ — **Ask** (lecture seule), **Architecte** (conception), **Code** (implémentation), **Agent** (défaut). Envoyé au daemon via `composer_mode`.
- **Travail actif** : bandeau listant les tâches en cours (ouvrir / annuler / pause) ; indicateur sur les sessions liées.
- **Sessions** : épingler, forker le transcript, option double panneau.
- **Usage** : Paramètres → Système → Usage — agrégats tokens / coût estimé sur 7 ou 30 jours.
- **Données** : dans Paramètres → **Données**, deux sous-onglets — **RAG utilisateur** (documents texte indexés, extraits injectés dans le contexte de l’agent) et **Graphe projet** (plusieurs dossiers de projet enregistrés, index SQLite + rapports sous `workspace_graph/out/<id>/` ; ouverture du HTML par workspace ; agents enrichis automatiquement et outil `workspace_graph_search` si autorisé). Sans interface web, gérer via `/api/user-rag/...` et `/api/workspace-graph/workspaces` (voir le guide complet).
- **Profil de l'agent** : dans Paramètres → Profil de l'agent, vous pouvez définir le nom, le rôle, la personnalité, les règles et les comportements autorisés/interdits ; des modèles (Neutre, Bienveillant, Concis/technique, etc.) sont proposés. Depuis la version **0.8.0**, un réglage **Tutoiement / vouvoiement** (formel, informel ou par défaut) oriente le registre de l'agent — en français, cela correspond au vouvoiement ou au tutoiement ; dans les autres langues, le registre s'adapte de la même manière.
- **Mission autonome** : onglet **Mission** pour définir un objectif de fond, le contexte, des règles, des rôles (organisation) et la fréquence des **heartbeats**. Tant que la mission est activée et **active**, le daemon lance périodiquement une tâche orchestrée (type d’agent du premier pas configurable, souvent *chef de projet*) ; l’orchestrateur peut déléguer à d’autres agents. Les rapports Markdown vont dans le répertoire configuré (relatif au data_dir). Fichier **`autonomous_mission.yaml`** ; API **`GET` / `PUT /api/autonomous-mission`**, pause/reprise **`POST`** sur `/api/autonomous-mission/pause` et `/resume`. L’historique des événements de mission est consultable via **`GET /api/autonomous-mission/events`** (paramètres optionnels `limit`, `since` en date ISO). Pour appliquer aussi au **chat** le mode « sans questions » lié à la mission, utilisez le même **`session_id`** que dans la fiche mission. *Exemple* : maintenir un fichier `CHANGELOG_HEBDO.md` à jour dans un dépôt — renseignez l’objectif et le contexte (chemin du dépôt), horizon moyen, heartbeat 120 min, consultez les rapports sous le dossier indiqué après quelques cycles.
- **Plugins** : la vue plugins affiche l’état d’activation et permet de réinitialiser la réputation d’un plugin (ou de tous les plugins) si nécessaire. Les règles `routing_rules` des manifests ne sont plus appliquées pour forcer ou bloquer des outils en runtime (sélection par description via le modèle `system` + `tools_policy.yaml` pour l’exécution).

Le daemon écoute par défaut sur le port **3876**. Pour que l'onglet Doc affiche ce guide, lancez `akasha start` depuis le dossier où vous avez extrait l'archive (contenant le dossier `docs`).

---

## 7. Commandes slash (dans le chat)

Dans le chat (TUI ou interface web), les messages commençant par **/** sont des commandes (non envoyées au LLM). Tapez **/help** ou **/?** dans le chat pour afficher la liste complète.

| Commande | Description |
|----------|-------------|
| `/help`, `/?` | Aide des commandes (liste complète). |
| `/task create "message"` | Crée une tâche (envoie le message au daemon comme un message chat). |
| `/schedule create NOM INTERVAL_SEC "description"` | Crée une récurrence (ex. rappel périodique). |
| `/schedule delete SCHEDULE_ID` | Supprime une récurrence. |
| `/stop TASK_ID`, `/cancel TASK_ID` | Annule une tâche (en cours ou en attente). |
| `/newsession` | Nouvelle session : contexte court terme effacé, le prochain message repart de zéro. |
| `/status` | État du daemon. |
| `/doctor` | Diagnostic (daemon, Ollama, vault, modèle embarqué). |
| `/advice` | Conseils de diagnostic (RAG + modèle, nécessite le daemon). |
| `/embedded` | Statut du modèle local embarqué. |
| `/embedded reload` | Décharge le modèle embarqué (rechargé au prochain appel). |
| `/metrics` | Métriques du routeur LLM. |
| `/models` | Liste des modèles (tous les fournisseurs). |
| `/models list` | Modèles par catégorie (primary + fallback). |
| `/models set CATÉGORIE PROVIDER MODÈLE` | Définit le modèle pour une catégorie (ex. `/models set conversation ollama llama3.2`). |
| `/routes` | Primary et fallback par catégorie. |
| `/config list` | Variables (akasha.env). |
| `/config get KEY` | Valeur d'une variable. |
| `/config set KEY value` | Définir une variable. |
| `/vault list` | Clés du vault (noms uniquement). |
| `/plugins` | Liste des plugins installés. |
| `/reload` | Recharger les plugins. |
| `/skills`, `/skills list` | Liste des skills installés (nom et description). |
| `/skills reload` | Recharger les skills (après en avoir ajouté ou modifié). |
| `/skills uninstall <nom>` | Désinstaller un skill (ex. `/skills uninstall bankr`). |
| `/restart` | Redémarrer le daemon (via le superviseur). |

Pour **ajouter** une clé dans le vault : utilisez le CLI `akasha vault set KEY [value]` (pas d'équivalent slash pour des raisons de sécurité). Pour supprimer : `akasha vault delete KEY`.


---

## 7bis. Terminal intégré et sessions PTY

Akasha propose deux niveaux d'accès terminal :

1. **Commandes one-shot** (outils agent) : `run_command`, `run_terminal`, `run_command_background` + `process` — soumis à `allowed_commands` et `command_timeout_secs` dans `tools_policy.yaml`.
2. **Sessions PTY interactives** (API HTTP, tranche 1) : créer / lire / écrire / redimensionner / fermer une session.

| Méthode | Chemin | Rôle |
|---------|--------|------|
| `POST` | `/api/terminal/pty/sessions` | Créer une session (`argv?`, `cwd?`, `cols`, `rows`) |
| `GET` | `/api/terminal/pty/sessions/{id}/output` | Lire la sortie (`data_b64`) |
| `POST` | `/api/terminal/pty/sessions/{id}/input` | Envoyer du texte / octets |
| `POST` | `/api/terminal/pty/sessions/{id}/resize` | Redimensionner |
| `DELETE` | `/api/terminal/pty/sessions/{id}` | Fermer la session |

Prérequis : daemon démarré ; capacités via `GET /api/terminal/capabilities` (`pty_api`) ou `akasha terminal capabilities`. Pas de persistance / reprise de session ni UI complète dans toutes les surfaces — voir `spec/43_session_terminal.md`.

---

## 8. Politique des outils (tools_policy.yaml)

Le fichier **tools_policy.yaml** dans le data_dir contrôle ce que l'agent peut faire sur votre machine :

- **allowed_read_paths** / **allowed_write_paths** : répertoires ou fichiers autorisés en lecture et en écriture. Par défaut (fichier vide ou absent), tout est refusé. Ex. `["."]` pour le répertoire courant, ou des chemins précis pour limiter l'accès.
- **allowed_commands** : noms d'exécutables autorisés pour les commandes (ex. `cargo`, `npm`, `git`). Les commandes requises par les skills installés sont ajoutées automatiquement. Utilisez `["*"]` avec **blocked_commands** pour une liste noire ciblée.
- **command_timeout_secs** : délai max pour `run_command` / `run_terminal` (défaut typique 60 s).
- **web_search_enabled** / **search_provider** : recherche web (Brave, SearXNG, DuckDuckGo, etc.). Clés via vault ou variables d'environnement.
- **allowed_web_domains** / **blocked_web_domains** : domaines autorisés ou refusés pour `web_fetch` (vide = refus par défaut pour fetch).
- **browser_enabled** / **browser_allowed_domains** : automation navigateur Playwright (prérequis Node.js + runner).
- **require_approval** : liste d'outils qui demandent une confirmation UI avant exécution (ex. `write_file`, `run_command`, `install_playwright`, `ha_call_service`).
- **tool_profiles** / **default_profile** : restreindre la liste d'outils exposés à l'agent (profils `dev_sandbox`, `home`, etc.).
- **allowed_skill_install_hosts** : hôtes autorisés pour l'installation de skills (défaut : GitHub uniquement). Ex. `["*"]` pour tout hôte HTTPS.
- **mcp_servers** / **mcp_max_calls_per_task** : allow-list des serveurs MCP (`mcp_<server>_<tool>`).
- **calendar_read_enabled** / **calendar_write_enabled** : lecture / écriture CalDAV (écriture désactivée par défaut).

En cas de fichier absent, `akasha doctor --fix` crée un fichier minimal ; éditez-le selon vos besoins. Exemple commenté : `spec/tools_policy.example.yaml`.

---

## 8bis. Serveurs MCP (Model Context Protocol)

Akasha peut attacher des **serveurs MCP** (stdio) déclarés dans **`mcp.json`** du data_dir, puis exposer leurs outils à l'agent sous la forme `mcp_<serveur>_<outil>`.

### Fichier `mcp.json`

Exemple :

```json
{
  "mcpServers": {
    "filesystem": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/chemin/autorise"]
    }
  }
}
```

- Valider hors production : `akasha mcp validate ~/akasha/mcp.json`
- Probe court : `akasha mcp probe ~/akasha/mcp.json --tools`
- Statut (daemon démarré) : `akasha mcp status`
- Démarrer / arrêter le processus stdio longue durée : `akasha mcp start --server filesystem` puis `akasha mcp stop`

API HTTP équivalentes : `GET /api/mcp/status`, `GET /api/mcp/runtime`, `POST /api/mcp/runtime/stdio/start|stop`, `POST /api/mcp/runtime/tools/list|call`. L'interface desktop (santé système / mode expert) affiche aussi le résumé MCP.

### Politique (`tools_policy.yaml`)

Si la section **`mcp_servers`** est présente, **seuls** les serveurs listés peuvent être attachés et invoqués (`enabled: false` refuse le serveur). Budget optionnel : `mcp_max_calls_per_task` et `max_calls_per_task` par serveur.

```yaml
mcp_max_calls_per_task: 20
mcp_servers:
  filesystem:
    enabled: true
    allowed_tools: ["*"]
    blocked_tools: []
    max_calls_per_task: 10
```

Sans section `mcp_servers`, l'attach reste ouvert (utile en local) — **documentez une allow-list avant un usage production**.

### Checklist opérateur

1. Valider le JSON (`akasha mcp validate`).
2. Probe sur une machine de test (`akasha mcp probe --tools`).
3. Vérifier que `command` + `args` ne sont pas un installateur opaque (`curl | sh`).
4. Ajouter le serveur dans `mcp_servers` de `tools_policy.yaml`.
5. Tokens HTTP / OAuth MCP : préférer le **vault** (`akasha vault set …`) — l'échange OAuth 2.1 complet reste documenté en stretch (`spec/dev/integrations/mcp-oauth.md`).

L'agent peut aussi gérer `mcp.json` via les outils `mcp_server_add` / `mcp_server_remove` (sous réserve de la politique d'outils).

---

## 9. Skills (capacités supplémentaires)

Vous pouvez **demander à l'agent d'installer un skill** depuis une URL. Par exemple, dans le chat : « Installe le skill bankr depuis https://github.com/BankrBot/skills/tree/main/bankr ». L'agent utilisera l'outil d'installation, téléchargera le skill, puis le rechargera.

- Par défaut, seuls les hôtes **GitHub** sont autorisés. Pour autoriser d'autres sites (GitLab, votre propre serveur, etc.), éditez le fichier **tools_policy.yaml** dans le data_dir et ajoutez la clé **allowed_skill_install_hosts** avec la liste des hôtes (ex. `["github.com", "raw.githubusercontent.com", "gitlab.com"]`). Utilisez `["*"]` pour autoriser tout hôte HTTPS.
- Après avoir ajouté ou modifié des skills manuellement (fichiers dans le data_dir), tapez **/skills reload** dans le chat pour les recharger sans redémarrer le daemon.

---

## 10. Canaux (Telegram, Slack, Discord)

- **Telegram** : enregistrez le token du bot avec `akasha vault set telegram_bot_token VOTRE_TOKEN`, puis définissez la variable d'environnement `AKASHA_TELEGRAM_ENABLED=1`. Le bot répond aux commandes `/akasha <message>` ou `/start`. Pour les briefs / notifies (Life layer), renseignez aussi `AKASHA_TELEGRAM_NOTIFY_CHAT_ID` (UI Connecteurs) — le daemon peut alors appeler `POST /api/channels/notify`.
- **Slack** : vault `slack_signing_secret`, puis `AKASHA_SLACK_ENABLED=1`. Configurez la slash command vers l'URL fournie par votre déploiement.
- **Discord** : vault `discord_bot_token`, puis `AKASHA_DISCORD_ENABLED=1`. Le bot répond au préfixe `!akasha <message>`.

Les variables d'activation sont chargées depuis le fichier **connectors.env** du data_dir (créé ou complété par `akasha init`).

---

## 11. Où sont stockés les modèles

- **Modèles d'embeddings** (mémoire long terme) : dans le data_dir, sous `embedding_model/` (sous-dossiers type `models--<org>--<nom>/`).
- **Modèles LLM embarqués** :
  - **GGUF (llama-cpp, zip CUDA)** : `{data_dir}/models/embedded/*.gguf` (défaut `default.gguf`). Téléchargement : `akasha config models embedded-download` ou assistant UI.
  - **Candle (zip CPU)** : poids SafeTensors via Hugging Face au premier chargement — cache `~/.cache/huggingface/hub` (redirigeable avec **HF_HOME**).
  - Statut : `akasha doctor --json` (champ `action: embedded-download` si GGUF manquant), commande chat `/embedded`, wizard premier lancement.

---

## 12. Dépannage

- **Le daemon ne démarre pas** : vérifiez avec `akasha doctor`. Utilisez `akasha doctor --fix` pour créer le data_dir et les fichiers de config manquants.
- **Pas de réponses ou timeouts** : par défaut le modèle embarqué est utilisé ; vérifiez avec `akasha doctor` (section embedded_llm) ou `/embedded` dans le chat. Si le message indique que le **modèle embarqué n'est pas disponible**, lancez `akasha config models embedded-download` (GGUF) ou l'assistant UI. Si vous utilisez Ollama, assurez-vous qu'il tourne ; pour le cloud, vérifiez les clés (vault ou variables). Consultez `akasha config models routes` et l'onglet Routeur pour voir les modèles actifs.
- **Réponses vides avec un modèle « thinking »** (ex. certains modèles OpenRouter) : augmentez `AKASHA_SYSTEM_TASK_MAX_TOKENS` (ex. 8192) via `akasha config env set AKASHA_SYSTEM_TASK_MAX_TOKENS 8192`, puis redémarrez le daemon.
- **L'onglet Doc est vide** : lancez `akasha start` depuis le dossier où vous avez extrait l'archive (celui qui contient le dossier `docs`). Vérifiez que le fichier `docs/user_guide.md` est bien présent.
- **Conseils personnalisés** : `akasha doctor --advice` (le daemon doit être démarré).

---


---

## 13. Référence rapide

| Action | Commande ou moyen |
|--------|-------------------|
| Démarrer le daemon | `akasha start` ou `akasha start --foreground` |
| Arrêter le daemon | `akasha stop` |
| Premier lancement | `akasha init` |
| Vérifier l'état | `akasha doctor` / `akasha doctor --advice` |
| Corriger les fichiers manquants | `akasha doctor --fix` |
| Voir les chemins de config | `akasha paths` |
| Enregistrer un secret | `akasha vault set KEY value` |
| Définir une variable | `akasha config env set KEY value` |
| Voir les modèles par catégorie | `akasha config models routes` ou `/models list` dans le chat |
| Changer le modèle d'une catégorie | `akasha config models set CATEGORY PROVIDER MODEL` ou `/models set ...` dans le chat |
| Lancer l'interface terminal | `akasha tui` |
| Créer une tâche depuis le chat | `/task create "message"` |
| Créer / supprimer une récurrence | `/schedule create NOM INTERVAL_SEC "desc"` / `/schedule delete ID` |
| Annuler une tâche | `/stop TASK_ID` ou `/cancel TASK_ID` |
| Nouvelle session (contexte effacé) | `/newsession` dans le chat |
| Recharger les skills | `/skills reload` dans le chat |
| Désinstaller un skill | `/skills uninstall <nom>` dans le chat |
| Redémarrer le daemon | `/restart` dans le chat |
| Configurer un fournisseur LLM (sans init) | `akasha config provider set-ollama` / `add-openai` / `add-openrouter` |
| Vérifier une mise à jour | `akasha update check` |
| Installer une mise à jour Windows | `akasha update install` |

Cette documentation est également affichée dans l'**onglet Doc** des interfaces lorsque le daemon est démarré depuis le dossier d'extraction contenant le dossier `docs`.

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
