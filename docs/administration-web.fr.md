# Administration web du serveur

[English](administration-web.md) · **Français**

Le serveur d'antenne sert lui-même son administration, à l'adresse de l'API suivie de `/admin` : c'est ce qu'ouvre l'entrée
« Administration » du poste. Mêmes identifiants que le poste. Décision et détails techniques : [ADR-0044](adr/0044-administration-web.fr.md).

## Adresse

| Installation | Adresse |
|---|---|
| Kubernetes, ingress des postes (`ingress.enabled`) | `https://radio.example.org/admin` |
| Kubernetes, hôte d'administration (`adminIngress`) | `https://admin.radio.example.org/admin` |
| Docker Compose ou serveur nu (HTTPS auto-signé d'ADR-0039) | `https://<machine>:8443/admin` (accepter le certificat, ou comparer l'empreinte : `radio-server tls fingerprint`) |
| Essai sur la machine du serveur | `http://127.0.0.1:8080/admin` |

L'administration exige une **connexion chiffrée** : en HTTP en clair depuis le réseau, elle affiche « Connexion chiffrée requise » et le
lien https. Derrière un ingress ou un mandataire qui chiffre, il doit être déclaré dans `RADIO_TRUSTED_PROXIES` (le chart le fait quand
la NetworkPolicy est active).

## Connexion et session

- Identifiant et mot de passe du poste. Cinq échecs pour un même compte depuis une même adresse (ou vingt depuis une adresse) bloquent
  les essais 15 minutes, pour le poste comme pour le web.
- **Code par téléphone** ([ADR-0056](adr/0056-double-authentification.fr.md), `RADIO_TOTP`, actif par défaut) : après le mot de passe, le code à 6 chiffres d'une appli du téléphone, ou un code de secours.
  Mêmes règles pour le poste. Les essais de code comptent avec ceux du mot de passe. La session ne s'ouvre qu'une fois le code accepté.
- **Première connexion** d'un compte, y compris un compte qui existait déjà : le mot de passe accepté, la page explique pas à pas comment relier une appli (QR code, ou clé à recopier), demande un
  premier code, puis montre dix codes de secours, **une seule fois**. Aucun accès avant ce premier code.
- **Téléphone perdu** : un code de secours ; ou un compte qui a le droit « Réinitialiser l'accès », page du compte, « Réinitialiser le téléphone » (audité, le compte en reliera un autre à sa prochaine connexion) ; ou, si plus personne
  ne peut entrer, sur le serveur, `radio-server user totp-reset <compte>`. Aucune session n'est coupée : un poste à l'antenne continue. Si le téléphone a été volé, changez aussi le mot de passe.
- **Mon compte** montre les codes de secours restants et en génère de nouveaux, sur présentation d'un code de l'appli ; les anciens ne valent alors plus rien.
- **Clé de chiffrement perdue ou changée** (`RADIO_SECRETS_KEY`, ou le fichier `secrets.key` de `RADIO_TLS_DIR`) : plus aucun code n'est accepté, la page le dit. Les codes de secours passent encore. Chaque compte se
  réinitialise, comme pour un téléphone perdu, et relie de nouveau son téléphone. Sans aucune clé utilisable, personne ne peut relier de téléphone, et le journal le dit dès le démarrage.
- **Issue de secours** : `RADIO_TOTP=off` (chart : `api.totp.enabled: false`) repasse tout le serveur au mot de passe seul, sans rien perdre des téléphones reliés. Les pages des comptes ne montrent plus alors ni la colonne ni les encarts « Code par téléphone » ; tout revient en rallumant l'exigence.
- La session dure tant qu'elle sert : fermée après **2 h d'inactivité**, et au plus **12 h** après la connexion. « Se déconnecter » : l'icône
  en haut à droite.
- Désactiver un compte, le supprimer ou changer son mot de passe ferme ses sessions web ; changer ses droits s'applique à la page suivante. Les postes gardent leur jeton
  jusqu'à sa fin (12 h au plus), mais un droit retiré s'y applique en moins d'une minute, sans les fermer ; un poste qui tient l'antenne n'est jamais coupé ([ADR-0059](adr/0059-droits-par-compte.fr.md)).

## Se repérer

- **Les touches du haut**, une par station que votre compte peut voir : lampe, code, état écrit (ON AIR, AU STUDIO, EN ERREUR, EN ATTENTE,
  DÉSACTIVÉE, AILLEURS…), triangle s'il y a quelque chose à regarder. La touche allumée est la station de la page. Elle change la station de
  la page ouverte ; depuis une page de tout le serveur (Stations, Comptes, Alertes, Journal d'audit…), elle ouvre sa fiche au tableau de bord. Le menu
  garde la station choisie d'un écran à l'autre.
- **Clair ou sombre** : les trois boutons en haut à droite (système, toujours clair, toujours sombre). Le choix est retenu par ce navigateur,
  un an, sans lien avec le compte. La page se recharge : terminez d'abord une saisie en cours.
- **Sur un téléphone** : le menu s'ouvre par le bouton en haut à gauche, la touche de la station choisie passe en premier, les tableaux
  deviennent des fiches. Rien n'est réservé au bureau.

## Qui voit quoi

Il n'y a pas de rôle : chaque compte a ses droits, par catégorie de fonctions, droit par droit, pour toutes les stations ou station par station ([ADR-0059](adr/0059-droits-par-compte.fr.md)). Le menu ne montre que ce que le compte peut ouvrir ; une station où il n'a aucun droit n'apparaît nulle part.

| Écran | Droit qui l'ouvre |
|---|---|
| Tableau de bord, Mon compte (changer son mot de passe, nouveaux codes de secours), Télécharger le poste | tout compte connecté |
| Programmation : Voice tracks (lecture seule) | `voix.voir` |
| Médiathèque | `mediatheque.sources` (racines, scan), `mediatheque.classer` (catégories) |
| Piges | `piges.regler` |
| Diffusion | `diffusion.sorties` |
| Stereo Tool | `traitement.regler` (presets, interface), `traitement.bypass`, `traitement.licence` |
| Stations | `stations.voir` ; `stations.modifier`, `stations.activer` par station ; `stations.creer`, `stations.supprimer` |
| Comptes | `comptes.voir` ; `comptes.creer`, `comptes.modifier`, `comptes.droits`, `comptes.securite`, `comptes.supprimer` |
| Journal d'audit | `serveur.journal` |
| Alertes, Stockage S3 des piges, Postes | `serveur.alertes`, `serveur.stockage`, `serveur.postes` |

Une page sans droit renvoie vers une page qui dit quel droit manque. Un formulaire demande son propre droit, même page ouverte. Un compte **super administrateur** a tout, partout.

## Régler les droits d'un compte

Page **Comptes**, ouvrir un compte.

- **Ce que ce compte peut faire** : le résumé en français de ses droits réels, refus déjà appliqués. C'est ce qu'il faut relire après un changement.
- **Toutes les stations**, puis un bloc par station pour les **exceptions**. Dans chaque bloc, chaque catégorie (Antenne, Médiathèque, Programmation, Piges…) a un choix rapide : **Aucun**, **Tout** ou **Personnalisé**, qui déplie le détail droit par droit : **Autoriser**, **Refuser** ou **Hériter**.
- **Refusé par défaut.** Un refus l'emporte toujours, y compris sur une autorisation donnée pour toutes les stations. « Hériter » ne décide rien ici ; sur une station, c'est ce qui vaut pour toutes les stations. Pour limiter un compte à une station : laisser « Aucun » dans « Toutes les stations », et choisir dans le bloc de cette station.
- **Copier les droits d'un autre compte** remplace toutes les règles de celui-ci, sans le drapeau de super administrateur. La création d'un compte propose la même copie ; sans elle, un compte neuf n'a aucun droit.
- **On n'accorde que ce qu'on détient** : ce que vous ne détenez pas est grisé, et le serveur le refuse de toute façon. Retirer ou refuser reste possible. On ne change pas ses propres droits. Réinitialiser le mot de passe d'un compte plus large que le sien est refusé : ce serait prendre ses droits.
- **Super administrateur** : case visible par un super administrateur seulement, seul à pouvoir l'accorder, et à pouvoir modifier, réinitialiser ou supprimer un autre super administrateur. Il en reste toujours au moins un actif, y compris si deux personnes se le retirent en même temps. Le drapeau contourne tout, même un refus : pour limiter un compte, il faut le lui retirer.
- Chaque changement a sa ligne au **Journal d'audit** (`user.upsert`) : qui, avant, après ; jamais de mot de passe.
- **Quand ça s'applique** : dans ce processus, tout de suite ; d'un autre processus ou de la ligne de commande, en moins d'une minute, sans fermer les sessions. Un poste qui tient l'antenne n'est jamais coupé : ses commandes sont refusées, son son et sa session continuent.
- **Les comptes d'avant** ont reçu, à la mise à jour, exactement les droits de leur ancien rôle sur leurs stations ; un ancien administrateur sans restriction de station est devenu super administrateur.

## Écrans

- **Tableau de bord** : une phrase dit si tout va bien (« 2 stations demandent votre attention »), puis une ligne par station : état, mode,
  titre à l'antenne, reste, ce qui ne va pas. En dessous, la fiche de la station choisie (touche, ligne du tableau, ou `/admin?station=CODE` ; la
  première tenue ici par défaut) : état d'antenne, santé (horloge audio, base, sorties, logger de piges, Stereo Tool), sorties, alertes des
  48 dernières heures. Version du serveur, contrat d'API et stations à l'antenne en bas de page. Rafraîchi toutes les 30 secondes.
- **Stations** (ADR-0049) : pour chaque station, son état d'hébergement — À L'ANTENNE, DÉMARRAGE, ARRÊT EN COURS, ARRÊTÉE,
  EN ATTENTE (limite `RADIO_MAX_STATIONS` atteinte), EN ERREUR (démarrage en échec) — avec la raison et depuis quand, l'adresse publique de
  son flux, l'état de ses encodeurs quand elle tourne ici et ses cinq derniers incidents. Actions : créer (code fixe, par exemple `DEMO`,
  nom, fuseau `Europe/Paris` ; droit `stations.creer`), renommer, changer le fuseau, activer ou désactiver d'un clic, réessayer
  (station en erreur ou en attente), supprimer en tapant son code (droit `stations.supprimer` ; ses données quittent la base, ses
  fichiers restent sur le disque). En mode plusieurs stations (`run --all`, `station.mode: all`), une station créée ou activée démarre sur ce
  serveur en quelques secondes et une station désactivée s'arrête proprement ; le nouveau fuseau s'applique à son prochain démarrage. En mode
  une station, une station créée ici passe à l'antenne quand un serveur la tient (`radio-server run DEMO`, `RADIO_STATION`, ou `station.code`
  du chart). Après une action qui démarre ou arrête une station, un suivi en direct se recharge toutes les 3 secondes, sans aucun formulaire ; la page complète revient quand plus rien ne bouge. Hors de ce suivi, la page ne se recharge jamais seule : une saisie en cours ne se perd pas (« Actualiser », « Suivre en direct »).
- **Comptes** : créer (mot de passe initial à transmettre par un canal sûr), régler les droits (voir [Régler les droits d'un compte](#régler-les-droits-dun-compte)), désactiver,
  réinitialiser le mot de passe ou le téléphone, supprimer. La colonne « Code par téléphone » dit où en est chaque compte : RELIÉ, EN COURS (QR code ouvert, premier code pas encore saisi) ou PAS ENCORE. Le dernier super administrateur actif ne peut perdre son drapeau, ni être désactivé, ni supprimé.
- **Alertes** : les webhooks Discord qui reçoivent les pannes et les événements d'antenne : voir [Alertes Discord](#alertes-discord) ci-dessous.
- **Stockage S3 des piges** : envoyer les piges vers un service compatible S3 pour ne plus remplir le disque : voir [Stockage S3 des piges](#stockage-s3-des-piges) ci-dessous.
- **Diffusion** : les sorties Icecast ou SHOUTcast de chaque station, par exemple vers un hébergeur de flux : hôte, port, point de montage,
  identifiant et mot de passe source, codec et débit, signal traité ou brut, envoi des titres. « Tester la connexion » essaie 8 secondes avec
  les valeurs du formulaire, sans enregistrer. Une sortie enregistrée redémarre seule, sans toucher à l'antenne. « Relayée depuis le montage
  local » (flux de secours, [ADR-0051](adr/0051-flux-de-secours.fr.md)) : le serveur ne l'encode plus, le processus de secours y recopie le montage indiqué, sans réencoder ; le format doit
  être le même, et sans flux de secours en marche la sortie ne diffuse rien. Sur une station couverte par le flux de secours, la sortie vers `/<code en minuscules>` est marquée « ALIMENTE LE SECOURS » :
  la désactiver, la supprimer ou la déplacer demande de cocher une case qui dit la conséquence (plus de secours), et le tableau de bord affiche « Secours inactif » tant qu'elle n'est pas rétablie.
  Carte **Titrage** sous les sorties : format du titre (`{artist}`, `{title}`, `{station}`, `{kind}`, `{duration}`, `{started}`),
  natures d'éléments qui mettent à jour le titre (musique seule par défaut ; une commande ne change jamais le titre ; « Autre » pour les émissions et fichiers posés dans une heure libre),
  texte par défaut (vide : le code de la station) et comportement sur les éléments non cochés (garder le titre précédent ou afficher le texte par
  défaut). « Tout titrer » et « Musique seule » enregistrent tout de suite. Même réglage que `PUT S/nowplaying` et `radio-server nowplaying` :
  la carte se voit avec « Gérer les sorties » et enregistrer demande en plus « Modifier les encodeurs », garde les fichiers et le webhook, va au journal (`nowplaying.save`) et vaut dès le
  prochain élément (encodeurs rechargés quand ce serveur tient la station, relecture sous 60 s sinon ; le flux de secours relit le même réglage).
  Quand la station est à l'antenne ici, la carte montre le titre que les réglages enregistrés donnent à l'élément en cours.
- **Stereo Tool** : état du traitement, activation, bypass (son brut à l'antenne, Stereo Tool continue de tourner), licence, envoi d'un
  preset `.sts` (actif tout de suite), presets précédents, et **Ouvrir l'interface** de Stereo Tool dans un nouvel onglet, avec la même
  session.
- **Médiathèque** : catégories (création, nom, nature, couleur ; **Supprimer**, avec confirmation, seulement pour une catégorie vide et
  inutilisée : le bouton est grisé, avec la raison, tant que des éléments y sont rangés, fichiers manquants compris, qu'elle a des
  sous-catégories, qu'une horloge ou une séquence y tire, ou qu'une racine de scan la donne par défaut), racines de scan (dossiers de la médiathèque montée, par exemple `musique` sous `/srv/audio`), lancement d'un
  scan et son avancement, derniers passages. Lancer un scan ouvre son suivi en direct (rechargé toutes les 5 secondes, réglages masqués) ; la page des réglages, elle, ne se recharge jamais seule : une saisie en cours ne se perd pas.
- **Piges** : qualité (débit MP3) et rétention des enregistrements d'antenne, place occupée et libre ; appliqué à la prochaine heure ronde. La rétention vaut aussi pour le bucket, si le stockage S3 est actif ; son état y est rappelé.
- **Voice tracks** (groupe « Programmation », lecture seule, tout compte sur ses stations) : les voix prévues par les horloges (créneau
  « Voice track ») sur les 7 prochains jours, en heure de la station : combien restent à enregistrer (et leur durée prévue), combien sont
  enregistrées, la prochaine à enregistrer, les jours dont la programmation n'est pas encore générée ; par jour, les voix à enregistrer heure
  par heure ; la liste des emplacements vides avec ce qui les entoure (« après » le titre précédent, « avant » le suivant) et l'état de leur
  heure (déjà chargée ou commencée : trop tard). L'enregistrement se fait au poste, qui a un micro. Un emplacement encore vide quand son heure
  est chargée dans la playlist est retiré, jamais diffusé, et signalé dans les alertes du tableau de bord.
- **Journal d'audit** : toutes les actions sensibles (postes, API, administration web), avec filtres par période, compte, action, station
  et issue.

## Alertes Discord

[ADR-0053](adr/0053-alertes-discord.fr.md). Le serveur qui tient l'antenne prévient un salon Discord quand quelque chose ne va pas. **Une panne de Discord ne touche jamais l'antenne.**

1. Dans Discord : paramètres du salon, **Intégrations**, **Webhooks**, **Nouveau webhook**, **Copier l'URL du webhook**.
2. Dans l'administration : **Alertes**, **Ajouter un webhook**. Donnez un nom, collez l'adresse, puis choisissez :
   - les **stations** concernées (toutes, y compris celles créées plus tard, ou une liste) ;
   - les **événements** ;
   - la **gravité minimale** : Information, Attention ou Critique. Les événements moins graves ne sont pas envoyés, même cochés ;
   - le **délai de regroupement** (300 secondes par défaut, de 30 à 3 600).
3. **Envoyer un test** dit le résultat tout de suite, sans rien enregistrer. Ensuite, **Enregistrer** : le serveur qui tient l'antenne prend le webhook en compte aussitôt, ou sous 30 s s'il
   s'agit d'un autre processus.

On peut ajouter plusieurs webhooks : par exemple, les seuls événements critiques vers un salon technique, tout le reste vers un salon d'exploitation.

| Événement | Gravité | Fin annoncée |
|---|---|---|
| Silence à l'antenne (seulement quand le serveur tient l'antenne) | Critique | Retour du son, avec sa durée |
| Station en panne : ne démarre pas, attend une place libre, moteur audio figé | Critique | Station de nouveau à l'antenne |
| Sortie déconnectée | Critique | Sortie reconnectée |
| Station arrêtée : désactivée, supprimée, retirée de la liste du serveur | Attention | Station redémarrée |
| Stereo Tool hors traitement : panne ou bypass | Attention | Stereo Tool de nouveau actif |
| Piges interrompues | Attention | Piges rétablies |
| Piges en retard d'envoi sur S3 : plus de deux heures sans envoi, disque bas avec des fichiers en attente, heures disparues du bucket | Attention | Envoi des piges rétabli |
| Base de données injoignable | Attention | Base de données rétablie |
| Flux de secours sans source : la sortie locale d'une station couverte est désactivée ou absente | Attention | Flux de secours de nouveau prêt |
| Fichier illisible | Attention | — |
| Génération en échec | Attention | Génération de nouveau réussie |
| Peu d'heures planifiées d'avance (seuil de la station, `station set`) | Attention | Programmation de nouveau planifiée |
| Serveur démarré | Information | — |

Un événement ajouté à cette liste arrive d'office dans les webhooks déjà enregistrés, tant que sa case n'a pas été décochée (la gravité minimale s'applique toujours).

**Pas de rafale.** Pour une même station et un même événement, la première annonce part tout de suite, et au plus une autre par délai de regroupement : le reste est compté et résumé au message
suivant. Plusieurs sorties qui tombent ensemble font un seul message. Une coupure de quelques secondes n'envoie rien, sauf si elle se répète. La fin part dès que c'est stable (30 s).

**L'adresse est un secret** : quiconque la connaît écrit dans le salon. Elle n'est jamais réaffichée après enregistrement (forme masquée seulement), ni écrite au journal ou à l'audit. Pour la
changer, collez la nouvelle ; champ vide = inchangée. Si elle a fuité, supprimez le webhook côté Discord. Seules les adresses `https` de Discord sont acceptées.

La colonne **Dernier envoi** dit ce que ce processus a envoyé et, le cas échéant, son dernier échec (par exemple « webhook introuvable (404) »). Sur un webhook refusé par Discord, le serveur
n'insiste pas pendant 10 minutes. Les messages donnent la station, son heure locale, l'événement et le détail, et jamais de chemin de fichier ni d'adresse interne.

Pour un essai sur une copie de la base : `RADIO_ALERTS=off` (ou `run --no-alerts`), sinon cette copie écrira dans les salons de production.

## Stockage S3 des piges

[ADR-0057](adr/0057-stockage-s3-des-piges.fr.md). Les piges partent vers un service compatible S3 (AWS, Scaleway, OVH, Backblaze, MinIO…) au lieu de remplir le disque : 41 Go par station sur 30 jours à 128 kb/s. Le poste continue d'écouter et de télécharger par le serveur, qui relaie le flux : il ne parle jamais au bucket. **Un service lent ou coupé ne touche ni l'antenne, ni l'enregistrement.**

1. Chez le fournisseur : un bucket privé réservé à ces piges, et une clé limitée à ce bucket, avec les droits de lire, écrire, lister et effacer. Pas de règle d'expiration plus courte que la rétention : c'est le serveur qui efface.
2. Dans l'administration : **Stockage S3 des piges**. Remplissez, puis **Tester** : l'essai écrit, relit, liste et efface un petit objet sous `<préfixe>/.radio-test/`, et dit quelle étape échoue, sans rien enregistrer.
3. Cochez **Envoi actif**, **Enregistrer**. Aucun redémarrage : le serveur qui tient l'antenne le prend tout de suite s'il sert la page, sous 30 s sinon. Les piges déjà présentes partent à leur tour, à débit limité.

| Champ | Exemples | |
|---|---|---|
| Adresse du service | `https://s3.eu-west-3.amazonaws.com`, `https://s3.fr-par.scw.cloud`, `https://s3.gra.io.cloud.ovh.net`, `https://s3.eu-central-003.backblazeb2.com`, `http://minio.example.org:9000` | Sans le nom du bucket. http seulement sur un réseau privé. Le certificat doit être reconnu par le serveur. |
| Région | `eu-west-3`, `fr-par`, `gra` | Celle du bucket ; vide : `us-east-1`, accepté par les services qui n'en ont pas. |
| Bucket, préfixe | `radio-piges`, `piges` | Objets : `<préfixe>/<STATION>/<aaaa-MM-jj>/<HH>.mp3`. Un préfixe par serveur si plusieurs serveurs partagent un bucket. |
| Clé d'accès, clé secrète | | La clé secrète est chiffrée en base, jamais réaffichée, ni écrite au journal ou à l'audit ; champ vide = inchangée. |
| Style de chemin | | Coché : `service/bucket/objet` (MinIO, la plupart des services compatibles). Décoché : `bucket.service/objet` (AWS recommande ce style). |
| Conservation locale après envoi | `48` | Heures pendant lesquelles le fichier reste aussi sur le disque, une fois sa copie vérifiée. 0 : dès la vérification. |
| Débit maximal d'envoi | `16` | Mb/s, pour tout le processus. Gardez-le nettement sous votre débit montant : les flux d'antenne passent par le même lien. |

**Ce qui se passe.** Moins d'une minute après chaque heure ronde, le fichier fermé part (en plusieurs parties au-delà de 64 Mo). Un fichier n'est effacé du disque qu'une fois sa copie **vérifiée** (taille et empreinte), la conservation passée, et l'objet retrouvé tel quel juste avant. Au moindre doute, il reste. Le fichier de l'heure en cours n'est jamais touché.

**Rétention.** Celle de l'écran Piges vaut aussi pour le bucket : au-delà, le serveur efface les objets de la forme ci-dessus, jamais plus jeunes, jamais rien d'autre, même sous le préfixe.

**Une panne se voit** : le tableau **État** de la page (fichiers en attente, dernier envoi, espace libre, dernière erreur), un incident du logger et l'alerte `Piges en retard d'envoi sur S3` après deux heures sans envoi, ou si l'espace baisse sous 5 Go avec des fichiers en attente, et les métriques `radio_aircheck_s3_*`. Pendant ce temps, l'enregistrement continue sur le disque ; il s'arrête toujours sous 2 Go libres, en dernier recours.

**Désactiver n'efface rien** : plus d'envoi, plus de suppression, plus de purge distante, et les piges envoyées restent listées et lisibles. **Retirer la configuration** n'efface rien non plus, mais ce qui n'est plus que dans le bucket n'est plus accessible d'ici ; la page dit combien d'heures sont concernées. Changer de bucket : ce qui est encore sur le disque repart vers le nouveau, le reste réapparaît si on revient à l'ancien. La page dit combien d'heures manquent à l'inventaire.

**La clé de chiffrement** vient de `RADIO_SECRETS_KEY`, sinon du fichier `secrets.key` créé dans `RADIO_TLS_DIR` ; c'est aussi elle qui chiffre les téléphones reliés aux comptes. Plusieurs processus sur une même base doivent partager `RADIO_SECRETS_KEY`. Si elle change, la page le dit : ressaisissez la clé secrète. Rien n'est perdu entre-temps, tout attend sur le disque.

Pour un essai sur une copie de la base : `RADIO_AIRCHECK_S3=off` (ou `run --no-aircheck-s3`), sinon cette copie enverra dans le bucket de production, et y purgera.

## Secrets

Les mots de passe des sorties, la licence Stereo Tool, les mots de passe des comptes, la clé secrète du stockage S3, la clé d'une appli reliée et les codes de secours sont **en écriture seule** : jamais réaffichés.
Un champ « inchangé » laissé vide garde la valeur enregistrée. Le journal d'audit note qu'un mot de passe a changé, jamais sa valeur ; de
la licence, il ne garde que les quatre derniers caractères. La clé secrète S3 et le lien avec le téléphone de chaque compte sont en outre chiffrés en base, avec une clé gardée hors de la base (`RADIO_SECRETS_KEY` ou `secrets.key`).

## Interface Stereo Tool par l'ingress (facultatif)

Avec le chart, `stereoToolIngress` publie l'interface de Stereo Tool sous `https://admin.radio.example.org/stereotool/`, protégée par
ingress-nginx : chaque requête est vérifiée auprès de `/api/admin/auth-check` (session de l'administration web, droit `traitement.regler`), et sans
session le navigateur est renvoyé vers `/admin/login`. Voir [Kubernetes](kubernetes.fr.md#administration-web-hôte-dadministration-et-interface-stereo-tool).

## Applications déclarées

L'exploitant peut déclarer des applications web (un wiki par exemple) qui confient leur connexion à ce serveur ([configuration](configuration.fr.md#applications-déclarées-oidc), [Kubernetes](kubernetes.fr.md#connexion-dapplications-déclarées-oidc), [ADR-0058](adr/0058-connexion-des-applications-par-la-session-d-administration.fr.md)). Sans déclaration, rien de cela n'existe.

- **Le menu** montre le groupe « Applications » : les applications dont le compte a le droit (`applications.<id>`, joker `applications.*`), ouvertes dans un nouvel onglet.
- **La connexion n'aboutit que si la session de l'administration est valide.** Connecté : on entre sans rien saisir (une courte page de transition peut s'afficher). Pas connecté : la page de connexion de l'administration s'ouvre, puis on revient à l'application.
- **Le compte** vu par l'application : son identifiant, son nom affiché et une adresse de courriel synthétique, `<identifiant>@<domaine réglé>`, car les comptes n'en ont pas ici. Aucun courrier n'y arrive.
- **Droit manquant** : l'application reçoit un refus et l'affiche ; aucun compte n'y est créé.
- **Le journal d'audit** note chaque connexion accordée ou refusée (`oidc.connexion`) et chaque échange refusé (`oidc.jeton`).

**Se déconnecter de l'administration, désactiver un compte ou changer son mot de passe n'éteint pas tout de suite une session déjà ouverte dans une application** : le serveur n'a aucun moyen de la joindre. Il refuse seulement toute nouvelle connexion, et toute vérification que l'application lui demande. La durée réelle dépend de chaque application : à regarder au moment de la déclarer. Pour couper un accès sur-le-champ, suspendre aussi le compte dans l'application.

## Ce qui reste au poste ou à la ligne de commande

- Écoute des piges, éditeur de cue, voice tracking, playlist d'antenne : le poste. La programmation (catégories, horloges, grille,
  événements, campagnes, logs, champs de programmation des éléments) se fait au poste.
- Port de l'interface, retard et faible latence de Stereo Tool, bouche-trous et secours, génération automatique, mot de passe du compte
  `admin` sans aucun accès web : la ligne de commande (`radio-server stereotool enable --port …`, `station set`, `user set admin --password …`, `user totp-reset admin` pour le téléphone du dernier super administrateur).
- Racines de scan en dehors de la médiathèque montée, ou sur un serveur sans `RADIO_MEDIA_ROOT` : `radio-server root add`.

## Postes

`/admin/postes` (droit `serveur.postes`, ADR-0055) montre la version du poste que ce serveur sert à chaque système et le lien de son installateur, pour la première installation : ensuite, les postes se mettent à jour seuls et appliquent la nouvelle version à leur sortie, jamais pendant l'antenne.

Avec une source de versions (`RADIO_UPDATES_SOURCE`), la page dit aussi ce que la source propose. « EN ATTENTE » : cette version a été construite pour un serveur plus récent, elle arrivera une fois ce serveur déployé. « Vérifier maintenant » lance une reprise en arrière-plan sans attendre le prochain passage.

## Télécharger le poste

`/admin/telecharger` est ouverte à tout compte connecté, même sans aucun droit : on peut se connecter juste pour installer son poste. La page donne l'installateur de chaque système, les étapes, ce que Windows ou macOS va demander et l'adresse du serveur à saisir ensuite. Elle ne montre rien d'autre et ne permet aucune action.
