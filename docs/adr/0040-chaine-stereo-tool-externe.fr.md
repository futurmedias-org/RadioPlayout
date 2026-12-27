# ADR-0040 — Chaîne Stereo Tool externe : FLAC vers un mount Icecast d'entrée, Stereo Tool pousse le flux public

[English](0040-chaine-stereo-tool-externe.md) · **Français**

**Statut** : **remplacé par ADR-0041** (2026-10-03, Stereo Tool intégré au serveur) ; conservé comme mode historique, toujours utilisable tant que le traitement intégré n'est pas activé. Accepté le 2026-09-25 ; chaîne vérifiée sur le serveur d'essai (Debian 13, Stereo Tool 11.05, entrée `/live` → Stereo Tool →
mount de test `/live-st`, son contrôlé) avant la bascule sur `/live-in` → `/live`.

**Retrait du 2026-10-30** (ADR-0043) : les fichiers de cette chaîne (`deploy/stereotool/install-stereotool.sh`, unité `stereotool.service`,
règle `nftables-stereotool-ui.nft`), le paquet `.deb` et l'unité systemd du serveur sont retirés du dépôt ; ce mode n'est plus livré ni
documenté pour l'installation. Le champ de profil `MetadataMount` (`--metadata-mount`) reste disponible dans le serveur pour tout montage
Icecast où les titres doivent partir vers un autre point de montage que celui alimenté. Ce document reste comme trace historique.

**Contexte** : jusqu'ici la chaîne du serveur d'essai est *serveur d'antenne → encodeur FFmpeg MP3 → Icecast `/live`* : le son part sans traitement
multibande. L'exploitant veut le passer par **Stereo Tool** avec son preset `.sts`, dans la **version web** (binaire `stereo_tool_gui_64` lancé
`--no-gui -p <port> -w <whitelist CIDR>`, ses seules options ; pas de `--help`) : un processus séparé sur la même machine, dont l'interface web
sert à régler, charger la licence et surveiller. Cette version ne lit pas stdin : son entrée « Stream or file (via FFmpeg) » passe par un `ffmpeg`
externe qui lit une URL, sa sortie streaming est intégrée (libshout, LAME, fdk-aac). ADR-0013 avait prévu Stereo Tool en ligne de commande
(`ProcessorCommand`, PCM stdin → stdout devant FFmpeg) : pas d'interface web, DSP lié au processus d'antenne.

**Décision** : le serveur pousse un **flux sans perte** vers un mount Icecast intermédiaire caché ; Stereo Tool le lit en entrée, traite et
pousse lui-même le flux public.

```
bus ON AIR ──FfmpegStreamEncoder FLAC──► Icecast /live-in (caché, burst 0) ──► Stereo Tool (entrée FFmpeg → DSP → sortie Icecast intégrée) ──► Icecast /live ──► auditeurs
      └── titres : /admin/metadata?mount=/live ──────────────────────────────────────────────────────────────────────────────────────────┘
```

- **`StreamCodec.Flac = 3`** : `-c:a flac -sample_fmt s32 -f ogg` (Ogg FLAC 24 bits, ce que FFmpeg choisit de lui-même pour du f32le, figé),
  pas de `-b:a` : le débit du profil est ignoré et affiché « FLAC sans perte » ; `Content-Type: audio/ogg` ; `ice-audio-info` sans débit ;
  file bornée de l'encodeur dimensionnée sur le pire cas (2 304 kb/s). Mesuré : bruit rose à −6 dBFS ≈ 1 Mb/s, musique 1 à 1,5 Mb/s.
- **Titres sur le mount public** : Icecast ignore `/admin/metadata` sur un mount Ogg, et le flux que les auditeurs écoutent est tenu par
  Stereo Tool. Nouveau champ de profil **`MetadataMount`** (`--metadata-mount /live`, colonne `MetadataMount`, migration du même nom, contrat
  1.2) : `IcecastSink.UpdateMetadataAsync` vise ce mount avec les identifiants source, null = le mount alimenté. Un profil FLAC avec titres
  (`MetadataMode` ≠ `Off`) sans mount public est **refusé** à l'enregistrement, message explicite. Stereo Tool n'envoie pas de métadonnées.
- **Auditeurs** : `ListenerPoller` compte sur `MetadataMount ?? Mount` : `/live-in` n'a qu'un auditeur (Stereo Tool), le public est sur `/live`.
- **Logger d'antenne** : refuse le FLAC (piges compressées : dimensionnement disque et seuil d'heure plausible) ; `AircheckCatalog` connaît
  tout de même `.ogg` / `audio/ogg` pour ce codec. **SHOUTcast** : ni Opus ni FLAC ; `--metadata-mount` n'a de sens que pour Icecast.
- **Stereo Tool sur la machine** (vérifié) : binaire dans `/opt/stereotool/stereo_tool`, utilisateur système `stereotool`, `HOME=/var/lib/stereotool`
  ; dépendances Debian 13 `libasound2t64 libx11-6 libxfixes3 libxpm4 ffmpeg` (ffmpeg dans le PATH pour l'entrée) et, pour la sortie streaming
  intégrée (sinon « Streaming is disabled »), `libmp3lame0 libmp3lame-dev` (il ouvre `libmp3lame.so` sans version), `libshout3`, `libfdk-aac2`
  (**non-free** : composant à ajouter dans `debian.sources`). Unité `deploy/stereotool/stereotool.service` : `Restart=always`, `Nice=5`,
  `CPUWeight=50`, sans priorité temps réel (complément du 29/09 ci-dessous), pas de limite CPU ;
  consommation observée avec le preset par défaut ≈ 210 % CPU (deux cœurs) et 420 Mo.
- **Configuration = un fichier INI** `~/.stereo_tool.rc` (sections `[Nom]`, `Clé=valeur`), écrit par Stereo Tool à l'arrêt et régulièrement :
  **service arrêté avant toute édition**. Clés de la chaîne : `[Soundcard - Input]` `Device ID=FFmpeg`, `Stream URI=http://127.0.0.1:8000/live-in`,
  `Sample rate=48000`, `Number of active input channels=2` ; `[Output stream]` (première des huit sorties) `Enabled=1`, `Connection=Icecast`,
  `IP address=127.0.0.1`, `Port=8000`, `Mount point=/live`, `Login name=source`, `Password=…`, `Codec/format=MP3`, `Bitrate=128`, `Public=1`,
  `Name=Ma radio`, `Stream via=Built-in` ; `[Stereo Tool Dynamic Settings]` `Poll STS Enabled=1`, `Poll STS File name=/var/lib/stereotool/presets/live.sts`,
  `Poll STS Load all settings=1` (Stereo Tool recharge le preset déposé là : c'est ainsi que l'exploitant fournit le sien) ; `[Stereo Tool Configuration]`
  `Registration key=` (licence), `Port=` / `Whitelist=` (écrasés par `-p` / `-w`), `Password protection on=0` (à activer depuis l'interface,
  menu engrenage, avant d'exposer le port hors LAN, ou restreindre `-w`). `deploy/stereotool/install-stereotool.sh` (idempotent) fait tout :
  dépôts non-free, dépendances, utilisateur, dossiers dont `presets/`, téléchargement du binaire (contrôle ELF / taille), unité, **premier
  démarrage puis arrêt** pour que Stereo Tool écrive son `.rc` complet, patch Python idempotent des clés ci-dessus (mot de passe Icecast par
  `ICECAST_SOURCE_PASSWORD`), redémarrage.

**Alternatives écartées** :
- *Stereo Tool en `ProcessorCommand`* (version ligne de commande) : pas d'interface web ; un plantage du processeur redémarre l'encodeur ; couplé
  au processus d'antenne. Reste disponible pour un traitement sans interface.
- *Bibliothèque Stereo Tool dans le processus d'antenne* (`IDspStage`) : un plantage du DSP tomberait l'antenne, licence différente, serveur Linux headless.
- *Opus / MP3 vers l'entrée* : perte avant traitement, refusée. *FLAC 16 bits* (≈ 40 % de moins) : écarté pour rester strictement sans perte
  depuis le bus flottant post-limiteur ; le débit ne compte pas en boucle locale.
- *Tube / FIFO local entre les deux processus* : Stereo Tool web lit des URL ; une FIFO recouple les cycles de vie et perd l'observabilité de `status-json.xsl`.
- *Générer un `.stereo_tool.rc` minimal* : Stereo Tool attend son fichier complet (centaines de clés) ; on le laisse l'écrire une fois, puis on
  ne touche que les clés de la chaîne.

**Conséquences** :
- Latence ajoutée : pages Ogg de l'encodeur (moins d'une seconde) + Icecast `/live-in` sans burst + tampon d'entrée de Stereo Tool : régler
  `--delay` du profil pour que le titre suive le son.
- L'as-run et le now-playing ne changent pas : les titres partent du serveur (`StationEncoderRunner` → `EncoderManager` → `/admin/metadata`)
  vers `/live` ; fichiers / webhook now-playing inchangés.
- Deux processus à surveiller : `radio-server` (santé, watchdog) et `stereotool` (`Restart=always`, pas de sd_notify) ; `status-json.xsl` doit
  montrer deux sources (`/live-in` source radio-server, `/live` source Stereo Tool). Journal `journalctl -u stereotool` très bavard (ffmpeg en
  `-loglevel debug`) : « FFmpeg command: … » = l'entrée démarre ; « FFmpeg has not returned any samples » transitoire au démarrage, **en boucle =
  mount d'entrée absent**. Le serveur continue de pousser `/live-in` quand Stereo Tool est arrêté (Icecast garde la source).
- Dimensionnement : deux cœurs et 512 Mo de plus sur la machine d'antenne.
- Bascule **sans trou** : 1) déployer radio-server avec le profil FLAC vers `/live-in` (profil MP3 `/live` encore actif), 2) pointer l'entrée de
  Stereo Tool sur `/live-in`, 3) `radio-server encoder disable RADIO icecast` puis sortie Stereo Tool sur `/live` (Icecast n'accepte qu'une
  source par mount ; Stereo Tool retente tout seul). Retour arrière : `systemctl stop stereotool` puis `encoder enable RADIO icecast`.
- Contrat 1.2 : enum étendu et champ facultatif ; le poste ne lit pas les profils, seulement `EncoderStatusDto.Format` (texte).

**Procédure** : retirée de `docs/guide/administration/mise-en-antenne.md` le 2026-10-30. Profil du serveur d'essai :
`radio-server encoder add RADIO stereotool-in --host 127.0.0.1 --port 8000 --mount /live-in --codec flac --password … --metadata-mount /live`.

**Tests** : `BuildArguments` FLAC (pas de `-b:a`, `-f ogg`, `-c:a flac`), `ContentType` / `Describe`, flux Ogg FLAC réel vers le mini Icecast
(`OggS` + `fLaC`, `audio/ogg`, `ice-audio-info` sans débit), titres envoyés au mount public, options CLI → profil → SQLite → relecture,
validations (FLAC sans mount public, codec inconnu, SHOUTcast), catalogue `.ogg`, logger qui refuse le FLAC, auditeurs sur le mount public.

## Complément 2026-09-29 : Stereo Tool passe derrière le moteur d'antenne

Mesure sur le serveur d'essai : avec la priorité temps réel (`CAP_SYS_NICE`, threads SCHED_FIFO), les threads de Stereo Tool préemptaient le
moteur d'antenne (SCHED_OTHER, nice −10) : environ 11 dépassements du temps de rendu par heure, rendu max 90 ms, trou max 381 ms,
charge 5,4. Sans temps réel, `Nice=5` et `CPUWeight=50` pour Stereo Tool, `CPUWeight=1000` pour `radio-server` : 3 dépassements en
une heure, rendu max 27 ms, trou max 197 ms, charge 2,0. C'est le moteur d'antenne qui fait l'horloge de toute la chaîne ; Stereo Tool
lit un flux Icecast tamponné et supporte d'être servi en second. Les deux unités livrées portent ces réglages.
