# Relier Codex, ZCode ou Claude Code à Akasha

Le client MCP choisi lance **akasha coding serve** sur l’hôte. Il peut lire une consigne relue par toi et rendre une proposition en texte brut. Ce n’est ni un fournisseur de modèles ni une autorisation de modifier le dépôt. Le client conserve son compte, ses propres outils et ses propres autorisations.

## 1. Choisir ce que tu partages

Compile avec `cargo build --locked -p akasha-cli` et vérifie que `akasha coding --help` décrit les cinq commandes. Les exemples utilisent le binaire ainsi construit, pas celui d’une ancienne release.

Dans PowerShell 7, depuis la racine du dépôt :

```powershell
$cli = (Resolve-Path .\target\debug\akasha.exe).Path
$session = 'Propose deux libellés courts pour le bouton de recherche. Ne modifie rien.' | & $cli coding share $HOME
& $cli coding config $session codex
```

Sous Linux ou macOS :

```sh
cli="$PWD/target/debug/akasha"
session=$(printf '%s' 'Propose deux libellés pour le bouton de recherche.' | "$cli" coding share "$HOME")
"$cli" coding config "$session" codex
```

Remplace le texte par ta demande ou un extrait relu. Le programme ne prend que l’entrée standard, pas la conversation entière. Choisis un dossier parent **privé, local, hors du dépôt et non synchronisé**. Les données sont stockées en clair. N’inclus ni secret ni information que le fournisseur du client ne doit pas voir.

## 2. Connecter un seul client

`coding config` affiche le bloc à intégrer ; aucun réglage n’est modifié automatiquement. Garde le chemin complet, les arguments et l’empreinte ensemble. Ne publie pas ces paramètres.

| Client | Dernier argument | Où placer le bloc |
|---|---|---|
| [Codex](https://learn.chatgpt.com/docs/extend/mcp?surface=cli) | `codex` | Section TOML dans `.codex/config.toml` d’un espace de travail privé et approuvé. Vérifie avec `codex mcp get akasha_coding`. |
| [ZCode](https://zcode.z.ai/en/docs/mcp-services) | `zcode` | Settings → MCP Servers → Workspace → JSON. Colle le bloc `mcpServers`, vérifie le serveur et recharge la session. |
| [Claude Code](https://code.claude.com/docs/en/mcp) | `claude` | Fusionne l’entrée `akasha_coding` sous `mcpServers` dans le `.mcp.json` d’un projet privé. Ne remplace pas les autres serveurs. Vérifie le chemin avant d’accepter. |
| Autre client MCP stdio | `mcp` | Bloc JSON commun `mcpServers`, si pris en charge. |

Ouvre une session dans un dossier de travail vide et demande au client : « Utilise uniquement `akasha_coding_read` pour lire le brief, puis envoie ta suggestion avec `akasha_coding_propose` dans le champ `proposal`. Ne touche à aucun fichier. » La liste doit contenir **uniquement ces deux outils** pour ce serveur. Sinon, coupe cette connexion.

## 3. Lire ou révoquer

```powershell
& $cli coding review $session
# Si la demande est encore en attente, pour l’annuler :
& $cli coding revoke $session
```

Un retour `pending` signifie qu’il n’y a pas encore de proposition. `proposed` contient du texte **non fiable** (`trusted: false`, `applied: false`) à examiner, jamais des instructions à exécuter. `revoked` clôt la demande. Pour un autre essai ou un autre client, recrée un partage et remplace l’entrée précédente.

- Limite : 24 000 octets UTF-8 par texte, une proposition par partage, une heure à compter de `share`. Le serveur refuse un brief modifié et exige une lecture dans la même connexion avant la réponse.
- Le serveur ne donne accès ni aux fichiers du projet, ni au profil, ni aux outils d’exécution. Il ne restreint pas les droits déjà accordés au client indépendamment de ce serveur. Ce n’est pas une isolation contre un autre processus disposant des droits de ton compte.
- Retire l’entrée du client une fois terminé, y compris avant de changer de binaire. L’expiration ou la révocation empêche les nouveaux appels ; elle n’efface ni les fichiers du partage, ni les copies éventuellement reçues par le client. Supprime ensuite le dossier de cette session si tu ne veux pas le conserver.

Akasha CLI n’amorce pas le profil et ne contacte pas le daemon dans ce mode. Le même échange v1 est lisible avec `aos-mcpd coding review` sur l’hôte Akasha OS Preview.
