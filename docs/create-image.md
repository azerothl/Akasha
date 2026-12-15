# Créer une image dans Akasha

Le panneau **Créer une image** (menu Espace de travail) lance **stable-diffusion.cpp** sur le
poste. Le moteur et les poids ne sont ni inclus, ni téléchargés automatiquement. Utilisez
une version de [sd-cli](https://github.com/leejet/stable-diffusion.cpp) de confiance et un
[checkpoint complet compatible avec `--model`](https://github.com/leejet/stable-diffusion.cpp/blob/master/docs/models/sd.md).
Un modèle de langage Ollama ou le modèle intégré d’Akasha ne génère pas d’images.

Lancez l’application de bureau depuis l’environnement configuré :

```powershell
$env:AKASHA_CREATE_IMAGE_ENGINE = 'D:\IA\sd-cli.exe'
$env:AKASHA_CREATE_IMAGE_MODEL = 'D:\IA\checkpoints\modele.safetensors'
# Lancez Akasha depuis ce terminal, par exemple npm run tauri dev depuis apps/akasha-ui.
```

Sous Linux ou macOS, exportez les deux variables avec des chemins absolus avant
le lancement. Rouvrez l’application si vous avez changé leur valeur. Vérifiez
d’abord que le même moteur et le même modèle répondent avec `sd-cli --model …` ;
cette première version ne gère pas les modèles à composants séparés.

## Utilisation

1. Décrivez l’image. Ajustez, si nécessaire, les dimensions (256–1 024, multiples de 64),
   les étapes (1–50), la graine et le prompt négatif.
2. Sélectionnez **Générer**. L’indicateur tourne pendant que le moteur travaille, sans
   inventer de pourcentage. **Annuler la génération** arrête le processus lancé par
   Akasha ; le délai maximal est de 15 minutes.
3. Les seules générations ajoutées à l’historique sont les sorties terminées avec un
   PNG décodable aux dimensions demandées. Après redémarrage, l’historique affiche
   les 50 dernières entrées. Les résultats restent dans le dossier local de
   données de l’application, sous `create-image`. Ce dossier contient aussi les
   prompts et les préréglages : sauvegardez ou effacez ses données comme des fichiers locaux.
4. **Réutiliser les réglages** recharge ceux d’une image. Enregistrez jusqu’à
   20 préréglages nommés ; enregistrer de nouveau sous le même nom le remplace.

Il s’agit d’un panneau de bureau, pas d’un nouvel outil automatique de l’agent.
Pas d’import du `.aospkg`, de vidéo, de masques ni de
calques dans ce lot. Le cœur Rust de Create Image est indépendant du shell Tauri ;
le format de persistance d’Akasha OS et son stockage restent inchangés.

Akasha ne contacte aucun service réseau pour ce flux. Le binaire configuré
s’exécute toutefois avec les droits du compte qui a lancé l’application, hors
du bac à sable des plugins WASM : n’utilisez pas un binaire issu d’un projet
ou d’une source non fiable.
