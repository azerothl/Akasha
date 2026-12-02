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

Avec le daemon actif, lancez `akasha mcp start --server akasha_brain`. Le serveur MCP stdio existant n’accepte qu’un rattachement à la fois. Pour désactiver le pilote, lancez `akasha mcp stop` et retirez l’entrée du fichier de configuration.

## Suivre une proposition

Demandez dans la conversation une modification du projet déjà configuré. Précisez le fichier relatif, le test à utiliser et les fichiers d’entrée nécessaires. Le parcours de préparation utilise `mcp_akasha_brain_project_inspect` et `mcp_akasha_brain_project_prepare`. Relevez l’identifiant retourné par Brain. Dans **Santé du système** en mode expert, saisissez cet identifiant dans **Akasha Brain** et actualisez le statut. Gardez le même identifiant lors d’une reconnexion et réutilisez les mêmes dossiers.

Pour une proposition validée, le panneau affiche la cible, le test, le diff exact et son SHA-256, ainsi que l’échéance et le dossier de proposition. Ouvrez ce dossier dans **Proposition du projet** sur le bureau Brain, avec le même projet sélectionné, pour examiner le diff et décider de son application. Un test en échec ou une préparation indisponible est signalé dans le suivi ou dans la réponse de l’outil si Brain refuse la demande avant sa mise en file.
