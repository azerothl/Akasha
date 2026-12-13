# Illustration Studio dans Akasha

Ce premier port concerne l’échange de scènes avec Akasha OS Preview. Dans
**Espace de travail → Illustration Studio**, ouvrez le fichier `.scene.yaml`
d’un projet Illustration Studio. La scène de démo permet de prendre en main
le panneau sans installer de moteur.

- Choisissez un objet dans la liste ou cliquez sur un volume dans l’aperçu.
- Modifiez la position locale X/Y/Z d’un groupe ou d’un volume, en mètres,
  puis sélectionnez **Appliquer la position**.
- **Exporter la scène YAML** télécharge une nouvelle copie. Le fichier importé
  n’est jamais modifié ; ouvrez la copie dans Akasha OS pour poursuivre l’édition.
- **Exporter l’aperçu SVG** télécharge la vue de travail, pas un rendu final.

L’échange reprend le contrat [ProjectFile v1](https://github.com/azerothl/akasha-os/blob/main/crates/aos-scene/src/project.rs)
et les [conventions ADR-0011](https://github.com/azerothl/akasha-os/blob/main/docs/adr/0011-scenegraph-numeric-conventions.md) :
repère direct, Y vertical, transformations locales et quaternions xyzw. Le panneau
conserve les autres champs du fichier, notamment les caméras, lumières et références
d’actifs. Les projets contenant des verrous, une animation ou un historique
restent en lecture seule et peuvent être réexportés sans modification.

Le fichier est lu localement, sans démarrer d’agent, sans charger de ressource
externe et sans accès réseau. Une référence de maillage GLB est conservée et
affichée par un repère : son contenu n’est ni chargé ni inclus dans la copie.
Pour retrouver le maillage complet dans Akasha OS, conservez également les
actifs à leur emplacement d’origine.

Limites de ce lot : 512 Kio par fichier, 384 nœuds, profondeur de 32, version
1 et YAML sans alias ni balises personnalisées ; pas de rendu caméra ou Blender, de génération de maillage,
de pose ou d’animation. L’aperçu isométrique dessine les volumes du SceneGraph,
sans prétendre reproduire les matériaux ou la lumière du rendu beauté.
