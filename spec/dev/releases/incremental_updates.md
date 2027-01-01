# Mises à jour de l’application et du moteur

Le ticket [#369](https://github.com/azerothl/Akasha/issues/369) étend le programme
de mise à jour Windows aux distributions complètes CPU et CUDA. Les installations
issues du MSI ou de NSIS seul restent indépendantes du moteur. Pour les migrer,
installer une première fois l’archive complète compatible et utiliser le raccourci
**Akasha Desktop**. Les modifications de cette branche ne changent aucune version
publique.

## Réglages et consentement

Les préférences se trouvent dans **Paramètres → Système → Général → Mises à jour**.
Le fichier `.akasha-update/preferences.json` de l’installation est partagé par
l’application, le daemon et la CLI. Les valeurs par défaut sont les suivantes.

```json
{"auto_check": true, "auto_download": true, "auto_install": false, "channel": "stable"}
```

- Le daemon vérifie le canal au démarrage puis toutes les 24 heures. Le travail
  est asynchrone. `AKASHA_AUTO_UPDATE=0` désactive les opérations automatiques.
  Si le daemon tournait déjà, l’interface actualise les résultats de plus
  d’une minute au lancement avant toute installation automatique.
  **Vérifier maintenant** vérifie le manifeste sans préparer les fichiers.
- La bannière montre les versions, les notes, la progression par composant et
  les erreurs. **Plus tard** masque une version et un canal pendant la session.
  L’installation manuelle demande confirmation. Si la version change pendant
  le téléchargement, une nouvelle confirmation est nécessaire.
- L’installation automatique exige l’activation explicite des trois options.
  Elle est réservée au premier démarrage de l’interface dans la session,
  pendant les 60 premières secondes, sans interaction, après une temporisation
  de 1,5 seconde. Tout travail engagé reporte la mise à jour. Changer de canal
  désactive l’installation automatique.
- `akasha update check` partage le canal et respecte le choix du téléchargement.
  `akasha update install` demande confirmation, sauf avec `--yes`. Fermer
  l’interface avant d’utiliser cette commande. La CLI ne ferme aucune fenêtre.

## Publication et origine des fichiers

Le workflow Release construit les archives complètes avec `akasha-ui.exe` à
côté de `akasha.exe`, `akasha-daemon.exe` et `akasha-tui.exe`. Le MSI et
l’installeur NSIS restent distribués pour les installations séparées.
`scripts/ci/package_updates.py` compare le moteur des archives simple et
complète, puis génère deux manifestes au format V1 pour chaque cible
`windows-x86_64` et `windows-x86_64-cuda`.

| Manifeste | Contenu |
|---|---|
| `akasha-update-<cible>.json` | Moteur, CLI, TUI, ressources et éventuelles DLL CUDA. Compatible avec les anciens helpers. |
| `akasha-update-desktop-<cible>.json` | Mêmes composants et exécutable Tauri. Requis si l’interface est installée à côté du moteur. |

Le tag technique `updates-vX.Y.Z` du dépôt public `azerothl/Akasha_app` porte
les composants. Le workflow met ensuite à jour le pointeur `updates-stable`
ou `updates-preview`. Les préversions n’actualisent pas le site stable.
Les tags de bêta grand public restent exclus du déclenchement automatique
de Release. La publication nécessite `AKASHA_UPDATE_PUBLISH_TOKEN` ou un
jeton de dispatch avec le droit d’écriture correspondant.

Le helper limite le flux par défaut aux téléchargements HTTPS du dépôt public
et à ses redirections GitHub. Les SHA-256 du manifeste couvrent chaque ZIP et
chaque fichier. L’authenticité repose sur HTTPS et le dépôt de publication,
sans signature détachée du manifeste. Tauri détermine le répertoire depuis
son propre exécutable et vérifie que le daemon appartient à cette installation.
Aucune commande IPC de mise à jour ne prend d’URL ni de chemin de binaire.

Pour un serveur privé explicitement choisi par `--api-url` ou
`AKASHA_APP_BASE_URL`, exposer `api/latest.json` avec `version`,
`update_manifests[cible]` et `desktop_update_manifests[cible]`, éventuellement
sous `channels.stable` et `channels.preview`. En test uniquement, une base
explicite `http://127.0.0.1:PORT` enferme toutes les requêtes sur cette origine.

## Installation et reprise

1. Vérifier la cible, le canal, la version, les fichiers obligatoires, les chemins
   et les tailles. Réutiliser les fichiers et les ZIP déjà vérifiés.
2. Préparer `.akasha-update/plan.json`. Le helper contrôle les tâches en attente,
   en cours ou suspendues pour une réponse, les fenêtres et les processus de
   l’installation. Si le redémarrage est autorisé, le client quitte lui-même.
3. Le helper détaché attend la sortie du client, reprend le verrou exclusif,
   revalide le plan et l’activité puis sauvegarde les fichiers avant remplacement.
   Le journal `transaction.json` référence les sauvegardes. Une copie des bases
   et des configurations à la racine du profil reste dans le profil privé pendant
   l’opération. Modèles, plugins et documents restent hors du périmètre remplacé.
4. Redémarrer le moteur avec le même port et le même profil. Vérifier le PID,
   la version et la santé via `/api/status`. Le nouveau client confirme son PID et
   sa version dans `client-ready.json` après son premier échange réussi avec le
   daemon. La transaction n’est validée qu’après ces vérifications.
5. En cas d’échec, restaurer fichiers et profil. Après une interruption, présenter
   la reprise pour confirmation. Une version en échec ne relance pas une boucle
   d’installations automatiques. Si le répertoire est protégé en écriture, aucun
   contournement de l’autorisation Windows n’est tenté.

Sur Linux et macOS, la découverte utilise `api/latest.json` et ouvre la page de
la version stable d’Akasha_app pour l’installation selon le mode de distribution
de la plateforme. L’application ne remplace pas un AppImage ou un bundle macOS
en cours d’exécution.

## Vérification reproductible

Depuis la racine du dépôt, ces commandes couvrent les manifestes, les canaux,
les fichiers corrompus, les refus, le journal, la restauration du profil et les
archives des autres plateformes.

```powershell
python -m unittest discover -s scripts/ci/tests -p "test_*updates.py" -v
python scripts/ci/check_portable_updates.py --installed-version 0.13.0
Set-Location apps/akasha-ui
npm run test
npx playwright test --config playwright.update.config.ts
```

Pour la recette native, compiler deux versions distinctes avec le helper et le
client intégrés. Utiliser deux copies des sources, synchroniser chaque version
avec `scripts/sync-release-version.py`, puis suivre les options de compilation
de `.github/workflows/release.yml`. Placer dans `target/qualification/old`
et `target/qualification/new` les exécutables `akasha.exe`, `akasha-tui.exe`,
`akasha-ui.exe`, `akasha-daemon.exe` (CPU) et `daemon-cuda.exe` (daemon CUDA).
Il faut Python 3.11 ou supérieur, psutil, Node, les dépendances npm du client,
WebView2 et les DLL de la version de CUDA utilisée sous `CUDA_PATH`.

```powershell
$common = @('--bins','target/qualification','--versions','0.13.2','0.13.3')
python scripts/ci/test_desktop_update.py @common --target windows-x86_64 --output target/qualification/cpu
python scripts/ci/test_desktop_update.py @common --target windows-x86_64-cuda --output target/qualification/cuda
python scripts/ci/test_desktop_update.py @common --target windows-x86_64 --manual --output target/qualification/manual
python scripts/ci/test_desktop_update.py @common --target windows-x86_64 --interrupt --output target/qualification/interrupt
python scripts/ci/test_desktop_update.py @common --target windows-x86_64 --rollback --output target/qualification/rollback
```

La recette assemble les ZIP, extrait l’ancienne distribution dans un dossier
temporaire, lance le vrai daemon et active le consentement dans la fenêtre Tauri
lorsque le serveur renvoie HTTP 503. Le scénario par défaut laisse le deuxième
lancement se dérouler sans intervention. Le serveur local enregistre les
téléchargements. Les captures WebView2 et `receipt.json` documentent le résultat.

- `--manual` désactive le téléchargement automatique, ouvre les notes de version
  et confirme l’installation depuis la bannière.
- `--interrupt` coupe le transfert du daemon après 32 Kio. Le test vérifie les
  empreintes des anciens exécutables et le PID du daemon avant de réessayer
  depuis la bannière, puis contrôle la réutilisation des composants validés.
- `--rollback` livre une interface à l’ancienne version dans le nouveau paquet.
  Le test exige la réouverture de la version initiale et compare les quatre
  exécutables avec leurs empreintes originales.

Les essais utilisent des profils isolés et un serveur local. Aucun tag public
ni aucune installation personnelle ne sont nécessaires.
