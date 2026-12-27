# ADR-0037 — Installateur Windows et mise à jour automatique du poste : Velopack, flux servi par le serveur d'antenne

[English](0037-installateur-windows-velopack.md) · **Français**

**Date** : 2026-09-24 · **Statut** : accepté · **Origine** : demande de l'exploitant (« très important ») : un installateur pour le client et une
mise à jour automatique au lancement, sans repasser sur chaque poste à chaque version.

## Contexte
- Jusqu'ici (ADR-0017) : Inno Setup produit `RadioPlayout-<version>-setup.exe` ; chaque version se réinstalle à la main sur chaque poste, sans
  savoir qui a quoi. Le contrat API (426) refuse un client trop ancien mais ne l'aide pas à se mettre à jour.
- Postes : Windows 10/11 x64, studios et postes de programmation, parfois en kiosque, sans droits administrateur garantis,
  LAN ou VPN vers le serveur d'antenne. Pas de certificat de signature de code aujourd'hui.
- Contrainte d'antenne : une mise à jour ne doit jamais redémarrer un poste qui tient l'antenne ni interrompre une session ; elle doit être
  visible mais jamais bloquante.

## Décision
- **Velopack** (NuGet `Velopack` 1.2.158, CLI `vpk` de la même version, tous deux pilotés par le csproj) : installation **par utilisateur**, sans
  élévation, dans `%LocalAppData%\RadioPlayoutClient\` (`current\` = version active, `packages\` = paquets, `Update.exe`), raccourcis Bureau et
  menu Démarrer « Radio Playout », désinstallation par Ajouter/supprimer des programmes, **paquets delta** entre versions successives, zip
  portable produit en même temps.
- **`packId` `RadioPlayoutClient`, pas `RadioPlayout`** : Velopack supprime tout son dossier racine à la désinstallation, or `%LocalAppData%\RadioPlayout`
  est le dossier de configuration du poste (`client.json`, cache, journaux, prises), que l'installateur ne touche jamais (ADR-0017). Titre affiché
  et raccourcis : « Radio Playout ».
- **Flux de mise à jour = dossier statique servi par le serveur d'antenne** : `RADIO_UPDATES_ROOT` (`.deb` : `/var/lib/radio-server/updates`,
  créé par le `postinst`) monté sur `/updates/` par Kestrel (`UseStaticFiles` : `.nupkg` et `.exe` en `application/octet-stream`, `RELEASES` sans
  extension servi quand même, manifestes `releases.win.json` / `RELEASES` en `Cache-Control: no-cache`, paquets une heure, pas de listage, ni jeton
  ni en-tête de contrat : `Setup.exe` et `Update.exe` n'en envoient pas). Le poste déduit l'adresse du serveur configuré (`{ServerUrl}/updates/`) ;
  `ClientConfig.UpdateUrl` la surcharge (Paramètres › Serveur). Un seul canal, `win`.
- **Politique côté poste** (`UpdatePolicy`, pure et testée ; `AppUpdateService`, sans interface ; Velopack derrière `IUpdateChannel`) :
  `VelopackApp.Build().Run()` en première instruction d'un `Program.Main` explicite (`StartupObject`), avant toute initialisation graphique (hooks
  d'installation, de mise à jour et de désinstallation : le processus sort sans créer l'application ; `vpk pack` vérifie cet emplacement) ;
  vérification en arrière-plan au lancement, sur l'écran de connexion, puis toutes les 6 h et à la demande ;
  téléchargement immédiat et silencieux dès qu'une version existe ; **écran de connexion** : « Mise à jour 0.2.0 → 0.2.1 disponible :
  téléchargement… 43 % » puis **« Redémarrer pour mettre à jour »** / **« Plus tard »**, notes de version en infobulle ; **antenne ouverte**
  (reliée ou démonstration) : puce « MISE À JOUR PRÊTE » dans la bande d'état, jamais de redémarrage ; **application à la sortie du poste**
  (`WaitExitThenApplyUpdates`, sans relance) : le prochain lancement est la nouvelle version ; poste éteint brutalement avant : Velopack applique
  le paquet en attente au lancement suivant. Erreurs (réseau, flux absent) : journal `ui-errors.log` et Paramètres (« dernière vérification :
  … ; échec : … ») seulement. Hors installateur (`bin\`, zip portable) : rien n'est tenté, Paramètres l'écrit.
- **Version du poste découplée du serveur** : `<Version>0.2.0</Version>` dans le csproj du client (première version installable), affichée au
  pied de l'écran de connexion et dans Paramètres ; `Directory.Build.props` garde la version du serveur. `tools/release-client.ps1` injecte la
  version publiée dans les binaires (`-p:Version`), donc ce qui est affiché est ce que compare Velopack.
- **Publication** : `tools/release-client.ps1` (publication auto-contenue win-x64, FFmpeg à côté, `vpk download http` pour construire le delta
  contre la version déjà publiée, `vpk pack`, `scp` vers `RADIO_UPDATES_ROOT`) ; GitHub Release sur tag `client-vX.Y.Z` (job `client-release`,
  artefacts seulement : aucun secret dans la CI, le dépôt sur le serveur reste manuel). Icône générée par `tools/make-client-icon.ps1`.

## Écarté
- **ClickOnce** : mise à jour au lancement toute faite, mais modèle de déploiement figé (manifestes signés, dossier ClickOnce opaque, pas de
  delta, installation « par application » difficile à débloquer en kiosque) et outillage vieillissant hors Visual Studio.
- **MSIX** : exige un certificat de confiance sur chaque poste (ou le Store), conteneurisation qui complique WASAPI exclusif / ASIO et les
  chemins réseau ; déjà écarté par l'ADR-0017.
- **WiX + updater maison** : une semaine d'outillage (téléchargement, vérification, remplacement de fichiers ouverts, rollback) pour refaire ce que
  Velopack fait déjà avec des deltas et des hooks testés sur des millions de postes (Squirrel → Velopack).
- **Garder Inno Setup + « télécharger la nouvelle version » dans l'application** : pas de delta, élévation possible, et c'est encore l'opérateur
  qui installe.

## Conséquences
- **Signature de code** : sans certificat, SmartScreen avertit une fois au premier `Setup.exe` (« Informations complémentaires › Exécuter quand
  même ») ; les mises à jour suivantes passent par `Update.exe` sans nouvelle alerte. Le script accepte `-SignParams` (transmis à `vpk pack --signParams`)
  dès qu'un certificat existe (EV ou OV avec horodatage).
- **HTTP en clair** : l'intégrité des paquets est vérifiée (empreintes du manifeste), pas l'authenticité du manifeste lui-même ; acceptable sur le
  LAN / VPN du serveur d'essai ; passer le serveur en HTTPS derrière un reverse proxy dès qu'il sort du réseau interne (le poste suit `ServerUrl`).
- **Premier lancement** : `Setup.exe` installe et lance le client ; l'écran de connexion demande le serveur comme avant ; l'installation Inno
  précédente n'est pas désinstallée (deux raccourcis peuvent coexister jusqu'à sa désinstallation manuelle) ; la configuration du poste est
  retrouvée telle quelle.
- **Delta** : construit contre la dernière version du flux publié au moment du `pack` ; un poste très en retard télécharge le paquet complet.
- Le job `client` (Inno Setup + zip) reste en CI jusqu'à validation de Velopack sur le serveur d'essai, puis sera retiré avec `deploy/windows/`.
- Le serveur sert désormais des fichiers statiques : un dossier vide donne des 404, jamais d'erreur ; un dossier inaccessible est signalé au
  démarrage et l'API démarre sans flux.

## Complément du 2026-11-06 : le poste Avalonia, Windows et macOS, et la version vient du serveur

**Origine** : « passer à l'installateur pour les applications, et le serveur effectue la mise à jour du client si besoin ». Ce qui précède valait pour l'ancien poste ; le poste
Avalonia se distribuait en archive à décompresser. Ce complément porte le mécanisme sur lui et ferme la chaîne qui restait manuelle (`scp` vers le serveur).

- **Le mécanisme est repris tel quel** : `AppUpdateService` et `UpdatePolicy` étaient déjà portables ; `VelopackUpdateChannel` et `PinnedFileDownloader` passent dans
  `Radio.Client.Desktop/Platform/Updates`. Mêmes règles : jamais de redémarrage antenne ouverte, application à la sortie du poste.
- **`packId` `RadioPlayoutPoste`**, pas `RadioPlayoutClient` : l'exécutable principal change (`Radio.Client.Desktop`), et une installation de l'ancien poste ne doit pas se retrouver remplacée en
  place par un autre programme. Les réglages restent dans `RadioPlayout`, que l'installateur ne touche jamais : un poste passé à l'installateur retrouve son serveur et ses préférences.
- **Windows se fabrique sur le runner Linux** (`vpk [win] pack`, `tools/pack-installer.sh`) : pas de runner Windows à entretenir. **macOS sur le runner Mac**, un `.pkg` et un paquet de
  mise à jour à partir de la `.app` Native AOT. Canaux `win` et `osx` dans le même flux.
- **Version** : majeure et mineure du csproj, correctif = numéro de construction de la CI (`tools/client-version.sh`). Chaque construction est donc installable, et les numéros ne font que monter.
- **Paquets complets seulement** (`--delta None`) : un delta se calcule contre la version précédente, sur un runner partagé, pour gagner peu sur un LAN ou un VPN. Environ 106 Mo par version sous Windows.
- **Le serveur reprend les versions lui-même** (ADR-0055) : la CI publie `feed/` sur le site de téléchargement avec `poste.<canal>.json` (version, contrat d'API, fichiers,
  SHA-256) ; chaque serveur d'antenne le lit, prend la version **si elle est compatible avec lui**, et la sert sous `/updates/`. Le poste ne parle qu'à son serveur. Conséquence voulue : un poste qui attend
  une nouveauté du serveur n'arrive qu'une fois le serveur à jour, et déployer un serveur amène le poste qui va avec.
- **Un serveur qui refuse le poste rend la mise à jour obligatoire** (`AppUpdateService.RequireUpdate`) : sur un contrat incompatible, la version proposée par le serveur se télécharge et le poste redémarre
  dessus tout seul, sans bouton à attendre puisqu'il ne peut plus servir tel quel. Antenne ouverte (reconnexion) : elle attend la sortie, comme les autres. Rien de plus récent sur le serveur : le poste le dit, sans redémarrer.
- **Vérification aussi à la connexion** : en plus du lancement et des six heures, une connexion réussie relit le flux du serveur qu'on vient de confirmer.
- **Diagnostic** : `--update-check <flux>` (`--update-apply` pour appliquer), ou la variable `RADIO_UPDATE_CHECK`, font tout le parcours sans fenêtre ni antenne. C'est ce qui permet de l'essayer de bout en bout sur une
  copie isolée. Mesuré le 2026-11-06 sous Windows : installation silencieuse de 0.4.9001 dans un dossier d'essai, 0.4.9002 trouvée, téléchargée et appliquée en 2 s, FFmpeg toujours là, désinstallation propre, réglages réels du poste intacts.

**Signature** : toujours aucune. SmartScreen avertit une fois au premier `Setup.exe` ; Gatekeeper bloque le premier lancement du `.pkg` (Réglages Système > Confidentialité et sécurité > « Ouvrir quand même »), le certificat
« Apple Distribution » du Mac ne convenant pas hors App Store. Les mises à jour suivantes ne redemandent rien. `tools/pack-installer.sh` prend déjà les identités si elles arrivent (`RADIO_WIN_SIGN_TEMPLATE`, `RADIO_MAC_SIGN_APP`, `RADIO_MAC_SIGN_INSTALLER`, `RADIO_MAC_NOTARY_PROFILE`).

**Écueil** : le `Setup.exe` de Velopack 1.2.158 plante sur `-- <arguments>` (panique de son analyseur, le processus reste suspendu) : ne pas s'en servir, d'où la variable du diagnostic.

**Vérifié sur le Mac le 2026-11-06** : mise à jour de 0.4.53 à 0.4.55 appliquée en 2 s, exécutables et FFmpeg conservés, signature ad hoc.

## Complément du 2026-11-23 : poste macOS signé Developer ID et notarisé

**Origine** : rendre le poste disponible aux membres sur Mac, en privé. Écartés : le Mac App Store, même « non répertorié » (bac à sable obligatoire, donc accès aux fichiers de la médiathèque et FFmpeg à revoir, mise à jour automatique remplacée par l'App Store, validation d'Apple à chaque version), TestFlight (versions qui expirent au bout de 90 jours) et Apple Business Manager (réservé à des organisations). **Retenu** : signature Developer ID et notarisation, par les canaux actuels. L'archive du site et le flux servi par le serveur d'antenne restent les seuls accès, donc réservés à qui a un compte.

- **Identités et trousseau** : « Developer ID Application » (l'application, l'archive et la mise à jour) et « Developer ID Installer » (le `.pkg`) dans un trousseau dédié du runner Mac, avec un profil `notarytool` fait de la clé d'API App Store Connect. Hors session graphique, le trousseau par défaut est verrouillé : la CI déverrouille ce trousseau avec le secret `MAC_KEYCHAIN_PASSWORD`. Identités, profil et chemin du trousseau viennent du `.env` du runner (`RADIO_MAC_SIGN_APP`, `RADIO_MAC_SIGN_INSTALLER`, `RADIO_MAC_NOTARY_PROFILE`, `RADIO_MAC_KEYCHAIN`), jamais du dépôt. Sans eux : signature ad hoc, comme avant.
- **Runtime renforcé** (exigé par la notarisation) avec un seul droit, le micro (`deploy/macos/RadioPlayout.entitlements`). Sans lui, l'enregistrement des voix serait refusé même autorisé par l'utilisateur. Pas de bac à sable, et pas de droit JIT, puisque l'exécutable est Native AOT.
- **`tools/package-macos.sh`** signe de l'intérieur vers l'extérieur (FFmpeg, bibliothèques, puis l'application avec ses droits), envoie l'archive à Apple et agrafe le ticket sur l'application avant de refaire l'archive publiée. Le premier lancement passe alors Gatekeeper, même hors ligne.
- **`tools/pack-installer.sh`** donne les identités et les droits à `vpk`, qui re-signe l'application après y avoir ajouté `UpdateMac`. Il notarise et agrafe le `.pkg` lui-même (`tools/macos-notarize.sh`), car `vpk` ne sait pas désigner un trousseau à `notarytool`. Le manifeste `poste.osx.json` est écrit après l'agrafage, qui change la taille et le SHA-256 du `.pkg`.
- **`Contents/MacOS` ne contient que du code** : la signature y traite chaque fichier comme du code et refuse un `.txt`. Les textes de licence vont dans `Contents/Resources/Licences` (celle de FFmpeg devient `LICENSE-ffmpeg.txt`), le bouton « Licences » de l'Aide y mène, et le script s'arrête si un autre fichier non binaire s'y glisse.

**Vérifié sur le Mac le 2026-11-23** (version d'essai 0.5.9901, 3 min 30 en tout, les deux notarisations comprises) :
- `spctl` accepte l'application et le `.pkg` (« Notarized Developer ID ») ;
- `stapler validate` passe ;
- l'application du paquet de mise à jour est signée, avec le runtime renforcé et le droit du micro ;
- l'exécutable signé démarre (diagnostic `--update-check`).
