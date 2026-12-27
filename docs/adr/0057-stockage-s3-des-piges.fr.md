# ADR-0057 — Stockage S3 des piges : envoi à côté de l'antenne, copie vérifiée avant toute suppression, écoute relayée par le serveur

[English](0057-stockage-s3-des-piges.md) · **Français**

**Date** : 2026-11-06 · **Statut** : accepté · **Contrat** : inchangé (le poste ne voit rien de différent)

## Contexte

Les piges (un MP3 par heure et par station, 30 jours par défaut, minimum légal en France) remplissent le volume du serveur : 41 Go par station à 128 kb/s pour un volume déclaré de 50 Go. `AudioLogger` s'arrête sous 2 Go libres : un disque plein arrête donc la pige, ce qui serait une faute légale. La demande : pouvoir configurer un stockage S3 depuis l'administration, sans fournisseur imposé.

Trois risques commandent tout le reste :

- **L'antenne ne doit jamais dépendre d'un service distant.** Ni le fil audio, ni la pompe du logger, ni sa rotation.
- **Un fichier effacé trop tôt ne se rattrape pas.** Une copie douteuse doit laisser le fichier local en place, et une purge distante ne doit jamais effacer plus jeune que la rétention, ni sortir de ce qui lui appartient.
- **Une panne silencieuse est une perte différée** : S3 coupé plusieurs jours, personne ne le voit, le disque se remplit, la pige s'arrête.

## Décisions

### À côté de l'antenne : `AudioLogger` n'a pas changé d'une ligne

`AircheckArchiveService` (`Radio.Server.Core/Airchecks`) est une tâche de fond par processus, créée seulement par `radio-server run` et reliée aux stations par un `IStationRuntimeObserver`, comme l'export Prometheus et les alertes. Elle **regarde les dossiers** du logger, elle ne lui parle pas : pas d'événement à la rotation, pas de file, aucun appel depuis la pompe. Un S3 lent, muet ou coupé ne peut donc rien faire au logger ; un test le vérifie avec un vrai logger, FFmpeg et rotation chaque seconde, devant un S3 qui ne répond plus.

Le balayage est calé sur les multiples de 5 minutes plus 30 s : l'un d'eux tombe juste après chaque heure ronde, dans tous les fuseaux (tous les décalages sont des multiples de 15 minutes). Le fichier de l'heure part donc moins d'une minute après sa fermeture, sans lien avec le logger. Hors de ces passages, le service ne fait qu'une lecture de réglages toutes les 30 s.

Un fichier n'est pris que s'il est fermé : ni `CurrentFile` du logger, ni le fichier de l'heure locale en cours (même sans état du logger), ni un fichier qui a bougé depuis moins de 20 s. Lecture avec `FileShare.ReadWrite | Delete` : la purge du logger n'est jamais gênée.

**Un envoi à la fois dans tout le processus, le plus ancien d'abord, chaque station son tour**, à débit plafonné (16 Mb/s par défaut, réglable : les flux d'antenne passent par le même lien montant). Le rattrapage de 41 Go à ce débit prend environ 6 h. Sobriété (ADR-0054) : rien ne tourne si rien n'est configuré, et le SDK n'est même pas chargé.

### La copie est vérifiée, le doute garde le fichier

Après l'envoi, HEAD : même taille, et empreinte. Pour l'empreinte :

1. L'**ETag** est le MD5 du fichier (envoi entier), ou le MD5 des MD5 de parties suivi de `-N` (envoi en parties) : prouvé sans rien télécharger, cas courant.
2. Sinon l'ETag ne prouve rien, ni dans un sens ni dans l'autre (chiffrement côté service, autre convention) : **on relit l'objet** et on compare son SHA-256 à celui du fichier local. Le coût est un téléchargement, mais cette preuve ne dépend d'aucune convention du fournisseur. Écarté : se fier au seul ETag (bloquerait à jamais sur certains services) ou tout relire toujours (double la bande passante et, chez certains fournisseurs, la facture).

Chaque partie part aussi avec son `Content-MD5` : le service refuse un corps abîmé en route.

La suppression locale exige en plus : conservation passée (comptée **depuis la vérification**, 48 h par défaut), fichier local inchangé depuis la vérification (taille, date), et un **dernier HEAD juste avant** qui retrouve l'objet tel qu'il a été vérifié. Objet disparu ou remplacé : le fichier repart au lieu de s'effacer. Service injoignable : on garde. Une copie plus longue que le fichier local n'est jamais écrasée (fichier tronqué, clé réutilisée). Aucun effacement anticipé sous pression de disque : le comportement existant sous 2 Go reste le dernier recours, un disque qui baisse avec des fichiers en attente se signale.

### Ce qu'on retient : une table, et le bucket fait foi

Table `AircheckArchive` (migration sur MariaDB, `CREATE TABLE IF NOT EXISTS` sur une base SQLite existante, ADR-0007) : station, journée, heure, taille, ETag, SHA-256, date du fichier local, vérifiée le, effacée localement le, absente depuis. Sans elle, chaque redémarrage reliserait et réhacherait 41 Go. Elle garde aussi ce qu'il faut pour dire « N heures restent là-bas » quand la configuration a été retirée.

Le bucket fait foi pour ce qui existe : un inventaire (toutes les 6 h, 1 min après le démarrage ou un changement d'emplacement) ajoute ce que la base ignore (sans le considérer vérifié), et marque ce qui n'est plus là (`MissingSinceUtc`) : l'heure n'est plus proposée, la ligne reste, l'heure revient si l'objet revient. Changer de bucket se passe donc sans rien perdre : ce qui est encore sur le disque repart vers le nouvel emplacement, le reste redevient visible si on revient en arrière. Une base coupée n'efface rien : ce qui ne peut pas être noté n'est pas réputé vérifié.

### Purge distante : la même règle, plus étroite

Même calcul que `AudioLogger.Purge` : `jour < aujourd'hui(fuseau de la station) - RetentionDays`, valeur lue à chaud sur le logger. Seules les clés de la forme **exacte** `<préfixe>/<STATION>/<aaaa-MM-jj>/<HH>.<ext>` sont reconnues (`AircheckS3Settings.TryParseKey`, testée sur les voisines : `.bak`, sous-dossier, heure 24, date impossible, station au nom proche, autre préfixe). Le reste n'existe pas pour elle. Un échec ne change rien, se dit une fois, et se réessaie sous 30 minutes. Les envois en parties abandonnés depuis plus de 24 h sont rendus au service. On ne s'appuie pas sur une règle d'expiration du fournisseur : elle n'est pas portable, et elle ignorerait une rétention changée dans l'administration.

**Désactiver n'efface rien** : ni envoi, ni suppression locale, ni purge distante ; les heures restent listées et lisibles tant que le bucket est configuré. Si la configuration est retirée, elles ne sont plus accessibles et la page le dit, avec leur nombre.

### Écoute : le serveur relaie, le poste ne voit rien

`AircheckCatalog.RemoteHours` donne au catalogue, en mémoire (aucun appel réseau pour lister), les heures connues du bucket et leur **taille exacte**. Le local l'emporte. Le seuil `PlausibleHourBytes` s'applique à cette taille, et la durée n'a pas à être recalculée : le poste la lit dans le fichier qu'il reçoit ; son cache compare la taille, juste elle aussi.

`GET S/airchecks/{date}/{heure}` : sans fichier local, un HEAD (503 clair si le service ne répond pas, 404 si l'objet a disparu), puis `Results.Stream` sur `S3RangeReadStream`, un flux à longueur connue et déplaçable qui ouvre son GET à la demande à la position courante. Les plages HTTP passent ainsi par **le même code qu'un fichier local** (206, 416, plages ouvertes et suffixes, `Content-Disposition`). Rien n'est gardé en mémoire, aucune adresse signée ne sort : le poste, souvent sur VPN, ne parle jamais au bucket. Écarté : les adresses présignées (fuite de l'adresse du bucket, le poste devrait le joindre) et le retour d'un 302.

Le SDK lit toujours par plage, même depuis le début : sans plage, il compare l'ETag au MD5 du corps en fin de lecture et lève une erreur sur un ETag qui n'est pas une empreinte.

### Une panne se voit

- **Retard significatif** : des fichiers attendent depuis plus de 2 h sans qu'aucun envoi n'ait abouti entre-temps (un rattrapage qui avance n'est pas une panne), ou un même fichier échoue depuis 2 h pendant que les autres passent.
- **Incident** du logger (genre `logger`) au début et à la fin de l'épisode, pas plus. **Événement d'alerte** `piges-envoi` (Attention, reçu par les webhooks existants qui ne l'ont pas refusé), avec trois sujets : retard, disque bas (moins de 5 Go libres avec des fichiers en attente), heures disparues du bucket. **Export Prometheus** : `radio_aircheck_s3_*` et `radio_aircheck_local_free_bytes`, étiquette `station` seule, séries présentes seulement quand l'envoi est actif ; règle `RadioAircheckS3Late`.
- **Journal** : une ligne par cause, une ligne au retour. Les essais s'espacent (1, 2, 5, 10, 15 min). Une cause bloquante (service coupé, clé refusée, bucket absent) arrête le tour ; une cause propre à un fichier ne bloque pas les autres.
- Ce n'est **pas** un contrôle de santé : `Degraded` remonterait aux sondes, au poste et au watchdog pour une panne qui ne touche pas l'antenne.

### Réglages et clé secrète

Une seule ligne `airchecks.s3` dans `ServerSettings`, en JSON : un autre processus ne lit jamais une moitié de réglage. Pris à chaud : relus tout de suite dans ce processus (un envoi en cours s'interrompt et reprendra), sous 30 s dans les autres. Page réservée à l'administrateur de tout le serveur (`PolicyServerAdmin`) : le bucket couvre toutes les stations. Modèle des webhooks d'alerte (ADR-0053) pour tout ce qui entoure le secret : écriture seule, champ vide = inchangée, jamais réaffichée, jamais recopiée dans un message, un journal ou l'audit, ni valeur du chart. Le message d'une erreur du service n'est jamais repris : il est écrit ici à partir du code d'erreur, seul ce qui a la forme d'un code passe.

**Chiffrée au repos, ce qui s'écarte d'ADR-0041, 0044 et 0053.** Le dépôt ne chiffrait aucun secret en base, et l'a écrit : « la clé serait dans la même base ». C'est juste, et c'est pourquoi `ServerSecretBox` (AES-256-GCM, `Radio.Server.Core/Security`) prend sa clé **hors de la base** : `RADIO_SECRETS_KEY`, sinon un fichier `secrets.key` tiré au sort au premier besoin dans `RADIO_TLS_DIR`, à côté de la clé privée TLS, droits 600. Un vidage de la base seule ne donne donc pas la clé secrète. Sans clé disponible, rien n'est écrit en clair : l'enregistrement est refusé et la page l'explique. Une clé qui ne déchiffre plus (volume perdu, autre `RADIO_SECRETS_KEY`) se dit et se règle en saisissant à nouveau ; rien ne part et rien n'est effacé en attendant. Plusieurs processus sur une même base (un pod par station) doivent partager `RADIO_SECRETS_KEY`.

`--no-aircheck-s3` ou `RADIO_AIRCHECK_S3=off` coupent le service pour un lancement : indispensable sur une copie de la base, qui sinon enverrait dans le bucket de production, et y purgerait.

Validation de l'adresse : http ou https, sans identifiants, chemin ni paramètre ; aucune redirection suivie. L'adresse étant libre par nature (aucun fournisseur en dur), un administrateur du serveur peut faire émettre des requêtes vers une adresse interne : c'est assumé, le droit est celui de tout le serveur et rien de la réponse n'est recopié.

### AWSSDK.S3 plutôt qu'un petit client SigV4

Un client maison ferait moins de code d'appel qu'on pourrait le croire, mais il aurait fallu écrire signature, XML, pagination et reprises, **sans pouvoir l'essayer sur un vrai service dans ce projet**. Le SDK est éprouvé contre AWS et, de fait, contre les services compatibles ; nos tests attaquent un faux service avec le vrai SDK, donc le vrai format réseau. Il pèse 2,3 Mo (Apache-2.0), n'est chargé que si le stockage est configuré, et le serveur n'est pas en Native AOT.

Réglages imposés par la compatibilité : `RequestChecksumCalculation` et `ResponseChecksumValidation` à `WHEN_REQUIRED` (sinon CRC32 et `aws-chunked` que plusieurs services refusent), `UseChunkEncoding = false`, `DisablePayloadSigning` sur https (pas de seconde lecture du fichier pour le signer, l'intégrité passe par `Content-MD5` et TLS), `AllowAutoRedirect = false`. Adresse, région et style de chemin viennent des réglages. Envoi en parties à partir de 64 Mo, parties de 16 Mo : une heure à 128 kb/s (57 Mo) part d'un coup, à 320 kb/s (144 Mo) par morceaux.

## Conséquences

- Disque : pour une station à 128 kb/s, 48 h de conservation font environ 2,8 Go au lieu de 41 Go, plus ce que la panne éventuelle du service accumule. Garder de quoi tenir plusieurs jours de panne.
- Bande passante : environ 16 ko/s en moyenne par station, plus la lecture des piges déjà parties, qui passe deux fois par le serveur (bucket, puis poste). Le service facture généralement stockage et sortie.
- Une écoute d'une heure seulement distante dépend du service : 503 clair s'il est coupé.
- L'état affiché vient du processus qui sert la page, comme les alertes (ADR-0053) : avec un pod par station, chacun ne connaît que la sienne.
- Pas de nouveau contrat : mêmes points d'entrée, mêmes champs. `SizeBytes`, `UsedBytes` et `FreeBytes` gardent leur sens ; `UsedBytes` et `FilesKept` comptent le disque.

## Limites connues

- **Jamais essayé sur un vrai service S3** : tout passe par un faux service en mémoire (Kestrel local), http et https. Le bouton « Tester » est le premier essai réel, à faire sur chaque fournisseur.
- Le fichier de l'heure où le logger est suspendu pour disque plein reste « en cours » pour lui (`CurrentFile`) et ne part qu'à sa reprise : perte de place d'une heure au plus, et le bon côté de l'erreur.
- Deux serveurs sur le même bucket, le même préfixe et le même code de station s'écraseraient et se purgeraient l'un l'autre : un préfixe par serveur (écrit sur la page).

## Hors périmètre

- Écran de restauration des piges depuis le bucket : inutile tant qu'elles se lisent à travers le serveur.
- Autres destinations que S3 (SFTP, disque réseau) : `S3ObjectStore` est le seul à connaître le protocole.
- Panneau dans le tableau de bord Grafana : les métriques et la règle existent, le tableau suivra le besoin.
