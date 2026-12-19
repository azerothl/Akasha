# Discussions avec des agents personnalisés

1. Dans la barre latérale, cliquez sur **Créer un agent**. Donnez-lui un nom et un rôle, par exemple « Relis mes brouillons en distinguant erreurs et suggestions ».
2. Gardez le routage Akasha ou choisissez **Codex** ou **Claude Code**. Sélectionnez les outils autorisés puis **Créer et discuter**.
3. Rouvrez une discussion sous le nom de son agent pour la poursuivre. Le bouton **Nouvelle discussion** du groupe ouvre un fil indépendant avec le même agent. Le bouton général ouvre un fil avec Akasha.

Le profil est enregistré dans `agent_profiles/` du répertoire de données. Le renommer conserve les fils. Modifier ses consignes, ses permissions ou son fournisseur s'applique aux prochains messages, y compris dans les fils existants. Archiver masque la création de nouveaux fils dans ce groupe et conserve l'historique.

## Choisir les outils de chaque agent

Chaque agent commence sans outil. Dans **Modifier l’agent → Outils**, recherchez un nom ou une description. Le catalogue regroupe les outils intégrés, la date et l'heure et les outils MCP détectés. Cliquez sur **Actualiser** après la connexion d’un serveur MCP.

- **Tout sélectionner** et **Tout désélectionner** s’appliquent aux outils affichés. Effacez le filtre pour agir sur le catalogue entier.
- **Sélection** affiche les outils cochés. Utilisez **Tout afficher** pour revenir au catalogue.
- **Enregistrer** conserve la liste explicite pour les prochains messages de cet agent. Un nouvel outil ajouté ultérieurement reste décoché.

La politique globale reste prioritaire. Un outil bloqué peut être coché en prévision d’un changement de politique. Il reste inaccessible tant que le blocage est actif. Certains outils nécessitent aussi une configuration, un appareil ou un projet Studio. Les demandes d’approbation suivent les mêmes règles que dans le chat principal.

Les outils de fichiers utilisent le dossier dédié `agent_files/<identifiant>/` comme espace de travail. Les commandes, les services connectés et les outils de gestion des notes ou du calendrier peuvent agir en dehors de ce dossier. Ne sélectionnez que les accès utiles au rôle de l’agent.

## Utiliser un compte Codex ou Claude Code

Installez un CLI officiel récent accessible dans le PATH du daemon (exécutable natif sous Windows). Connectez-vous dans un terminal du même utilisateur avec `codex login` ou `claude auth login`. Relancez Akasha après une modification du PATH. Dans le profil, **Vérifier** interroge le CLI et `default` laisse le CLI choisir le modèle. Akasha ne copie pas les jetons dans le profil.

Pour changer le fournisseur principal de la catégorie conversation, saisissez `/models set conversation codex default` ou `/models set conversation claude-code default`. Cette modification touche aussi les agents qui héritent du routage Akasha. Notez votre route précédente avec `/routes` pour la rétablir.

Les CLI traitent du texte et renvoient la réponse en fin de génération. Le compte et ses quotas restent gérés par le fournisseur. Autorisez le modèle distant sous la zone de saisie pour chaque demande. Il peut recevoir le rôle, l'historique et les résultats des outils. Un agent configuré explicitement sur un CLI ne bascule pas sur un autre fournisseur en cas d'échec.

Pour Codex, Akasha crée un fil éphémère via `codex app-server` sur l’entrée et la sortie standard. Le CLI doit accepter une liste vide d’environnements pour le fil et chaque tour et confirmer `isolatedDynamicTools` avec une liste vide d’outils. Sans cette confirmation, Akasha ne transmet pas le message. Utilisez une version récente de Codex telle que `0.179.0`, testée sous Windows. La version `0.153.4` est incompatible.

Pour Claude Code, Akasha vérifie la présence des options de restriction, désactive les outils intégrés et Chrome et impose une configuration MCP vide.

Voir les guides officiels de [Codex](https://developers.openai.com/codex/app-server/) et de [Claude Code](https://code.claude.com/docs/en/cli-reference).
