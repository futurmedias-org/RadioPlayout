# ADR-0041 — Stereo Tool intégré au serveur d'antenne, secours brut automatique, sorties de diffusion réglées depuis le poste

[English](0041-stereo-tool-integre.md) · **Français**

**Statut** : accepté (2026-10-03). **Remplace** la chaîne externe d'ADR-0040 (FLAC vers `/live-in`, Stereo Tool web qui pousse `/live`), qui reste
documentée comme mode historique et fonctionne toujours tant que le traitement intégré n'est pas activé.

**Mise à jour du 2026-10-30** (ADR-0043) : le paquet `.deb`, la règle nftables `deploy/stereotool/nftables-stereotool-ui.nft` et les fichiers de
la chaîne externe (installateur, unité `stereotool.service`) sont retirés du dépôt. Le traitement intégré décrit ici reste la seule chaîne livrée.
Le binaire `stereo_tool_cmd` est fourni par l'exploitant (argument de construction de l'image `STEREOTOOL_CMD_URL` ou volume monté,
`RADIO_STEREOTOOL_CMD`) ; licence et presets sont envoyés depuis le poste et gardés sur le volume de données. L'interface web (8091) est
fermée au réseau par la NetworkPolicy du chart Helm (Kubernetes) ou en ne publiant pas son port (Docker Compose) ; voir `docs/kubernetes.md`.

**Contexte** : avant la bêta de production de la première station pilote, la chaîne du serveur d'essai (ADR-0040) a trois défauts pour l'exploitation : la
configuration de Stereo Tool est un INI édité à la main (service arrêté), son interface web (8081) est ouverte sans mot de passe, et **si
Stereo Tool tombe, le flux public tombe** (c'est lui qui tient `/live`). L'exploitant demande : « depuis le client, on puisse paramétrer la source de diffusion ICECAST (hébergeur) et le fait de fournir le fichier STS et la licence de Stereo Tool. Il nous faudrait aussi une vue de Stereo
Tool depuis le client, je pense que cela est possible, et de pouvoir bypass le traitement également. » Thimeo fournit une version console,
`stereo_tool_cmd` 11.05, déjà téléchargée sur le serveur d'essai (`/opt/stereotool/stereo_tool_cmd`, 29/09) : PCM brut en tube sur stdin / stdout,
`-s preset.sts`, `-k "<clé>"` (jamais gardée : à passer à chaque démarrage), `-w port` (interface web), `-l trames` (latence d'E/S bornée).

## Décision

```
bus ON AIR ──prise──► SignalRouter (thread dédié) ──stdin──► stereo_tool_cmd - - -b 32f -r 48000 -s preset.sts -k <clé> -w 8091 -q
                          │  historique du brut (retardé)      ◄──stdout── PCM traité
                          ├──► encodeurs « traité » : traité, ou brut aligné (bypass / secours / démarrage), fondu en S
                          └──► encodeurs « brut »   : brut, même retard (les deux signaux restent alignés)
```

### Traitement dans le serveur, jamais dans le thread audio

- **`SignalRouter`** (`Radio.Server.Encoders/Processing`) : un thread dédié (priorité AboveNormal, jamais le thread audio) lit la prise
  « encodeurs » du bus, garde 5,4 s d'historique du brut, donne chaque bloc à `stereo_tool_cmd` par un anneau SPSC (10 s), relit sa sortie
  (anneau de 8 s, historique de 5,4 s) et sert à **chaque encodeur sa propre prise** (anneau SPSC, un seul lecteur). Correctif au passage :
  jusqu'ici tous les encodeurs lisaient le même anneau SPSC, deux encodeurs actifs se partageaient les blocs.
- **`StereoToolProcess`** : le processus, un thread d'écriture sur stdin, un thread de lecture de stdout (trames entières seulement,
  échantillons NaN / infinis / absurdes comptés), les 30 dernières lignes de stderr (les 20 premières au journal). Sous Linux il est lancé par
  `prlimit --rtprio=0:0 -- nice -n <n>` : **pas de temps réel** (le service a `LimitRTPRIO=95` pour son moteur, l'enfant en hériterait et ses
  threads SCHED_FIFO préempteraient le moteur, mesure du 29/09) et **nice 5** (derrière le moteur à −10). `HOME` =
  `/var/lib/radio-server/stereotool/<STATION>/home`.
- **Alignement** (remplacé par le complément du 2026-10-03 ci-dessous : latence **calibrée par un balayage au démarrage** de chaque
  instance, jamais changée à l'antenne ; `-l` plus passé ; retard de 2000 ms) : la latence de Stereo Tool (en échantillons) était **mesurée
  sans rien injecter** : corrélation des enveloppes entrée / sortie
  (pas de 32 échantillons, robuste à la compression, à l'écrêtage, aux rotations de phase) puis corrélation de la forme d'onde autour du pic
  (précision à l'échantillon quand le traitement la garde). Fenêtre de 3 s, retard cherché jusqu'à 1 s, vérifiée toutes les 60 s ; antenne
  trop silencieuse : la dernière mesure du même preset (en base) est reprise après 15 s. Le traité et le brut sortent tous deux avec un
  **retard commun de 750 ms** (2000 ms depuis le complément du 2026-10-03 ; `stereotool.delayMs`) : l'échantillon traité *m* est mélangé avec le brut de l'index d'entrée correspondant.
- **Bascule** : fondu en S (gains de somme 1) entre deux signaux alignés : **300 ms** pour un bypass ou un retour au traité, **40 ms** pour un
  secours. **Garde d'avance de 80 ms** : si la sortie traitée disponible en avance passe sous 80 ms, le brut prend la main *avant* le trou ;
  après un secours, 1 s de bonne santé est exigée avant de revenir.

### Secours brut automatique (le flux ne s'arrête jamais à cause de Stereo Tool)

`StereoToolEngine` (superviseur, toutes les 50 ms) : processus **arrêté** (code, dernière ligne de stderr), **bloqué** (aucune sortie depuis
500 ms alors que l'entrée arrive), **muet** 10 s après son démarrage, **sortie illisible**, **binaire absent** : fondu de 40 ms vers le brut sur
ce qui reste de traité en avance, incident d'antenne « traitement » (une fois, puis au plus toutes les 5 min si l'échec se répète), processus
tué puis relancé avec un recul de 1, 2, 4… 30 s (remis à 1 s après 30 s sans panne) ; binaire absent : nouvelle vérification toutes les 10 s.
Retour : nouvelle mesure de latence, fondu de 300 ms, incident « Traitement Stereo Tool rétabli ». Un nouveau preset, une nouvelle licence ou
un autre port : fondu vers le brut, arrêt, relance, mesure, retour (état DÉMARRAGE, pas d'incident). États : **TRAITÉ**, **BYPASS**, **SECOURS
BRUT**, **DÉMARRAGE**, **DÉSACTIVÉ** (`ProcessingState`).

### Bypass

`POST S/stereotool/bypass` (administrateur), fenêtre Stereo Tool du poste (confirmé), `radio-server stereotool bypass RADIO on|off` : brut aligné
avec un fondu de 300 ms, **Stereo Tool continue de tourner** (retour immédiat). Persisté (`stereotool.bypass:RADIO`, survit au redémarrage),
audité (`stereotool.bypass`), écrit dans l'état.

### Preset STS et licence depuis le poste

- **Preset** : `POST S/stereotool/sts?fileName=` (corps brut), vérification **indulgente** (`StsValidator`) : refus seulement de ce qui ne peut
  pas en être un (vide, plus de 16 Mo, programme, archive, PDF, audio, image, page web d'un téléchargement raté) ; un fichier texte sans section
  « [ … ] » ni « clé=valeur », une autre extension que `.sts` ou un fichier binaire (preset protégé ?) passent avec un avertissement : c'est
  stereo_tool_cmd qui juge au démarrage, et un preset qu'il refuse met le traitement en secours brut, jamais l'antenne en silence. Gardé sous
  `/var/lib/radio-server/stereotool/<STATION>/sts/` (nom horodaté, **10 derniers**, l'actif jamais supprimé, `index.json` : nom d'origine,
  dépôt, auteur, taille, SHA-256), appliqué par un redémarrage sans couture. `GET S/stereotool/sts` télécharge l'actif,
  `GET S/stereotool/sts/history` et `POST S/stereotool/sts/activate?file=` permettent le retour arrière.
- **Licence** : `PUT S/stereotool/licence` (écriture seule), forme vérifiée (« < … > », une ligne) ; stockée dans `licence.key` **0600** (comme la
  clé privée TLS d'ADR-0039 ; pas en base : les sauvegardes de la base circulent), lue par le seul serveur pour la passer à `-k` à chaque
  démarrage. **Jamais renvoyée** : l'état dit « Licence enregistrée (se termine par …1234) » ou « Licence non enregistrée (Stereo Tool ajoute son
  annonce) » ; l'audit et le journal n'écrivent que sa fin (`-k <…1234>`).

### Vue de Stereo Tool depuis le poste

- `-w` de stereo_tool_cmd ouvre l'interface **sur toutes les interfaces, sans mot de passe** (pas d'option d'adresse) : port **8091** par défaut
  (`stereotool.webPort`, 0 = aucune interface), fermé au réseau par **`deploy/stereotool/nftables-stereotool-ui.nft`** (règle nftables : tout
  sauf `lo` rejeté ; équivalent iptables dans le fichier).
- **Mandataire authentifié** `/api/stations/{code}/stereotool/ui/*` (HTTP **et** WebSocket, hors en-tête de contrat) vers `127.0.0.1:8091`.
  Un navigateur intégré ne sait pas poser de jeton : le poste demande un **ticket à usage unique** (`POST S/stereotool/ui-ticket`, administrateur,
  60 s), ouvre l'URL `?ticket=…`, le mandataire l'échange contre un **cookie de session HttpOnly, Secure, SameSite=Strict, limité au chemin** de la
  station (8 h glissantes, en mémoire), puis redirige sans le ticket. Refusé en HTTP en clair hors boucle locale. Pages HTML réécrites pour
  marcher sous le préfixe (balise `base`, liens « /x » du site, et un script qui fait de même pour `WebSocket`, `fetch`, `XMLHttpRequest`,
  `EventSource`) ; redirections et cookies de l'interface ramenés sous le préfixe ; le cookie de session ne part jamais vers Stereo Tool.
- **Poste** : fenêtre « Stereo Tool » (Paramètres › Diffusion) avec **WebView2** (moteur Evergreen de Windows 10 / 11 ; absent : message clair,
  le reste de la fenêtre marche). Certificat auto-signé de l'API accepté **seulement si son empreinte SHA-256 est celle épinglée** (TOFU,
  ADR-0039) pour cet hôte et ce port (`ServerCertificateErrorDetected`), navigation limitée au préfixe du mandataire, nouvelles fenêtres
  bloquées. En-tête : état (TRAITÉ neutre ; BYPASS, SECOURS BRUT, DÉMARRAGE en ambre), preset et date, licence (ambre si absente), latence,
  BYPASS (confirmé), « Envoyer un fichier STS… », « Télécharger le STS actif », « Licence… » (clé masquée).

### Sorties de diffusion depuis le poste (Icecast / SHOUTcast)

`GET/PUT S/outputs`, `DELETE S/outputs/{id}`, `POST S/outputs/test` (administrateur, contrat 1.7) sur les profils d'encodeurs existants (CLI
`radio-server encoder …` inchangée) : nom, type, hôte, port, point de montage, utilisateur, **mot de passe en écriture seule** (« •••• enregistré
», vide = inchangé ; `GET /encoders` ne le renvoie plus non plus), codec, débit, fréquence, titres, nom / genre / site / annuaire, active, et
**signal traité ou brut** (`SignalSource`, colonne nouvelle, défaut traité). Chaque enregistrement **redémarre seulement la sortie concernée**
(rechargement immédiat du `StationEncoderRunner`), jamais l'antenne ; audité (`output.save` avec « mot de passe modifié », jamais sa valeur ;
`output.delete`, `output.test`). « **Tester la connexion** » : le serveur se connecte, s'authentifie comme source, lit la réponse et referme sans
rien diffuser : mot de passe refusé (401), point de montage occupé (403 « Mountpoint in use »), adresse introuvable (DNS), connexion refusée,
délai dépassé, réponse inattendue ; une sortie qui diffuse déjà le dit sans essayer. État en direct : connectée depuis, débit réel
(`currentKbps`), reconnexions, dernière erreur. Prérèglage **hébergeur Icecast** : Icecast 2, port 80, utilisateur `source`, MP3 128 kb/s ; serveur,
point de montage et mot de passe à copier depuis l'espace client de l'hébergeur.

### L'état partout

Bande d'état du poste : « TECHNIQUE OK » inclut le traitement ; BYPASS, SECOURS BRUT et DÉMARRAGE s'écrivent en ambre (« TRAITEMENT : SECOURS
BRUT »), le détail est dans l'infobulle. WebSocket : message `stereotool`. Santé : contrôle « traitement » (secours = dégradé). Ligne OnAir du
journal : « | traitement TRAITÉ (latence calibrée 52 ms) ». `status.json` dans le dossier de la station, lu par `radio-server stereotool status`.

### Activation et paquet

Désactivé tant que ni `RADIO_STEREOTOOL_CMD` (chemin du binaire) ni `radio-server stereotool enable RADIO` ne l'activent : déployer ce serveur ne
change rien au son. Activé ou désactivé à chaud, le retard commun passe de 0 à 2000 ms (750 ms avant le complément du 2026-10-03 ; ou l'inverse) : les flux rejouent (ou sautent) une fois
750 ms. Le paquet crée `/var/lib/radio-server/stereotool` (0700, radio) et livre la règle nftables dans `/usr/share/doc/radio-server/`.

## Ce que stereo_tool_cmd 11.05 ne sait pas faire (aide du binaire, rien d'inventé)

- **Pas d'adresse d'écoute** pour `-w` : l'interface écoute partout → pare-feu obligatoire (règle livrée) ou `stereotool.webPort` à 0.
- **Pas d'export à chaud** : `-x` / `-X` écrivent un STS en traitement de fichier, aucune commande ne le fait pour un processus en tube. Les
  réglages faits dans l'interface web vivent dans le processus et **sont perdus à son redémarrage** (nouveau preset, licence, panne). Méthode :
  exporter depuis l'interface si elle le propose (un téléchargement du navigateur intégré va dans le dossier Téléchargements du poste),
  sinon « Télécharger le STS actif », modifier, « Envoyer un fichier STS… ».
- **Licence en ligne de commande** : `-k` est la seule façon de la passer ; elle est donc visible dans `/proc/<pid>/cmdline` pour les autres
  comptes de la machine. Monter `/proc` avec `hidepid=2` sur la machine d'antenne pour la cacher.
- **Format STS non documenté** : la vérification reste indulgente. Le vrai preset du serveur d'essai (`/srv/audio/presets/mon-preset.sts`)
  n'a pas été relu pour cette décision (consigne de ne pas toucher au serveur d'essai) : à contrôler à la bascule avec
  `radio-server stereotool sts RADIO "/srv/audio/presets/mon-preset.sts"` (avertissements écrits).
- **Pas d'état ni de mesure de latence exportés** : la latence est calibrée par un balayage au démarrage de chaque instance (complément du 2026-10-03), la santé déduite du
  débit de sortie.
- **Interface web non inspectée** (binaire non lancé ici) : le mandataire relaie HTTP et WebSocket et réécrit les adresses absolues ; si une
  version utilise une adresse qu'il ne voit pas (port codé en dur dans un script compilé), l'interface reste accessible par tunnel SSH.

## Alternatives écartées

- *Garder la chaîne externe* (ADR-0040) : panne de Stereo Tool = flux public coupé, configuration par INI, interface ouverte.
- *Bibliothèque Stereo Tool dans le processus* : un plantage du DSP tomberait l'antenne ; licence différente.
- *`ProcessorCommand` par encodeur* (ADR-0013) : un processus par flux, panne = encodeur redémarré (trou), pas de bypass aligné ni de secours.
- *Injection d'un signal de mesure* (clic, bruit) pour la latence **pendant l'antenne** : audible. Retenue au complément du 2026-10-03
  sous une autre forme : un balayage donné à une instance neuve **avant** le son de l'antenne, dont la sortie n'atteint jamais les encodeurs.
- *Interface web exposée avec sa propre protection par mot de passe* : pas d'option dans stereo_tool_cmd, et un mot de passe de plus à gérer ;
  le mandataire réutilise les comptes et l'audit de l'API.

## Conséquences

- Latence du flux traité : +2000 ms (retard commun ; 750 ms avant le complément du 2026-10-03), sans effet pour l'auditeur Icecast ; le délai des titres des sorties reste réglé par sortie.
- CPU : Stereo Tool tourne dans le cgroup de `radio-server` (≈ 2 cœurs avec un preset chargé), à nice 5 sans temps réel. Surveiller « audio :
  N overrun(s) » du journal la première semaine.
- Deux traitements le temps d'une bascule depuis ADR-0040 : courte fenêtre à surveiller (procédure ci-dessous).
- L'incident « traitement » apparaît dans l'historique du poste ; « SECOURS BRUT » passe la technique en ambre sans couper le son.

## Bascule depuis la chaîne ADR-0040 (serveur d'essai, une fois)

Procédure suivie une fois sur le serveur d'essai (retirée de `docs/guide/administration/mise-en-antenne.md` le 2026-10-30 avec la chaîne externe). En bref : sauvegarde de la base ; `radio-server migrate`
(colonne `SignalSource` avec valeur par défaut : l'ancien serveur continue) puis installation du paquet ; règle nftables ; `stereotool sts` et
`stereotool licence` ; `stereotool enable RADIO` ; sortie « traité » de test sur un mount de contrôle, écoutée ; puis `systemctl disable --now
stereotool` et, dans la fenêtre Diffusion, la sortie passée sur `/live` (quelques secondes sans source, les auditeurs se reconnectent) ;
`stereotool-in` (FLAC `/live-in`) désactivé, mount caché retiré d'Icecast ; enfin la sortie de l'hébergeur (prérèglage) testée et activée.
Retour arrière : `systemctl enable --now stereotool` après avoir désactivé la sortie `/live`, puis `encoder enable RADIO stereotool-in`.

## Tests

Faux `stereo_tool_cmd` (`tests/Radio.FakeStereoTool` : même ligne de commande, retard fixe, gain, blocage, plantage, preset refusé) :
alignement traité / brut à l'échantillon pendant un fondu de bypass (rapport traité / brut toujours entre le gain et 1), plantage, blocage et
binaire absent (secours brut, incident, relance, aucune fenêtre muette de 10 ms), nouveau preset sans silence, preset refusé au démarrage,
licence passée à chaque démarrage et jamais journalisée, mesure de latence sur un signal écrêté, vérification STS. API : rôles, bypass persisté
et audité, licence en écriture seule (réponse, état, audit, `status.json`), presets et historique, ticket / cookie / mandataire HTTP + WebSocket
(interface factice servie à la racine), sorties sans mot de passe appliquées à chaud (mini Icecast), test de connexion (succès, mot de passe,
montage occupé, refus, DNS, délai), nouveau preset qui relance le faux binaire avec la licence. Poste : modèles des fenêtres Stereo Tool et
Diffusion, puce TECHNIQUE, section Diffusion des Paramètres, rendus hors écran.

## Complément du 2026-10-03 — latence calibrée au démarrage, jamais changée à l'antenne (station pilote)

- **Constat** (serveur d'essai, 03/10, vrai `stereo_tool_cmd` 11.05, preset d'une station dance, musique autour de 128 BPM) : les
  vérifications périodiques de la latence basculaient sans cesse d'un candidat à l'autre (« latence passee de X a Y trames, realignement
  par le brut »). Valeurs relevées à 48 kHz : 216, 221, 729, 710, 23 159, 23 350, 23 389, 46 195, 159, 45 824, 41 984, 41 258, 18 581
  trames. Toutes sont congrues modulo 22 600 à 22 800 trames environ (0,47 s) : **un temps à 128 BPM**. La corrélation accrochait un pic
  un ou plusieurs temps à côté, avec une corrélation de 0,6 à 0,79 seulement. Chaque « réalignement » passait par le brut et revenait avec
  un autre décalage d'index : **un temps de musique sauté ou rejoué** à l'antenne. Une fois, l'estimation fausse a dépassé le retard de
  sortie (750 ms alors) : SECOURS BRUT pendant plusieurs minutes. Le serveur d'essai tourne depuis avec `--delay 2000 --low-latency 0` (pas de
  `-l`) ; en tube, `stereo_tool_cmd` ne prend que 3 à 5 % d'un cœur.
- **Cause** : sur une musique très régulière, la corrélation entrée / sortie a des pics presque égaux à chaque temps ; un traitement
  d'antenne lourd (compression multibande, écrêtage, AGC) écrase ce qui distingue le bon pic. Et la conception d'origine **changeait la
  latence en direct** sur la foi de cette mesure.
- **Décisions**
  - **Calibration au démarrage de chaque instance, jamais à l'antenne** (`LatencyCalibrator`). Avant le son de l'antenne, le routeur donne
    au processus neuf un signal de calibration : 300 ms de silence, un **balayage logarithmique de 60 Hz à 8 kHz, −14 dBFS crête, 1,8 s**
    (montée et descente de 20 ms, identique sur les deux canaux), 300 ms de silence ; 2,4 s, 115 200 trames à 48 kHz. Il **remplace** les
    2,4 premières secondes de l'antenne dans l'entrée de Stereo Tool, ce qui garde la tenue des index intacte : l'entrée d'index *i* du
    processus est toujours la trame `StartInputIndex + i` du routeur, l'antenne commence à `LiveInputIndex = StartInputIndex + 115 200`.
  - **La sortie de la calibration n'atteint jamais les encodeurs** : le routeur refuse toute trame traitée dont l'entrée est avant
    `LiveInputIndex`, quoi que demande le superviseur (testé avec le traité demandé dès le premier bloc). Les encodeurs restent sur le brut
    aligné au démarrage, comme avant, tant que le superviseur ne veut pas le traité.
  - **Recherche du balayage** : le thread du routeur garde les 6,4 premières secondes de sortie (signal + 4 s, en mono) ; le superviseur les
    examine hors du thread audio et du routeur par un **filtre adapté blanchi (GCC-PHAT)** : corrélation croisée par FFT (2^19 points),
    chaque fréquence de 60 Hz à 8 kHz ramenée à sa seule phase. La compression, l'écrêtage, l'égalisation et le traitement multibande
    changent les amplitudes, pas la position du pic. Premier essai à signal + 1 s de sortie (latences jusqu'à 1,3 s environ), dernier à
    signal + 4 s ; le balayage entier doit tenir dans la sortie examinée, sinon on attend. **Validation** : le pic doit dépasser au moins
    **3 fois** le pic suivant, hors ± 10 ms autour de lui et hors des images harmoniques connues d'un balayage logarithmique (l'écrêtage
    les place *avant* le vrai pic, à T·ln(k)/ln(f1/f0) : 255, 404, 509 ms…). Un balayage n'a aucune périodicité : pas de pic concurrent à
    un temps de musique. Résultat : *L* trames, la sortie *j* correspond à l'entrée *j − L*. Une sortie déjà alignée en index (latence
    seulement dans le temps) donne *L* ≈ 0 ; une latence négative est tolérée jusqu'à −150 ms. Mesuré sur le faux binaire avec un
    traitement brutal (attaque ×6, compresseur 8:1, écrêtage dur, gain qui flotte de ± 50 %) : exact à l'échantillon, pic 18 à 300 fois
    au-dessus du suivant ; sortie muette ou bruit : rapport ≈ 1, refusé.
  - **La latence d'une instance ne change jamais.** La mesure sur la musique (`LatencyEstimator`) reste toutes les 60 s comme
    **diagnostic** : journal « verification sur la musique (diagnostic) : X trames contre L calibrees (ecart …) ; latence inchangee »,
    compteurs `LatencyRechecks` / `LatencyMismatches` dans l'état du superviseur. Elle ne peut demander qu'une **recalibration propre**
    (redémarrage sans couture, fondu vers le brut, comme pour un nouveau preset), et seulement si **5 vérifications de suite** la
    contredisent de la même façon (± 2 trames), à l'échantillon, avec une confiance d'au moins 0,9 (enveloppe et forme d'onde), et d'un
    écart **plus court que 250 ms** : un écart de 250 ms ou plus est un multiple d'une période de temps plausible (60 à 240 BPM), donc une
    ambiguïté de la musique, jamais une raison. Au plus une recalibration automatique toutes les 10 min.
  - **Tenue des index rompue → recalibration immédiate** : entrée de Stereo Tool saturée (`FeedDropped`) ou sortie débordée
    (`OutputDropped`) : fondu de 40 ms vers le brut, instance neuve, calibration. Si rien n'est encore sorti, ou si cela se reproduit moins
    d'une minute après, c'est une panne (relance avec recul, incident) : jamais de boucle de recalibrations. Une sortie illisible reste une
    panne (relance, donc calibration). Après une calibration, le traité ne prend la main qu'une fois que la sortie retardée sert des index
    d'après la calibration (2,4 s + latence − retard) : attente normale, sans alerte de marge, même avec un retard de 5 s. **Conservation des échantillons** : le minimum des trames en vol (données − reçues) par fenêtre de 10 s doit rester stable ;
    une dérive de plus de 250 ms sur deux fenêtres de suite veut dire que Stereo Tool ajoute (silence) ou perd des trames : incident
    « Stereo Tool rend plus de trames qu'il n'en reçoit (silence ajouté ?) … vérifier que -l (faible latence) n'est pas passé » et
    recalibration.
  - **Balayage introuvable** : un nouvel essai avec un processus neuf ; puis incident « Latence de Stereo Tool non calibrée : le signal de
    calibration reste introuvable dans sa sortie (deux essais) … » et mesure sur la musique acceptée seulement nette (confiance d'enveloppe
    ≥ 0,9) et confirmée par une seconde mesure (± 2 trames) ; sinon, après 15 s, la dernière latence **calibrée** pour ce preset **et ce
    `-l`** (`stereotool.latency:<STATION>` = « sha256/l0:trames » ; l'ancienne forme « sha256:trames » est ignorée) ; sinon le brut, avec un
    incident après 30 s. Une latence mesurée sur la musique n'est jamais enregistrée comme référence.
  - **Défauts de production** : retard commun **2000 ms** (borné à 100 – 5000, comme avant), **`-l` non passé** (`stereotool.lowLatency` =
    0). `-l` est **soupçonné** de laisser Stereo Tool compléter par du silence quand son entrée arrive en retard (comportement d'un
    périphérique temps réel) : des trames sont ajoutées, la correspondance des index glisse et l'on entend un trou. Sans `-l`, en tube,
    `stereo_tool_cmd` doit conserver exactement le nombre d'échantillons ; le contrôle de conservation le vérifie en production. À 3 – 5 %
    d'un cœur, `-l` n'apporte rien en charge, et sa faible latence est inutile derrière un retard de 2 s.
  - **État** : « Traité par Stereo Tool (latence calibrée 52 ms, marge … ms) », ligne OnAir « | traitement TRAITÉ (latence calibrée
    52 ms) » ; « latence non calibrée, mesurée sur la musique » ou « latence reprise de la dernière calibration » sinon. `radio-server
    stereotool status` affiche aussi la faible latence (« non (-l non passe, recommande) »). Démarrage : 2,4 s de signal + la latence + le
    calcul, TRAITÉ environ 4 à 5 s après le lancement de Stereo Tool (brut aligné en attendant).
- **Non vérifié sur le vrai binaire** (consigne de ne pas toucher au serveur d'essai) : que `stereo_tool_cmd` sans `-l` conserve bien le nombre
  d'échantillons en tube ; comment le preset de la station traite un balayage à −14 dBFS (porte de bruit, fondu au démarrage, détection de
  silence qui couperait la première seconde : un nouvel essai puis le secours le couvrent) ; le retard de groupe des filtres de séparation
  du preset (le pic pourrait s'écarter de quelques échantillons, sans effet audible sur un fondu) ; l'hypothèse sur `-l`. À contrôler au
  déploiement : journal « latence calibree … (balayage retrouve a N trames, pic X fois au-dessus du suivant) », aucune ligne « derive » ni
  « recalibration » dans les premières heures, et la ligne « diagnostic » des vérifications (des écarts d'un temps y sont attendus).
- **Tests** : calibration exacte (± 1 trame) sous écrêtage dur, compression et gain flottant pour des retards de 0 à 150 000 trames, et
  à travers le vrai tube du faux binaire ; balayage détruit ou absent refusé ; sortie de la calibration jamais servie aux encodeurs, même
  avec le traité demandé dès le premier bloc ; **dix minutes simulées** d'une boucle à 128 BPM avec un traitement lourd : la vérification
  sur la musique se trompe d'un temps (22 500 trames, r ≈ 0,9 : l'ancien superviseur aurait réaligné), la latence calibrée ne bouge pas,
  jamais de brut, jamais de redémarrage ; balayage introuvable : un nouvel essai puis la mesure sur la musique avec l'incident ; entrée
  saturée : recalibration sur une instance neuve ; faux processeur qui complète par du silence quand son entrée tarde : vu par le contrôle
  de conservation, incident, recalibration. Faux binaire étendu (`FAKE_ST_DRIVE`, `FAKE_ST_CLIP`, `FAKE_ST_COMP_THRESHOLD`,
  `FAKE_ST_COMP_RATIO`, `FAKE_ST_WOBBLE`, `FAKE_ST_MUTE_FRAMES`, `FAKE_ST_PAD_LATE_MS`), traitement partagé avec une chaîne en temps simulé
  (`SimulatedStereoToolChain` : routeur pas à pas, faux processeur dans le même processus, horloge simulée).

## Complément du 2026-11-04 — réduction du niveau du traité

Une station trouvait son flux traité trop fort. Baisser la sortie dans l'interface web de Stereo Tool ne tient pas : le réglage est perdu au
prochain redémarrage (voir plus haut). Le serveur applique donc lui-même une **réduction** au son qui sort de Stereo Tool, avant les sorties
« traité ».

- **Réglage** : `stereotool.outputGainDb:<STATION>` en base, de −24 à 0 dB par demi-décibel (0 par défaut). On le saisit en réduction
  positive : « Niveau de sortie » dans la page Stereo Tool de l'administration (audité `stereotool.level`), ou
  `radio-server stereotool reduce RADIO <dB>`. Pas d'amplification : Stereo Tool sort déjà à son plafond.
- **Où** : dans le routeur (`SignalRouter.ProcessedGainDb`), sur le seul signal de Stereo Tool, avant le fondu avec le brut. Le brut garde
  son niveau : sorties « brut », bypass, secours et démarrage. La calibration et la vérification de la latence lisent l'historique non réduit.
- **Quand** : l'administration l'applique tout de suite, la ligne de commande sous 2 s (relecture des réglages). Le changement passe par une
  rampe linéaire de 100 ms par écart de gain de 1 (environ 50 ms pour 6 dB), jamais par un saut.
- **Vu** : page Stereo Tool (« Réduction »), `stereotool status`, ligne OnAir « traitement TRAITÉ (…), niveau −3.0 dB ». Le contrat de
  l'API ne change pas : le poste ne montre pas encore ce réglage.
- **Tests** : en temps simulé, le rapport traité / brut passe de 0,5 à 0,25 en une rampe monotone d'environ 50 ms, puis vaut le brut à
  son niveau pendant un bypass ; dans l'administration, bornes, saisie illisible, persistance, audit et application immédiate au routeur.

## Complément du 2026-11-05 — le niveau vaut pour tout ce qui part sur les sorties « traité »

Mesures en LUFS sur un flux réel, avec une réduction réglée à −20 dB : traité ≈ −29 LUFS, **brut pendant la calibration ≈ −14,6 LUFS** (crête −1,2 dBFS), soit environ
15 dB de plus pendant 5 s à chaque redémarrage. Un clic sur bypass ou une panne de Stereo Tool donnait le même saut. Le « brut garde son niveau » du complément précédent est
abandonné pour les sorties « traité ».

- **Où** : toujours dans le routeur (`SignalRouter.ProcessedGainDb`), mais après le fondu traité / brut, sur le tampon des seules sorties « traité ». Traité et brut restent alignés et au
  même gain pendant le fondu. Démarrage, calibration, secours automatique, bypass : le brut part au niveau réglé. Aucune allocation par bloc : ce tampon existait déjà.
- **Sorties « brut »** : inchangées, elles reçoivent le bus intact (`EncoderSignalSource.Dry`). La calibration et la vérification de la latence lisent toujours l'historique non réduit.
- **Quand** : acquis d'emblée tant que rien n'est parti, pas de rampe depuis 1 au démarrage. Le réglage est lu avant le premier bloc du routeur (ordre de démarrage : ADR-0051, complément
  du 2026-11-05). Ensuite, même rampe qu'avant (100 ms par écart de gain de 1), y compris sur le brut pendant un bypass.
- **Traitement désactivé** : le réglage vaut aussi. Couper Stereo Tool ne fait pas remonter le son d'un coup, l'état le dit (« réduit de 20 dB ») et la carte reste sur la page. Le remettre à
  0 rend le bus tel quel.
- **Conséquence voulue** : le brut réduit est plus bas que le traité réduit (≈ −34,6 LUFS contre −29 LUFS dans la mesure ci-dessus) : jamais plus fort, quitte à être un peu plus discret ces
  quelques secondes.
- **Vérifié** : mêmes conditions que le complément de l'ADR-0051, faux Stereo Tool de gain 1,9, réduction de 20 dB, sonie momentanée après le retour du serveur : brut **−22,9 LUFS** avant le
  correctif, **−43,0 LUFS** après, traité −37,3 LUFS dans les deux cas. Tests en temps simulé (`StereoToolOutputLevelTests`) : −20 dB dès la première trame, sorties « brut » identiques
  au bus à l'échantillon, fondu aligné et monotone, panne au niveau réglé, rampe en bypass, aucune allocation par bloc. **Non joué** : le vrai Stereo Tool.

## Complément du 2026-10-20 — réglages déplacés vers l'administration web du serveur (poste 0.3.4)

Demande de la direction : « Je ne veux plus voir le site Stereo Tool sur le client ». Les fenêtres **Stereo Tool** (WebView2, ticket,
certificat épinglé dans le navigateur intégré) et **Diffusion** quittent le poste, avec la section Paramètres › Diffusion et le paquet
`Microsoft.Web.WebView2`. Bypass, preset, licence, interface de Stereo Tool et sorties se règlent dans l'**administration web servie par le
serveur** (`{API}/admin/`). Le poste n'y ajoute qu'une entrée « **Administration du serveur…** » (barre du haut et Paramètres ›
Administration, administrateur seulement, grisée avec sa raison sinon) qui ouvre cette adresse dans le **navigateur par défaut** ; un
certificat auto-signé épinglé (ADR-0039) y est annoncé en une phrase (le navigateur avertit une fois). La bande d'état garde l'état en
lecture seule (TRAITEMENT : BYPASS / SECOURS BRUT / DÉMARRAGE, sorties BLOQUÉ, LOGGER COUPÉ). Les routes de l'API (`S/stereotool`,
`S/outputs`, ticket du mandataire) ne changent pas ; les clients typés `ApiStereoToolStore` et `ApiBroadcastOutputStore` restent dans
`Radio.Client.Core` pour les tests d'intégration de l'API.
