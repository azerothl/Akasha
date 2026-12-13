# Pilote local Akasha Brain

Akasha peut transmettre à Brain la lecture et la préparation d’une modification dans un projet choisi. Le panneau de suivi affiche la proposition et le verdict de Windows Sandbox. La revue et l’application ont lieu dans le bureau Brain.

## Activer le profil

Utilisez l’édition Expert d’Akasha, qui autorise les outils MCP dans la conversation. Sur Windows, préparez une installation Brain de confiance, son Python portable qualifié, un dossier de projet et un dossier de propositions à l’extérieur du projet. Utilisez le [scénario commun de qualification](https://github.com/azerothl/akasha-brain/issues/32) pour la première utilisation.

Ajoutez cette entrée à `mcpServers` dans le fichier `mcp.json` du répertoire de données d’Akasha. Adaptez les chemins absolus à votre installation.

```json
{
  "mcpServers": {
    "akasha_brain": {
      "command": "C:/apps/akasha-brain/.venv/Scripts/python.exe",
      "args": [
        "C:/apps/akasha-brain/scripts/akasha-mcp.py",
        "--host-pilot",
        "--project", "C:/pilot/project",
        "--runs", "C:/pilot/proposals",
        "--python-runtime", "C:/apps/akasha-brain/python-portable"
      ]
    }
  }
}
```

Si `tools_policy.yaml` contient déjà une section `mcp_servers`, autorisez explicitement cette clé dans la section existante. Utilisez une version de Brain qui prend en charge `--host-pilot`. Brain publie alors uniquement les trois outils projet et Akasha limite aussi le catalogue de cette clé à ces outils.

```yaml
mcp_servers:
  akasha_brain:
    enabled: true
    allowed_tools: [project_inspect, project_prepare, project_status]
```

Pour le banc jetable, ajoutez ces réglages au niveau racine de la politique isolée. `allowed_tools` au niveau racine ne sélectionne aucun profil. Vérifiez la politique chargée via `GET /api/tools/effective` avant la revue. Les outils de commande et d’écriture doivent être refusés.

```yaml
default_profile: brain_pilot
tool_profiles:
  brain_pilot:
    - mcp_akasha_brain_project_inspect
    - mcp_akasha_brain_project_prepare
    - mcp_akasha_brain_project_status
allowed_commands: []
allowed_write_paths: []
```

Avec le daemon actif, lancez `akasha mcp start --server akasha_brain`. Le serveur MCP stdio existant n’accepte qu’un rattachement à la fois. Pour désactiver le pilote, lancez `akasha mcp stop` et retirez l’entrée du fichier de configuration.

## Suivre une proposition

Demandez dans la conversation une modification du projet déjà configuré. Précisez le fichier relatif, le test à utiliser et les fichiers d’entrée nécessaires. Le parcours de préparation utilise `mcp_akasha_brain_project_inspect` et `mcp_akasha_brain_project_prepare`. Relevez l’identifiant retourné par Brain. Dans **Santé du système** en mode expert, saisissez cet identifiant dans **Akasha Brain** et actualisez le statut. Gardez le même identifiant lors d’une reconnexion et réutilisez les mêmes dossiers.

Pour une proposition validée, le panneau affiche la cible, le test, le diff exact et son SHA-256, ainsi que l’échéance et le dossier de proposition. Ouvrez ce dossier dans **Proposition du projet** sur le bureau Brain, avec le même projet sélectionné, pour examiner le diff et décider de son application. Un test en échec ou une préparation indisponible est signalé dans le suivi ou dans la réponse de l’outil si Brain refuse la demande avant sa mise en file.

## Rejouer le pilote Windows

Le profil `--host-pilot` requiert [Brain #36](https://github.com/azerothl/akasha-brain/pull/36) ou une version qui fournit les mêmes trois outils. Lancer le test avec un daemon Expert, une copie de Brain contenant `examples/host-pilot`, son interpréteur MCP et le Python portable qualifié. Fermer au préalable les autres instances de Windows Sandbox.

```powershell
python -B spec/dev/quality/replay_brain_pilot.py --daemon C:/test/akasha-daemon.exe --brain C:/test/brain --python C:/test/brain/.venv/Scripts/python.exe --runtime C:/test/python-portable --out C:/test/replays
```

Le script crée un dossier jetable par exécution. Il contrôle l’inspection, le refus hors projet, le refus de l’application via MCP, la validation de `VALUE = 2`, le rejet de `VALUE = 3` par le test invité, la reconnexion aux deux propositions et la désactivation. Il ne donne aucun accord. Le fichier `result.json` contient des chemins locaux et le diff. Gardez-le en local.

Pour compléter le contrôle dans le bureau, ouvrez le projet jetable et le dossier indiqué par `2.status.proposal_path`. Sans cocher la case d’accord, vérifiez que le bouton d’application laisse `value.py` intact. Cochez la case après examen et appliquez le diff, puis exécutez `python -B check.py` dans le projet. Sur une copie neuve, modifiez la cible après préparation. L’application doit être refusée et la modification conservée.

## Approbation intégrée expérimentale

Cette option reste **désactivée par défaut**. Elle utilise le [contrat v1 de Brain](https://github.com/azerothl/akasha-brain/blob/67c14eb/docs/host-approval-v1.md). Sans association ou sans Windows Hello, utilisez la revue du bureau Brain.

1. Sur le poste de qualification, fixez à la compilation de Tauri `AKASHA_BRAIN_WINDOWS_HELLO=1` et `AKASHA_BRAIN_REVIEW_PYTHON` au chemin absolu du Python de confiance. Vérifiez que `python -I -B -c "from akasha_brain import host_approval"` fonctionne avec cet interpréteur. Le service MCP et la vue ne choisissent aucun exécutable.
2. Actualisez le statut d’une proposition validée. La fenêtre non associée affiche une clé publique éphémère et la session Windows. Sur le canal d’administration Brain, associez manuellement cette instance dans `%LOCALAPPDATA%/AkashaBrain/trusted-project-hosts.json`. Conservez les autres associations. L’entrée `akasha` contient `user` (session affichée), `public_key` (64 chiffres hexadécimaux), `project` et `runs` (chemins absolus de confiance du profil), et `scope` calculé par `akasha_brain.project_common.project_scope(Path(project))`. Vérifiez ces données indépendamment du modèle. La clé privée Ed25519 reste en mémoire dans le processus natif et change au redémarrage. Retirer l’entrée révoque l’association.
3. Actualisez de nouveau. Comparez le projet, la session, la cible, le test, le diff exact et l’empreinte. **Refuser** termine la revue sans signature. **Approuver ce diff…** relit la proposition et vérifie que l’association et le diff correspondent à la revue affichée. La demande Windows Hello mentionne le fichier et le SHA-256. Annulez en cas de divergence.
4. Seul un retour positif de Windows autorise le processus natif à signer. Le reçu est valable au plus 90 secondes et ne dépasse jamais l’échéance de la proposition. Brain le vérifie et réutilise le service d’application du bureau. Après interruption, actualisez le statut du même identifiant avant toute autre action. Contrôlez le fichier et le journal si le résultat est incertain. Aucun renvoi automatique de l’accord n’a lieu.

Windows Hello vérifie la présence de l’utilisateur. La clé de session est logicielle. Réservez ce pilote aux profils dans lesquels l’agent ne peut ni contrôler le processus natif ni écrire dans l’installation, le registre ou les propositions. L’association se fait hors de la conversation. La révision manuelle du bureau reste accessible avec le chemin de proposition lorsque l’approbation intégrée est indisponible.

Pour tester le pont, placez la racine de Brain dans `PYTHONPATH` et exécutez `python -B -m pytest -q spec/dev/quality/test_brain_review.py` depuis Akasha. Les neuf tests utilisent une clé éphémère, un registre jetable et un verdict simulé. Pour le parcours réel, utilisez le projet jetable précédent et sa configuration isolée, réactivez le profil et vérifiez le refus, la révocation après ouverture de la revue et la cible modifiée. Sur une proposition intacte, un accord réussi doit afficher un reçu, produire exactement les octets du remplacement testé et réussir `python -B check.py`. Après reconnexion, le statut doit indiquer l’application sans nouvelle écriture.
