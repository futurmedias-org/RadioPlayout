# ADR-0013 — Encodeurs de flux, chaîne DSP, métadonnées

[English](0013-encodeurs-dsp-metadonnees.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- **Prise de son sur le bus** (`MixBus.AddTap`) : le thread audio écrit chaque bloc rendu dans un anneau SPSC pré-alloué,
  l'encodeur le lit à son rythme ; en retard, le bloc est perdu et compté, le rendu n'attend jamais. Un bus porte jusqu'à
  quatre prises (encodeurs, logger d'antenne au jalon 10, PFL).
- **Chaîne DSP post-master** (`IDspStage`, `DspChain`) sur le thread audio, contrat RT strict : gain et limiteur de crête
  fournis ; un étage qui lève met la chaîne en contournement, le son passe brut, événement `DspFault`. Le traitement
  multibande n'est pas dans le moteur : il reste externe (Stereo Tool en ligne de commande via `ProcessorCommand`, PCM
  stdin → stdout, devant FFmpeg), ce qui correspond à la chaîne existante de la station pilote. L'hébergement VST est un
  `IDspStage` du client Windows, non livré en V1 (le serveur est Linux).
- **Encodage par sous-processus FFmpeg** (LGPL déjà embarqué) : MP3 (libmp3lame), AAC (ADTS), Opus (Ogg), à partir de
  PCM f32le au rythme réel. Bus muet (veille chaude, sortie fermée) → silence au rythme réel : le montage reste ouvert,
  les auditeurs restent connectés.
- **Serveurs** : Icecast 2 par `SOURCE` HTTP/1.0 + Basic (compatible 2.3 → 2.5, comme libshout), SHOUTcast v1 (port + 1,
  mot de passe, `OK2`, en-têtes `icy-*`) et v2 en mode compatible (`mot de passe:#id`). Reconnexion à recul exponentiel
  1, 2, 4 … 60 s ; la pompe PCM et FFmpeg ne s'arrêtent jamais pendant une coupure, la file d'octets est bornée
  (6 s, les plus anciens sont jetés) et purgée à la reconnexion pour repartir du direct.
- **Métadonnées** par connexion HTTP séparée (`/admin/metadata`, `/admin.cgi`), jamais dans le flux ; mode `Off`,
  `Immediate` ou `Delayed` (compensation du tampon encodeur + lecteur, 8 s par défaut) ; un titre en attente est remplacé
  par le suivant ; renvoi après reconnexion. Le titre ne change que pour les types autorisés (musique par défaut) :
  un jingle ne remplace pas le titre.
- **Now-playing** : fichiers texte / JSON / XML écrits atomiquement et webhook JSON, mêmes règles de titre.
- **Où tournent les encodeurs** : là où joue l'automation. Le serveur les tient quand il a l'antenne et en veille chaude
  (silence). Un studio local qui voudrait diffuser lui-même utilisera le même code sur son bus ON AIR, mais pas sur le
  même montage en même temps : V1 recommande le mode télécommande (le serveur joue et diffuse) ou un encodeur externe
  sur la console du studio.

**Alternatives écartées** : encodeur in-process (LAME/Opus natifs : dépendances par plateforme, risque pour l'antenne) ;
`PUT` + `Expect: 100-continue` seul (Icecast < 2.4.1 le refuse) ; métadonnées in-band ICY (impossible avec Ogg, cassent
les lecteurs sur reconnexion) ; couper le flux en veille chaude (les auditeurs décrochent à chaque prise d'antenne studio).

**Mesure** : voir `tools/endurance.sh` (soak headless avec mini Icecast, débit, reconnexions, mémoire).

## Complément du 2026-10-08 — sorties mortes sans alerte après 53 h 22 min (station pilote) et chiens de garde

**Incident** (serveur 0.1.0-36, Stereo Tool intégré ADR-0041 actif) : service démarré le 03/10 à 23:07:15 ; le 06/10 vers 04:29:50, le flux
« icecast » (MP3 128 vers `/live` sur l'Icecast local, signal traité) **et** le logger d'antenne cessent de recevoir du son au même instant.
À 04:30:00 Icecast déconnecte la source (« socket timeout », `source-timeout` 10 s). radio-server ne voit rien pendant plus de deux jours :
statut « Streaming » avec un compteur figé à 3 002 265 ko, socket vers 127.0.0.1:8000 en CLOSE-WAIT, pas de reconnexion, pas d'incident ;
seul symptôme au journal, « métadonnées refusées (HTTP 400) » à chaque titre (Icecast : « metadata on non-existent source /live ») ; piges
horaires de 0 octet du 06/10 05:00 au 08/10 12:00 (04.mp3 : 27 Mo, 30 min). Le routeur, Stereo Tool (TRAITÉ, marge 1724 ms) et l'antenne
tournaient ; les deux FFmpeg étaient affamés (stdin vide). `systemctl restart` a tout remis en marche.

**Cause (certaine, reproduite)** : les pompes PCM au rythme réel du flux et du logger calculaient les trames dues par
`(maintenant − départ) × 48 000 / Stopwatch.Frequency`. Sous Linux `Stopwatch.Frequency` vaut 10⁹ (nanosecondes) : le produit dépasse
2⁶³ au bout de 2⁶³ / 48 000 ns = **192 153,6 s = 53 h 22 min 33 s**, devient négatif, et la pompe croit pour toujours avoir de l'avance :
elle ne lit plus sa prise et n'écrit plus rien dans FFmpeg. Les deux pompes partaient au démarrage du service (celle du logger ne repart pas
à chaque fichier, seul FFmpeg change) : arrêt simultané, ~1,4 s après 03/10 23:07:15 + 53 h 22 min 33 s. Le FFmpeg gelé avait lu
73 783 898 791 octets = 192 146 s de f32 stéréo 48 kHz, juste sous le seuil. Sous Windows (10⁷ ticks/s) il aurait fallu 222 jours : aucun
test ne pouvait le voir. Rien ne l'a signalé parce que la boucle réseau ne détecte une coupure qu'en écrivant, et sans octets elle n'écrit
jamais ; le compteur, la prise du routeur (anneau plein, pertes comptées en silence) et le logger n'avaient pas de surveillance.

**Correction** : `MonotonicClock` (Radio.Audio) convertit tout écart de ticks en trames ou en millisecondes en divisant avant de
multiplier (exact, sans débordement avant des millions d'années, horloge injectable pour les tests) ; une pompe commune `PcmPump` (flux et
logger) s'en sert, comme le silence fabriqué du routeur et les `IsLive` des prises (celui d'une prise du routeur jamais écrite aurait débordé
à 106 jours d'uptime de l'hôte). Aucun autre compteur en cause : index du routeur, `FrameHistory`, anneaux SPSC et compteurs d'octets sont
en `long` monotones.

**Chiens de garde** (plus jamais une sortie morte en silence) :

- **Flux** (`StreamEncoder`, chaque seconde) : octets envoyés quand le flux est connecté, et octets PCM donnés à FFmpeg en permanence (la
  pompe donne du silence quand le bus se tait : rien ne justifie un arrêt). Plus de **5 s** sans progression : avertissement, passage en
  reconnexion avec « BLOQUÉ : aucun octet envoyé depuis 6 s ; relance n° 1 (nouvel FFmpeg, nouvelle connexion) » — l'hôte lève l'incident
  existant « Flux « icecast » coupé … », puis « rétabli » —, connexion refaite tout de suite, nouvel FFmpeg, cadence de la pompe remise à
  zéro et arriéré de la prise jeté (thread de pompe neuf s'il ne tourne plus). Un blocage hors connexion (FFmpeg plus alimenté pendant une
  reconnexion) lève son propre incident. Relances espacées (10, 20, 40, 60 s) tant que le blocage dure, un seul incident par blocage ;
  l'état porte `restarts` et `stalledSeconds` (contrat 1.8). Les octets qui arrivent pendant la grâce qui suit une relance (fin de l'ancien
  FFmpeg) ne valent pas guérison.
- **Fermeture par le serveur** : une lecture reste en attente sur la connexion source (Icecast et SHOUTcast n'y envoient rien) ; 0 octet
  (FIN, CLOSE-WAIT) ou reset → reconnexion, immédiate après une session d'au moins 5 s (sinon le recul habituel, pour ne pas boucler sur un
  serveur qui ferme tout de suite).
- **Titres refusés** : un refus HTTP 400 / 404 sur le mount alimenté déclenche une vérification — le serveur dit « Source does not exist »,
  ou plus aucun octet ne part en 1,5 s, ou deux refus de suite en MP3 / AAC → reconnexion. Un titre envoyé à un autre mount (ADR-0040) ou un
  refus isolé sur un flux Ogg qui avance ne coupe rien ; 401 / 403 (identifiants d'administration) non plus.
- **Logger d'antenne** : fichier de l'heure qui n'avance plus pendant **10 s** (hors arrêt pour disque plein, déjà signalé) → incident
  « logger » « Logger d'antenne BLOQUÉ : 05.mp3 n'avance plus depuis 10 s ; relance n° 1 de l'enregistrement », nouvel FFmpeg sur le même
  fichier (ouvert en ajout : les trames se suivent), pompe remise à zéro ; « Logger d'antenne rétabli … » quand le fichier grossit de nouveau.
- **Prises du routeur** : un anneau de sortie plein (lecteur muet) est écrit au journal au début et à la fin de l'épisode (« Routeur : la
  sortie « icecast » ne lit plus … ») et dans la santé (« prise « icecast » saturée … »).
- **Santé, ligne OnAir, poste** : contrôle `encodeurs` dégradé quand un flux est bloqué, en reconnexion ou en panne, ou une prise saturée ;
  `logger` dégradé quand il est bloqué ou arrêté. Ligne OnAir : « | flux : icecast BLOQUÉ (aucun octet depuis 12 s) », « | logger : BLOQUÉ
  (05.mp3 immobile depuis 12 s, relance n° 1) ». Poste : la puce « icecast BLOQUÉ » ou « LOGGER COUPÉ » remplace TECHNIQUE OK.
- **Mini Icecast** : `radio-server encoder listen --strict [--source-timeout 10]` déconnecte une source muette et refuse les titres d'un mount
  sans source, comme Icecast, pour voir ces chiens de garde à l'œuvre.

**Tests** (`OutputWatchdogTests`, `OutputHealthTests`, `AntennaRefonteTests`) : conversions à 53 h et à dix ans ; pompe, flux réel (FFmpeg +
mini Icecast) et logger réel avec une horloge Linux avancée au-delà du débordement, chien de garde coupé — les trois échouent avec l'ancien
calcul (plus aucun octet), passent avec le nouveau ; flux connecté qui n'envoie plus rien relancé avec une nouvelle connexion et compté ;
FFmpeg affamé hors connexion (un incident, pas un par relance) ; source muette fermée par le serveur reconnectée sans aucune écriture ; titre
refusé « Source does not exist » suivi d'une reconnexion et du renvoi du titre ; logger figé puis rétabli (incidents, santé) ; thread de pompe
coincé remplacé sans double lecture de la prise ; anneau du routeur plein signalé puis guéri ; textes de santé et de la bande d'état.

**Limites** : la santé reste « dégradée », jamais « en panne » : le chien de garde global (watchdog systemd à l'époque, sonde de vivacité depuis l'ADR-0042) ne relance pas tout le service pour une sortie (le
chien de garde de la sortie s'en charge) ; un FFmpeg qui produirait des octets sans son (pompe vivante, contenu faux) n'est pas détecté.
