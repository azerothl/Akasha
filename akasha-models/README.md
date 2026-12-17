# Akasha Models — projet annexe

Services de modèles (LLM, TTS/STT) montés **à la demande** pour le daemon Akasha. Le daemon reste client et se connecte via les URL configurées dans `llm_router.yaml` et `voice_router.yaml`.

## Services

| Service   | Rôle        | Port (ex.) | Config Akasha                    |
|-----------|-------------|------------|----------------------------------|
| Ollama    | LLM local   | 11434      | `llm_router.yaml` → `providers.ollama.base_url` |
| BitNet    | LLM local   | 8080       | `llm_router.yaml` → `providers.bitnet.base_url` |
| TTS       | Synthèse vocale (edge-tts) | 8765 | `voice_router.yaml` → `tts.base_url` |
| STT       | Transcription (faster-whisper) | 8766 | `voice_router.yaml` → `stt.base_url` |

## Démarrage à la demande

Avec Docker Compose (profiles) :

```bash
# LLM Ollama
docker compose --profile ollama up -d

# LLM BitNet (après avoir placé un modèle GGUF dans le volume ; voir ci-dessous)
docker compose --profile bitnet up -d

# TTS + STT (construction des images tts/ et stt/ au premier lancement)
docker compose --profile voice up -d

# Ollama + voix
docker compose --profile ollama --profile voice up -d
```

**BitNet** : le service part du répertoire `bitnet/` (Dockerfile qui clone et compile [BitNet](https://github.com/microsoft/BitNet)). Il faut fournir un modèle GGUF dans le volume monté sur `/models`. Par défaut le compose utilise un volume nommé `bitnet_models`. Pour utiliser un dossier local, remplacer dans `docker-compose.yml` le volume du service `bitnet` par exemple par `./bitnet-models:/models`, puis :
```bash
# Télécharger le modèle (une fois)
pip install huggingface_hub && huggingface-cli download microsoft/BitNet-b1.58-2B-4T-gguf --local-dir ./bitnet-models/BitNet-b1.58-2B-4T
docker compose --profile bitnet up -d
```

**Synthèse vocale** (`tts/`) — Edge TTS transmet le texte à Microsoft, même lorsque le serveur HTTP est installé sur ce PC. FFmpeg ou PyAV convertit le résultat en WAV. La variable `TTS_VOICE` vaut `fr-FR-DeniseNeural` par défaut.

**Transcription** (`stt/`) — faster-whisper décode l’audio en mémoire, détecte la parole et transcrit sur le processeur du PC. `WHISPER_MODEL` vaut `base` par défaut.

### Voix sous Windows sans Docker

Depuis la racine du dépôt, préparer l’environnement Python 3.11 ou 3.12 une seule fois si nécessaire.

```powershell
py -3.12 -m venv akasha-models/.venv-voice
akasha-models/.venv-voice/Scripts/python.exe -m pip install -r akasha-models/stt/requirements.txt -r akasha-models/tts/requirements.txt
```

Dans un premier terminal PowerShell, démarrer la transcription sur la boucle locale. Ces commandes utilisent le modèle déjà en cache. Sur un nouveau poste, omettre la ligne `HF_HUB_OFFLINE` lors du premier lancement pour autoriser son téléchargement. Le modèle `small` est une alternative plus légère.

```powershell
$env:HF_HUB_OFFLINE = '1'
$env:WHISPER_MODEL = 'dropbox-dash/faster-whisper-large-v3-turbo'
$env:STT_HOST = '127.0.0.1'
akasha-models/.venv-voice/Scripts/python.exe akasha-models/stt/server.py
```

Pour la lecture des réponses, démarrer aussi la synthèse dans un second terminal à la racine du dépôt.

```powershell
$env:TTS_HOST = '127.0.0.1'
akasha-models/.venv-voice/Scripts/python.exe akasha-models/tts/server.py
```

Ces commandes conservent le profil Akasha. Les adresses de `voice_router.yaml` doivent correspondre aux ports 8766 pour la transcription et 8765 pour la synthèse. Arrêter chaque serveur avec Ctrl+C dans son terminal.

Dans le chat, autoriser le micro au premier enregistrement. Si plusieurs entrées sont disponibles, annuler puis utiliser la flèche à côté du micro pour en choisir une autre. Cocher la synthèse pendant un enregistrement autorise la lecture de cette seule réponse. La lecture reste désactivée pour le message suivant.

## Installation depuis le CLI Akasha

Depuis le poste client, vous pouvez installer et démarrer les services sans lancer Docker Compose à la main :

```bash
# Depuis le dépôt Akasha (ou avec AKASHA_MODELS_DIR pointant vers ce répertoire)
akasha services install --ollama
akasha services install --voice
akasha services install --bitnet
# ou tout : akasha services install --all
```

Le CLI met à jour automatiquement `llm_router.yaml` et `voice_router.yaml` dans le data_dir (localhost). Le répertoire contenant ce `docker-compose.yml` est détecté via la variable d'environnement **`AKASHA_MODELS_DIR`**, ou en exécutant la commande depuis le dépôt Akasha (dossier parent contenant `akasha-models`), ou avec `akasha services install --compose-dir <chemin>`. Voir `akasha services --help`.

## URLs pour Akasha

Une fois les services démarrés, configurez le **data_dir** d’Akasha :

**llm_router.yaml** (déjà documenté dans `spec/llm_router.example.yaml`) :

```yaml
providers:
  ollama:
    base_url: "http://localhost:11434"   # ou http://<host>:11434
  bitnet:
    base_url: "http://localhost:8080"
```

**voice_router.yaml** (copier depuis `spec/voice_router.example.yaml`) :

```yaml
tts:
  base_url: "http://localhost:8765"   # service TTS (Pocket TTS / moshi-server TTS)
stt:
  base_url: "http://localhost:8766"   # service STT (moshi-server STT)
```

Si les services tournent sur une autre machine, remplacer `localhost` par l’IP ou le hostname.

## TTS/STT (Docker ou alternatives)

Ce dépôt fournit des images Docker pour TTS et STT compatibles avec le daemon Akasha :

- **TTS** (`./tts`) utilise Edge TTS avec FFmpeg ou PyAV.
- **STT** (`./stt`) utilise faster-whisper.

Le daemon Akasha appelle :
- **TTS** : `POST {tts.base_url}/tts` avec `{"text": "..."}`, réponse = corps binaire WAV.
- **STT** reçoit un `POST {stt.base_url}/stt` avec l’audio brut (WebM/Opus, WAV, Ogg…). La réponse JSON est de la forme `{"text": "..."}`. Une capture silencieuse renvoie un texte vide.

Pour tester les deux services depuis le dossier `akasha-models`, dans un environnement virtuel Python, exécuter les commandes suivantes.

```bash
python -m pip install -r requirements-test.txt
python -m unittest stt.test_server tts.test_tts
```

**Alternatives hors Docker** (Kyutai) :
- **moshi-server** (Rust) : [kyutai-labs/moshi](https://github.com/kyutai-labs/moshi) — STT : `moshi-server worker --config configs/config-stt-en_fr-hf.toml` (8766), TTS : `moshi-server worker --config configs/config-tts.toml` (8765).
- **Pocket TTS** : `pip install pocket-tts`, puis serveur HTTP et `tts.base_url` dans `voice_router.yaml`.
