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

## Rejouer le pilote Windows

Le profil `--host-pilot` requiert [Brain #36](https://github.com/azerothl/akasha-brain/pull/36) ou une version qui fournit les mêmes trois outils. Lancer le test avec un daemon Expert, une copie de Brain contenant `examples/host-pilot`, son interpréteur MCP et le Python portable qualifié. Fermer au préalable les autres instances de Windows Sandbox.

```powershell
python -B spec/dev/quality/replay_brain_pilot.py --daemon C:/test/akasha-daemon.exe --brain C:/test/brain --python C:/test/brain/.venv/Scripts/python.exe --runtime C:/test/python-portable --out C:/test/replays
```

Le script crée un dossier jetable par exécution. Il contrôle l’inspection, le refus hors projet, le refus de l’application via MCP, la validation de `VALUE = 2`, le rejet de `VALUE = 3` par le test invité, la reconnexion aux deux propositions et la désactivation. Il ne donne aucun accord. Le fichier `result.json` contient des chemins locaux et le diff. Gardez-le en local.

Pour compléter le contrôle dans le bureau, ouvrez le projet jetable et le dossier indiqué par `2.status.proposal_path`. Sans cocher la case d’accord, vérifiez que le bouton d’application laisse `value.py` intact. Cochez la case après examen et appliquez le diff, puis exécutez `python -B check.py` dans le projet. Sur une copie neuve, modifiez la cible après préparation. L’application doit être refusée et la modification conservée.

## Approbation intégrée expérimentale

Cette option reste **désactivée par défaut**. Elle dépend du [prototype de contrat Brain v1](https://github.com/azerothl/akasha-brain/pull/35) et d’un signataire distinct, authentifié et protégé sur le poste. Le bureau Brain reste disponible. La présence d’un service local, le nom de l’hôte et le compte Windows ne suffisent pas à établir la confiance.

1. Le panneau Expert compare le SHA-256 du diff exact en UTF-8, fins de ligne comprises, à celui du verdict. Il demande ensuite au pont natif de relire la proposition. Le daemon et le serveur MCP ne disposent d’aucune route d’approbation.
2. Le pont retrouve l’association `akasha` du registre Brain pour la session Windows interactive (`DOMAINE\compte:numéro_de_session`). Il vérifie le projet, la cible, le test, le dossier de proposition, le diff et l’échéance. Le panneau affiche le dossier et la session renvoyés par le pont. Un refus local termine la revue sans demander de signature.
3. **Approuver ce diff…** relit la proposition et compare son empreinte et celle de l’association à la revue affichée. Le signataire doit confirmer séparément la présence et l’accord de l’utilisateur. Brain valide le reçu Ed25519 à usage unique et applique la proposition. La durée du reçu est limitée à 90 secondes et à l’échéance de la proposition.
4. Si la connexion est perdue, actualisez le même identifiant. La récupération consulte uniquement l’état. Le résultat `application_in_doubt` demande une vérification dans Brain. Aucun accord n’est renvoyé automatiquement.

### Contrat de déploiement à qualifier

Les deux chemins absolus `AKASHA_BRAIN_REVIEW_PYTHON` et `AKASHA_BRAIN_REVIEW_SIGNER` sont fixés **à la compilation de Tauri** sur un poste de qualification Windows. Le premier désigne un interpréteur isolé dans lequel Brain, ses contrats et ses dépendances sont installés et importables avec `-I`. Le second désigne un exécutable de signature indépendant. Aucun binaire de signature et aucune clé ne sont fournis. Le pont ne reçoit aucun chemin d’exécution du modèle ou de la vue.

Le signataire reçoit sur son entrée standard un objet JSON UTF-8 avec `project`, `view`, `diff` et `payload`. Il doit authentifier l’appelant et la session, vérifier l’association et les empreintes, présenter le projet, la cible, le test et le diff exact sur une surface protégée, puis exiger une confirmation humaine. En cas d’accord, il signe les octets décodés de `payload` et renvoie `{"decision":"approve","signature":"<base64>"}`. Un refus renvoie `{"decision":"reject"}`. Le reçu et la clé restent hors du modèle et du panneau.

Ne pas activer ce prototype si les outils de l’agent peuvent piloter la confirmation, écrire dans l’installation, le registre ou les propositions, ou utiliser la clé. Le déploiement exige encore la qualification de ces protections et les deux pilotes hôtes prévus dans [Brain #33](https://github.com/azerothl/akasha-brain/issues/33).

Pour tester la logique avec une copie de Brain intégrant les deux prototypes, placer sa racine dans `PYTHONPATH` et exécuter `python -B -m pytest -q spec/dev/quality/test_brain_review.py` depuis Akasha. Ces tests utilisent une clé éphémère, un registre jetable et une validation du bac simulée. Vérifier que les six tests ont été exécutés. Le test du bac réel est celui de la section précédente.
