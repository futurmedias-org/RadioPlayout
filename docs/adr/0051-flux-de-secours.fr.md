# ADR-0051 — Flux de secours : repli Icecast, processus qui n'écrit jamais, relais des sorties externes

[English](0051-flux-de-secours.md) · **Français**

**Date** : 2026-11-05 · **Statut** : accepté · **Complète** ADR-0008 (reprise à l'heure courante), ADR-0013 (encodeurs), ADR-0041 (Stereo Tool),
ADR-0043 (chart Helm), ADR-0049 (plusieurs stations). **Contrat** : inchangé (1.19).

## Contexte

- Le serveur d'antenne est une seule instance (`Recreate`, verrou d'antenne, ADR-0008). Un `helm upgrade` coupe 11 à 13 s, puis 5 s de son brut, le temps que Stereo Tool
  se calibre. Un plantage coupe aussi longtemps que le redémarrage.
- La reprise à la position du titre existe déjà (complément ADR-0008 du 2026-10-03) : elle évite de sauter le titre, pas la coupure.
- Le flux public peut partir vers un Icecast externe, avec **une seule connexion source** : un repli sur l'Icecast local ne le protège pas.
- Tout changement de tag recréait aussi Icecast et MariaDB : `app.kubernetes.io/version` était dans leurs gabarits de pods, et `helm.sh/chart` aussi, dont la version suit celle du serveur.

## Décision

```
radio-server ─(MP3)─► Icecast local /<station>
                          │ fallback-mount /<station>-secours + fallback-override
radio-server secours ─(MP3, silence puis musique)─► /<station>-secours
Icecast local /<station> ─► relais ffmpeg -c copy ─► Icecast externe
```

### Icecast et MariaDB ne suivent plus le tag
Gabarits de pods sans `app.kubernetes.io/version` **ni `helm.sh/chart`** (helper `radio-server.stablePodLabels`) : avec le seul retrait de la version, le premier changement de version du chart
aurait encore relancé Icecast. Les étiquettes des objets et les sélecteurs ne bougent pas. Le retrait lui-même recrée ces deux pods **une fois**.

### Repli Icecast
`secours.enabled` et la liste des stations (`secours.stations`, sinon `stations.codes` en mode `all`, `station.code` en mode `single`) : chaque point de montage reçoit dans `icecast.xml`
`<fallback-mount>/<station>-secours</fallback-mount>` et `<fallback-override>1</fallback-override>` ; le montage de secours est `<hidden>1</hidden>`. Icecast n'a pas de repli par motif : une
station créée à chaud n'est couverte qu'après l'avoir ajoutée à la liste. `<sources>` compte deux sources par station + 1 (sinon Icecast refuse la seconde source). Avec `icecast.existingSecret`,
ces blocs s'ajoutent à la main (`docs/kubernetes.md`).

### Commande `radio-server secours`
Processus à part, stations de `--stations`, `RADIO_SECOURS_STATIONS`, sinon celles de `run` (`RADIO_STATIONS`, `RADIO_STATION`).

- **Il n'écrit jamais en base.** Tous ses contextes passent par `RadioDbReadOnly` : `ReadOnlyCommandGuard` refuse toute commande qui n'est pas une lecture (MariaDB comme SQLite, `SaveChanges`,
  `ExecuteUpdate`, `ExecuteDelete`, SQL brut, `SELECT … FOR UPDATE`) avant qu'elle n'atteigne la base, `ReadOnlySaveGuard` refuse `SaveChanges`. Il n'utilise ni `AirLockService`, ni `PlaylistStore`,
  ni `DurableWriter`, ni `LogLoader` : pas de verrou d'antenne, pas d'as-run, pas d'incident, pas de version de synchronisation, pas de scan. Il ne migre pas (pas de conteneur d'initialisation).
- **Encodeur permanent** vers `/<station>-secours` : le `StreamEncoder` des sorties (chiens de garde, reconnexion), sur une source commutable (`SwitchablePcmSource`). Rien de branché, `PcmPump` donne du
  silence au rythme réel : FFmpeg et la connexion ne voient qu'un flux continu. Codec, débit, arguments ffmpeg, identifiants et nom du flux sont ceux de la sortie locale. Sortie locale = sortie active
  vers l'Icecast maison (`RADIO_ICECAST_HOST`, port), de préférence sur `/<code en minuscules>`. Fréquence : celle du moteur (`--rate`, 48 kHz par défaut), comme le serveur, qui n'utilise pas non plus
  la fréquence du profil pour encoder.
- **Instantané** : playlist non terminée, verrou, sorties toutes les secondes ; stations toutes les 3 s ; gabarit des titres et heures du log pas encore chargées (état 0, 3 h d'avance) toutes les 30 s. En
  mémoire : si la base disparaît, il continue avec ce qu'il a, et une lecture courte (400 ms) est tentée à la perte de la source pour avoir la position notée par un arrêt propre. Lectures et décisions sont dans
  deux boucles : une base figée ne retarde pas la détection.
- **Détection** : `/status-json.xsl` toutes les 500 ms, une boucle par Icecast quel que soit le nombre de stations. **Une source existe seulement si son montage a `stream_start`** : une seconde après la perte, Icecast 2.4
  republie le montage sans source, servi par son repli (`{"listeners":0,"listenurl":"…/radio"}`, `source_recheck_mounts`, vu sur un vrai Icecast 2.4.4). S'en tenir à la présence du montage aurait fait croire au retour de la
  source. Icecast muet n'est pas une perte.
- **À la perte** : un moteur complet le temps de la coupure (`AudioEngine` à horloge logicielle, `AutomationEngine`) sur une playlist en mémoire copiée de l'instantané, et `ResumeAfterRestart`, la reprise du
  serveur : même calcul (cue-in + maintenant − ancre), mêmes refus (fin à moins de 3 s — 1 s depuis le complément du 2026-11-08 —, heure fixe passée, fichier absent), mêmes repères, gain, segues, voix posées, heures fixes. Aucun abonné n'écrit. Pas d'exécuteur de
  commandes (une action de la grille ne part pas du secours), pas de bouche-trou, pas de rendu d'extraits.
- **Au retour** : `fallback-override` ramène les auditeurs dès que la source se connecte ; le serveur ne se connecte donc qu'avec du son à envoyer (complément du 2026-11-05), et les auditeurs restent sur le secours jusque-là. Le moteur continue 3 s (une source qui retombe retrouve le titre en cours), fondu d'1 s, silence.
- **Titre** : suit la base en veille (l'auditeur qui passe au secours a déjà le bon titre), le moteur pendant la coupure ; même règle que les encodeurs (`NowPlayingFormatter.Display`), jamais d'export ni de webhook.
- **Studio à l'antenne** (bail client en cours) : pas de reprise, le flux du serveur était déjà du silence ; le bail passe par le serveur, il expire vite s'il est mort, le secours reprend alors.
- **Sonde** : `/healthz/live` (la boucle tourne ; une base absente ne relance jamais le pod) et `/healthz/ready` (la base a répondu une fois : un pod neuf sans instantané ne remplace pas l'ancien).

### Arrêt du serveur
`StationHost.DisposeAsync` ferme les sorties juste après l'arrêt du moteur, avant le logger et Stereo Tool, et ensemble (`StationEncoderRunner.CloseOutputsAsync`) : tant qu'une source reste connectée sur un bus muet, Icecast
garde les auditeurs dessus, en silence, au lieu de les passer au secours.

### Relais
- Colonne `EncoderProfiles.RelayFromMount` (migration `RelayFromMount` ; SQLite : colonne ajoutée par `migrate`). Hors du contrat : `EncoderProfileRow.Apply` n'y touche pas, une modification de la sortie depuis le poste
  garde le relais. Administration (fiche d'une sortie, champ « Relayée depuis le montage local »), ligne de commande (`encoder relay <station> <nom> <montage|off>`).
- Le serveur ne lance plus cette sortie (`GetServerEncodersAsync`). Le secours lance `ffmpeg -i http://<icecast>/<montage> -c copy … pipe:1`, et les octets partent par les **mêmes connexions source** que les encodeurs
  (`IStreamSink`). **Écart assumé avec « ffmpeg vers la cible »** : pas de `icecast://` dans ffmpeg, parce que toutes les constructions n'ont pas libshout (celle du poste de développement l'a, rien ne le garantit), qu'un mot de passe
  n'a rien à faire sur une ligne de commande, et que SHOUTcast marche ainsi tout seul. ffmpeg qui s'arrête est relancé sans fermer la connexion vers la cible ; elle ne s'ouvre qu'aux premiers octets (une source muette ne prend pas le montage).
- **Refus clair si le format diffère** (`RelayRules`) : codec, débit, fréquence, canaux, signal traité ou brut, arguments ffmpeg ou processeur, MP3 et AAC seulement (un flux Ogg ne se recopie pas d'une source à l'autre). À
  l'enregistrement du relais, à tout enregistrement d'une sortie relayée ou de sa source, et par le secours avant de lancer le relais.
- **Titres** : le secours les connaît par la base. Lire ceux d'Icecast ne convenait pas : sans `charset`, Icecast 2.4 prend le titre pour du Latin-1 (« BeyoncÃ© » dans `status-json.xsl`) et un montage caché n'y figure pas.
- Le relais est un auditeur du montage local : `ListenerPoller` le retire du compte d'auditeurs.

### Chart
Déploiement `<release>-secours`, **désactivé par défaut** : son propre `secours.image.tag`, **jamais repris de `image.tag`** (rendu en échec si vide), étiquettes stables, variables en clair (pas de ConfigMap du serveur). Rendu identique
quel que soit `image.tag`. `RollingUpdate`. Profil « restricted », médiathèque et données en lecture seule, pas de Stereo Tool, pas de secret d'administrateur. NetworkPolicy : aucune entrée, sortie vers la base et Icecast quand
`networkPolicy.egress` est restreinte ; la NetworkPolicy de la base s'ouvre à lui. Affinité obligatoire avec le nœud du serveur (`secours.sameNodeAsServer`, volume RWO). L'ingress du flux en mode `all` exclut `-secours` de son expression.

### Son
Pas de Stereo Tool : le son est moins traité pendant une coupure. `secours.gainDb` cale le niveau, limiteur à −1 dBFS compris. Le changement s'entend au passage, dans les deux sens.

## Ce que le secours ne couvre pas
- **Le nœud** : serveur et secours sont sur le même (volume RWO), Icecast aussi le plus souvent. **Icecast local** : s'il tombe, ses auditeurs tombent ; les relais reprennent à son retour.
- **Automation** : ni bouche-trous (un trou reste un silence), ni événements, liaisons ou lignes Commande, ni extraits à venir, ni sécurité d'antenne. ASSIST, LIVE et une pause du serveur repartent en AUTO.
- **Traces** : ni as-run, ni compteurs, ni piges, ni incident, ni webhook pendant la coupure. Une ligne reprise par le serveur compte sans le trou (règle de 2026-10-03) ; une ligne jouée entièrement par le secours n'existe pas au relevé.
  Le passage en secours ne se lit que dans le journal du pod de secours.
- **Le retour sur une autre ligne** : si le titre finit pendant la coupure, le secours enchaîne, et le serveur, de retour, relance la ligne suivante à son début (règle de la reprise) : cette partie est réentendue. Sur le même titre, aucun saut.
  **Corrigé** par le complément du 2026-11-08 : le serveur reprend la suite là où le secours l'a menée.
- **Le poste** : une sortie relayée n'a pas d'état côté serveur (contrat inchangé), le poste la montre sans état.
- **Le début** : silence de 0,3 à 0,9 s, le temps de voir la perte et de démarrer le décodage (mesures ci-dessous).
- **Codecs** : pas de secours pour une sortie locale Opus ou FLAC. **`--rate`** : un serveur à une autre fréquence demande le même `--rate` ici (`secours.extraArgs`).
- **Docker Compose** : non prévu.

## Écartés
- **Deux serveurs en parallèle, un maître et un second prêt** : le verrou d'antenne, les piges et l'as-run supposent une seule instance ; le secours reste un consommateur en lecture seule, sans rien à arbitrer.
- **Décoder en permanence pour réduire le silence** à la seule détection : quelques % de cœur par station en continu pour gagner 0,2 s.
- **Sondage plus court que 500 ms** : autant d'appels dans le journal d'accès d'Icecast pour moins de 250 ms en moyenne.

## Vérifications
Tests unitaires (`tests/Radio.Server.Tests/Secours`) ; `RADIO_TEST_ICECAST=hôte:port` et `RADIO_TEST_ICECAST_PASSWORD` activent un test avec un vrai Icecast.

Joué en vrai le 2026-11-05 sur un poste Windows : vrai `radio-server run` et vrai `radio-server secours`, vrai Icecast 2.4.4 (conteneur), le xml rendu par le chart pour le dernier passage et les mêmes blocs écrits à la main avant, MariaDB 10.11 et SQLite, un auditeur `curl` sur `/radio`, un sur le montage
relayé, fichiers à fréquence glissante pour lire la position dans le son :

| Scénario | Base | Silence entendu | Position après la coupure | Auditeur relayé |
|---|---|---|---|---|
| Serveur tué (`Stop-Process -Force`) | SQLite | 0,56 à 0,60 s | l'heure d'horloge, ±0,6 s | même silence, connexion gardée |
| Serveur tué | MariaDB | 0,34 à 0,64 s | idem | même silence, connexion gardée |
| Arrêt propre (`--minutes`) | SQLite | 0,72 s | idem | — |
| Base arrêtée, puis serveur tué | MariaDB | 0,88 s (les 400 ms de lecture comprises) | idem | même silence, connexion gardée |

Au retour du serveur : aucun silence, pas de saut sur le même titre (sans Stereo Tool : voir le complément du 2026-11-05). Icecast relancé : auditeurs perdus (attendu), tout le monde se reconnecte. Relais posé sur une sortie qui diffuse, en ligne de commande : 4 s entre le départ de la
source du serveur et l'arrivée du relais avec le recul de l'époque, 3 s au plus désormais ; les auditeurs de cette sortie sont déconnectés (une connexion source, pas de repli chez elle).

**Non joué** : Kubernetes (`helm template` et `helm lint` seulement, aucun déploiement), `libretime/icecast` (la même version 2.4.4, une autre image), Stereo Tool, l'ingress du flux avec l'expression modifiée sur un vrai contrôleur, un Icecast externe réel, SHOUTcast réel pour le relais (mini-serveur des tests pour Icecast seulement), un NFS ou un SMB en lecture seule.

## Complément du 2026-11-05 — retour sans silence

Essai réel sur une station avec un vrai Stereo Tool, serveur arrêté puis relancé, auditeur enregistré sur le montage local : 1,99 s à −91 dB juste après le retour. L'essai ci-dessus, sans Stereo Tool, ne pouvait pas le voir, et l'option « retenir la connexion du serveur jusqu'à son premier son », écartée sur cette mesure, est reprise ici.

**Cause.** Le routeur sert le son avec un retard commun (2 s, ADR-0041). `StationEncoderRunner.StartAsync` lançait le routeur et les encodeurs, puis `StereoToolService.StartAsync` posait ce retard : le son déjà servi repartait 2 s en arrière, sur un historique vide, donc des zéros. La source était connectée depuis le début : `fallback-override` ramenait les auditeurs d'une musique qui jouait vers ces 2 s de silence.

**Décision : une sortie prend son point de montage quand elle a du son à envoyer.**
- **Routeur** (`SignalRouter`) : aucune prise ne reçoit rien tant que le retard n'est pas écoulé et que le bus reste sous −60 dBFS (`FirstSoundLevel`). Le silence du bus compte aussi : le moteur qui démarre son décodage ou attend le bail n'a pas de son à donner. La première trame servie est du son.
- **Encodeur** (`StreamEncoder`) : `Start` ne bloque jamais. Sur une prise sans son, FFmpeg, la pompe et la connexion attendent en tâche de fond, état « connexion », sans incident. La connexion attend ensuite les premiers octets de FFmpeg, 2 s au plus (`FirstBytesTimeout`) : sans cela, les auditeurs passaient sur une source qui n'envoyait encore rien.
- **Ordre** : `StationHost` lance `StereoToolService` avant `StationEncoderRunner`, et `StereoToolEngine.Configure` pose le retard tout de suite. Retard et niveau sont donc en place avant le premier bloc du routeur. Le moteur tourne depuis `service.StartAsync` : rien de tout cela ne le retient.
- **Borne** : retard + 12 s (`FirstSoundGraceMs`), comptés depuis le démarrage de l'encodeur. Elle ne dépend pas de Stereo Tool : absent, en panne ou en retard, son brut est là au bout du retard. Passé la borne (station muette, bail client), les prises s'ouvrent pour de bon et le flux part en silence, comme avant. 12 s couvrent l'attente du bail (10 s) : `instanceId: pod` ne laisse plus de silence au retour, les auditeurs restent sur le secours pendant ce temps.
- **Toutes les sorties, avec ou sans secours** : sans repli, le montage reste sans source pendant ces secondes au lieu de servir du silence. Une sortie ajoutée ou modifiée une fois les prises ouvertes n'attend pas. Un encodeur arrêté pendant l'attente n'a rien démarré : il s'arrête tout de suite.

**Ce qui ne change pas** : le serveur revient avec son retard de 2 s, pas le secours. Déduit du code, non mesuré : le passage fait réentendre environ 2 s du titre.

**Mesures.** Vrai Icecast 2.4.4 (conteneur), vrais `radio-server run` et `radio-server secours`, SQLite, faux Stereo Tool (vrai processus, calibration comprise), serveur tué (`Stop-Process -Force`) puis relancé, auditeur `curl` décodé ensuite (silences de 20 ms et plus sous −50 dB) :

| Scénario | Silence au retour | Source de retour après la relance |
|---|---|---|
| Avant le correctif, faux Stereo Tool | **1,96 s** | 1,7 s |
| Après, faux Stereo Tool | **aucun** | 3,7 s |
| Après, binaire absent (brut) | aucun | 4,0 s |
| Après, sans traitement intégré | aucun | 1,7 s |
| Après, autre identité et coupure d'1 s (bail encore 9 s) | aucun | 11,7 s |

Tests : `tests/Radio.Tests/Encoders/OutputFirstSoundTests.cs` (routeur en temps simulé, vrai FFmpeg et flux décodé, borne, arrêt pendant l'attente) et `tests/Radio.Server.Tests/Hosting/OutputStartOrderTests.cs` (ordre de démarrage d'une vraie station).

**Non joué** : le vrai Stereo Tool, Kubernetes, un arrêt propre par SIGTERM, un Icecast externe réel.

## Complément du 2026-11-05 — un secours sans source le dit

**Incident réel.** La sortie locale d'une station a été désactivée depuis l'administration. Le montage `/<code>` a disparu ; le processus de secours est resté deux heures en `Waiting`, sans encodeur, avec une seule ligne d'information par minute. La protection avait disparu et rien ne le disait à personne.

**Le serveur sait quelles stations sont couvertes par le chart.** `secours.enabled` ajoute `RADIO_SECOURS_STATIONS` à la ConfigMap du serveur, la liste que le pod du secours reçoit déjà en clair. Le serveur ne parle jamais au secours (`secours.image.tag` à part, il peut être plus ancien) : il croise cette liste avec les sorties en base (`SecoursWatch`, `SecoursReadiness.Evaluate`). Sans `secours.enabled`, rendu identique et aucune requête de plus. Activer le secours relance désormais le serveur une fois (sa ConfigMap change) ; le pod du secours et Icecast ne bougent pas pour autant : vérifié par `helm template` avant et après sur tous les jeux de `ci/`.

**Peut-il prendre le relais ?** Il faut une sortie active vers `/<code en minuscules>`, sur l'Icecast local (`RADIO_ICECAST_HOST`, si le serveur le connaît), encodée par le serveur (pas un relais), en MP3 ou AAC. C'est plus strict que le processus (`SelectPrimary` se rabat sur une autre sortie locale) : le chart ne donne un repli qu'à `/<code>`, une autre sortie locale ne protégerait pas ses auditeurs. Une station désactivée ne demande rien : arrêtée, son secours aussi.

**Où cela se lit.**
- **Diffusion et fiche d'une sortie** : celle qui alimente le secours est marquée (« ALIMENTE LE SECOURS »). La désactiver, la supprimer ou l'enregistrer autrement (montage, codec, relais, case décochée) quand elle est la seule demande un second geste, une case qui dit la conséquence. Le serveur refuse aussi un formulaire qui n'a pas ce geste. Une sortie relayée depuis ce montage tombe avec lui : la case la nomme. Une action depuis le poste (`PUT`, `DELETE S/outputs`, contrat inchangé) ou la ligne de commande n'a pas de second geste : l'alerte et le tableau de bord suivent.
- **Tableau de bord** : la station demande attention, sa fiche dit « Secours inactif » et pourquoi, la santé montre PRÊT ou INACTIF. La phrase du haut et la touche de la station suivent. Le contrôle reste hors de `HealthReportDto` : c'est une lecture en base, et `/healthz` ne doit jamais en dépendre.
- **Alerte** (ADR-0053) : événement `secours`, gravité Attention, confirmation de 30 s.
- **Métrique** (ADR-0052) : `radio_station_secours_ready{station}`, par station couverte.
- **Journal du processus** : après une minute en `Waiting`, une ligne `Warning` qui dit la cause, une seule fois par épisode, puis une ligne d'information quand la source revient. Le processus n'écrit toujours jamais en base ; un serveur arrêté ne pouvant plus rien dire, c'est le seul qui parle à ce moment-là.

**Non couvert.** Le serveur ne sait pas si le processus de secours tourne : pod arrêté ou en échec, la métrique reste à 1 (voir `kube_deployment_status_replicas_available`). Un `icecast.existingSecret` sans le bloc de repli n'est pas détecté non plus. Une sortie « web » automatique supprimée revient au prochain démarrage de la station (ADR-0049) : pour s'en passer, la désactiver.

## Complément du 2026-11-08 — au retour, le serveur reprend la suite là où le secours l'a menée

**Incident réel** (production, déploiement du 08/11 à 21:30, journaux des deux pods). Arrêt propre à 21:30:47 dans les deux dernières secondes de « Your Loving » (3:18 diffusés). Le secours prend le relais : « non repris (fin trop proche, reste 0:01) », il lance tout de suite le sweeper (21:30:47,9), puis le titre suivant (21:30:50,6). Le serveur revient à 21:30:52 : « non repris (fini pendant l'arrêt) », « Reprise d'antenne sur « Sweeper court J » à +00:00 », le titre suivant repart de son début à 21:30:54,8. Sa source se connecte à 21:30:54,2 avec le retard de 2 s du routeur : les auditeurs ont réentendu le sweeper et le début du titre, environ 6 s d'après les journaux (le recul mesuré à l'écoute, ~27 s, n'apparaît pas dans les journaux : tampons en aval, non expliqués ici). Un arrêt plus long aurait fait réentendre tout ce que le secours avait joué.

**Cause.** `AutomationEngine.Resume` projetait la suite depuis maintenant : la ligne interrompue terminée, plus rien n'est à l'antenne et `Backtiming.Compute(list, now, …)` fait partir le premier élément en attente maintenant, à son début. C'est la règle du complément ADR-0008 du 2026-10-03 (« la suite part à son début »), juste quand personne n'entend rien pendant l'arrêt, fausse depuis que le secours continue la playlist. Côté secours, la même règle (3 s, `RestartResumeMinimum`) le faisait en plus passer au suivant **avant** la fin du titre : une avance que le serveur de retour ne pouvait pas connaître. Le même titre n'avait pas ce défaut (position = cue-in + maintenant − ancre, l'horloge), ni une heure fixe tombée pendant l'arrêt (la suite est projetée depuis elle).

**Décision : une seule chronologie, déduite de ce que la base contenait à l'arrêt, des deux côtés.** Le serveur ne parle pas au secours et le secours n'écrit rien : ce qu'il a diffusé se **calcule**, il suit la playlist de l'instantané avec le même moteur. La chronologie : la ligne à l'antenne jusqu'à son segue (ancre + temps d'antenne), puis la suite enchaînée selon `AirTime`, heures fixes comprises.
- **Serveur** (`ResumeAfterRestart(…, scheduleContinued: true)`) : si la ligne interrompue ne reprend pas, la suite est projetée **depuis son segue**, pas depuis maintenant. Ce qui y est passé avant maintenant est noté « passé pendant l'arrêt (flux de secours) », sans départ ni as-run ; la ligne en cours reprend à sa position, avec le fondu court de la reprise (300 ms). Une ligne à laquelle il resterait moins de 3 s passe aussi (même règle que la ligne interrompue) : la suivante part en avance d'autant, jamais en retard. Avant une heure fixe tombée pendant l'arrêt, ce qui est **parti** avant elle (coupé par elle au besoin) est passé et non « sauté » par elle : une insertion à la main jouée par le secours n'est pas rejouée après le top (la règle des restes la gardait pour après) ; ce qui partait après elle suit la règle des restes, comme sur le secours au top. Comme sur le secours, des extraits à venir (il n'a pas de rendu) et un fichier absent ne prennent aucun temps dans la projection (« pas diffusé »). Une ligne Commande n'est jamais la ligne reprise : son heure, ou son tour (le départ de la ligne qui la suit), est passé pendant l'arrêt → passée, non exécutée (le secours n'exécute rien, pas de rejeu tardif) ; à venir → en attente, à son heure si elle en porte une (pas au départ de la ligne reprise), sinon au départ de la ligne qui la suit.
- **Quand** : au démarrage de la station (`StationHost` → `SecoursWatch.HeldTheAirAsync` → `StationPlayoutOptions.SecoursCovers`), la station est dans `RADIO_SECOURS_STATIONS`, a la sortie locale qui alimente le secours (règle de `SecoursReadiness`), **et le secours tourne** : une source tient `/<code>-secours` sur l'Icecast local (son encodeur permanent, du silence en veille). Le montage est caché, absent de `status-json.xsl` : une requête d'auditeur (`SecoursProbe`, 200 = une source, 1,5 s au plus, le flux n'est pas lu). Et aucun studio ne tenait le verrou à l'arrêt (le secours se tait alors) ; un verrou encore au nom d'un autre serveur compte comme l'antenne du serveur : c'est le cas d'`instanceId: pod` après un arrêt brutal. Dans le doute (base illisible, Icecast muet ou éteint, pas de source sur le montage de secours : pod arrêté ou en échec, station réactivée qu'il n'a pas encore reprise), la règle d'avant reste : personne n'a rien entendu, la suite part à son début.
- **Secours** : même projection (`scheduleContinued: true`), et il ne prend plus d'avance sur la fin de la ligne : sous **1 s** seulement (`SecoursOptions.RestartResumeMinimum`, 3 s avant) il passe au suivant ; entre 1 et 3 s, il joue la fin du titre et la suite part à son segue, là où le serveur de retour la cherchera. Le serveur garde 3 s : sans secours, relancer une fin de titre après un silence n'apporte rien.
- **Ce qui reste réentendu** : le retard commun du routeur (2 s, ADR-0041). Les auditeurs passent sur le serveur à son premier son, qui a 2 s de retard sur son moteur : ~2 s, comme sur le même titre (complément du 2026-11-05). Face à un secours d'avant ce complément, s'y ajoute l'avance qu'il a prise quand il restait moins de 3 s au titre (1,4 s le 08/11, 3 s au plus).

**Traces.** Le secours n'écrit toujours rien. Une ligne passée pendant l'arrêt n'a pas d'as-run : le serveur ne sait pas qu'elle a été diffusée (pod du secours arrêté, sortie locale tombée, base figée), et déclarer des droits sur une supposition serait pire qu'un oubli connu. Elle se lit dans sa note (purgée avec la playlist) et, durablement, dans **un incident par ligne**, écrit en base par le serveur, avec son type et son heure prévue : « Passé pendant l'arrêt (flux de secours) : publicité « Annonceur – Spot 30 s », prévu à 21:30:49 » (une pub passée sur le secours n'a pas d'as-run, donc pas de preuve de passage : l'exploitant la retrouve là) ; l'incident de reprise résume : « Reprise d'antenne sur « au commencement » à +00:02 (passé pendant l'arrêt : « Sweeper court J ») ». La ligne rejointe en cours de route a **une** ligne d'as-run, la part diffusée par le serveur, note « repris à 0:02 après redémarrage (début pendant l'arrêt) » (même règle que le trou d'une ligne reprise) ; la ligne interrompue garde la sienne (« interrompu (redémarrage) : fini pendant l'arrêt »). Un second redémarrage pendant une ligne rejointe ne compte pas non plus son début joué par le secours : la durée d'as-run d'une ligne reprise ou interrompue part du départ réel de ce serveur, pas de l'ancre. Aucun titre ne compte deux fois pour les relevés ni pour la rotation (`PlayCount`, `LastPlayedAt` suivent l'as-run) ; avant non plus, mais le titre rejoué passait deux fois à l'antenne. Ce que le secours a joué entièrement ne compte pas (inchangé).

**Écartés.**
- **Demander au secours ce qu'il joue** (API, ligne en base, métadonnées d'Icecast) : il n'a aucune entrée réseau et n'écrit jamais, son image peut être plus ancienne ; Icecast ne publie ni le montage caché ni une position. La base suffit à le calculer.
- **Un secours qui tient autre chose pendant un arrêt court** (boucle, habillage) : un tapis à la place de la musique, et au-delà de quelques secondes il faut bien reprendre la playlist ; c'est la reprise qui doit suivre.
- **Rendre la main à une frontière sûre** (fin de titre du secours) : `fallback-override` ramène les auditeurs dès que la source se connecte ; retenir la connexion du serveur jusque-là suppose de savoir ce que joue le secours.
- **Estimer l'instant de la prise de relais** (arrêt + détection) pour reproduire l'avance d'un ancien secours : dépend de ses réglages, ±0,3 s au mieux, faux pour un arrêt brutal. Lui retirer cette avance est plus simple et exact.
- **Projeter depuis le segue aussi sans secours** : on perdrait le début d'un titre que personne n'a entendu.
- **Écrire l'as-run des lignes passées** : voir Traces.

**Compatibilité et mise en service.** Contrat inchangé (1.26), aucune migration, chart inchangé (`RADIO_SECOURS_STATIONS` est déjà dans la ConfigMap du serveur quand `secours.enabled`). Le correctif touche **le serveur et le secours** (moteur partagé, `SecoursPlayout`).

| Serveur | Secours | Titre fini pendant l'arrêt, au retour du serveur |
|---|---|---|
| avant | avant | la suite repart de son début : réentendue (l'incident) |
| corrigé | avant (`f0e3f83`) | le serveur rejoint la suite ; + l'avance de l'ancien secours si le titre avait moins de 3 s à la perte |
| avant | corrigé | la suite repart de son début (l'incident) ; le secours joue la fin du titre au lieu de passer au suivant |
| corrigé | corrigé | le serveur rejoint la suite ; ~2 s réentendues (retard du routeur) |

Ordre : `image.tag` d'abord (l'essentiel du correctif, sans risque face à l'ancien secours), puis `secours.image.tag` seul, à un moment calme (sa relance coupe un instant les relais). Jamais les deux dans le même `helm upgrade`. L'ordre inverse ne casse rien non plus.

**Limites.** Un fichier **présent mais illisible** : le secours le saute à l'ouverture, en un instant, la projection lui donne sa durée ; le serveur revient en retard d'autant (jusqu'à la durée de la ligne), ou sur elle (ouverture en échec, la suivante à son début). Imprévisible sans l'ouvrir. Un trou avant une heure fixe reste un silence sur le secours (pas de bouche-trou), sans effet sur la projection. Un arrêt plus long que les heures chargées dans la playlist : le serveur reprend sur ce qu'il a, comme avant (le secours a pu ajouter des heures du log). Une ligne terminée à l'arrêt sans que la suivante soit partie (segue manqué) n'est pas une ligne interrompue : la suite repart de maintenant. Le montage de secours tenu **au redémarrage** ne prouve pas qu'il l'était **pendant** l'arrêt (pod relancé entre-temps, nœud tombé avec le serveur puis revenu) : rare, et alors le début de la ligne en cours est perdu, comme le trou d'un même titre. Une ligne reprise deux fois (deux redémarrages) compte dans l'as-run le premier arrêt, que rien ne garde (inchangé, même titre compris). Avec `instanceId: pod` après un arrêt brutal, le serveur attend la fin du bail de l'ancien pod (10 s, les auditeurs restent sur le secours) et la ligne interrompue n'a pas d'as-run serveur (règle de la veille chaude, inchangée).

**Tests.** `tests/Radio.Tests/Automation/RestartResumeTests.cs` : titre fini pendant l'arrêt avec secours (la suite rejointe, sweeper « passé », as-run de la ligne rejointe), sans secours (inchangé : la suite à son début), arrêt long (trois lignes passées), fin de moins de 3 s passée, cas habituel (même titre, inchangé), heure fixe pendant l'arrêt avec et sans secours, insertion à la main jouée avant une heure fixe, **ancien secours** (moteur d'avant, 3 s, sans suite continuée) face au serveur corrigé : jamais le sweeper, au plus l'avance prise. `tests/Radio.Server.Tests/Secours/SecoursPlayoutTests.cs` : l'incident rejoué, vrai `SecoursPlayout` puis vrai `StationPlayoutService` sur la même base (même ligne, même position à 0,75 s près) ; fin de 1 à 3 s jouée par le secours puis la suite à son segue ; moins d'1 s, la suite. `tests/Radio.Server.Tests/RestartResumeServerTests.cs` : service, journal différé, SQLite (note, incident, as-run de la ligne rejointe, aucun as-run du sweeper), veille chaude d'un studio (pas de suite continuée). `SecoursCoverageTests` : couverte et alimentée, hors liste, sortie désactivée. Avant le correctif, les tests de la suite rejointe et l'incident rejoué échouaient sur « Sweeper court J » au lieu du titre suivant.

**Relecture du 2026-11-08.** Une relecture indépendante, avec un vrai moteur de secours en temps réel face au serveur, n'a pas vu d'écart sur les cas courants (lignes courtes en série, heure souple, top pendant l'arrêt), et a trouvé ce qui est corrigé plus haut : une commande pouvait devenir la ligne reprise (commande à heure fixe exécutée tout de suite puis titre suivant repris à son début ; commande après une fin passée chargée comme un fichier, « Fichier illisible », jamais exécutée) ; extraits à venir et fichiers absents comptés à leur durée au-delà des lignes préchargées (3,84 s de retard mesurés pour une ligne de 4 s) ; insertion à la main partie avant un top et rejouée après lui ; activation sur la seule configuration (pod de secours arrêté, base illisible « tenue pour couverte ») ; `instanceId: pod` ; pub sans trace durable ; second redémarrage. Tests ajoutés (`RestartResumeTests`, `RestartResumeServerTests`, `SecoursCoverageTests` avec un faux Icecast), chacun en échec avant sa correction. Le fichier présent mais illisible reste en limite.

**Non joué** : Kubernetes, vrai Icecast, vrai Stereo Tool, l'écoute de la sortie relayée. À observer au prochain déploiement qui tombe en fin de titre.

## Complément du 2026-11-17 — heure libre

Le secours suit la règle de l'heure libre (complément ADR-0011 du 2026-11-17, décision 2) : il lit les heures libres récentes ou à venir avec les heures du
log (`SecoursPlan.FreeHours`, une requête de plus toutes les 30 s), et sa playlist (`SecoursPlaylist`) cale l'heure qui suit une heure libre débordante sur
la fin projetée de celle-ci, comme le chargeur du serveur, à la prise d'antenne puis pour chaque heure ajoutée pendant la coupure. Rien ne coupe une heure
libre au top ; une heure déjà calée par le serveur reste comme elle est. Toujours rien d'écrit en base, aucune action exécutée. Sans heure libre, la playlist
du secours est exactement celle d'avant. Déploiement : serveur d'abord, puis l'image du secours (`secours.image.tag`) ; un secours plus ancien garde
l'ancienne règle (l'heure suivante pas encore chargée part à son top).
