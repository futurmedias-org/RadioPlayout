# ADR-0053 — Alertes Discord par webhook, réglées depuis l'administration web

[English](0053-alertes-discord.md) · **Français**

**Date** : 2026-11-05 · **Statut** : accepté · **Contrat** : inchangé (aucune API côté poste)

## Contexte

Un exploitant veut apprendre une panne sans avoir un écran ouvert : silence à l'antenne, sortie coupée, Stereo Tool en secours, génération en échec. Le serveur sait déjà tout
cela (incidents, santé, état des encodeurs, état d'hébergement d'ADR-0049), mais seulement pour qui regarde un poste ou l'administration.

Discord est le canal demandé. Un webhook est gratuit, sans compte de service, et il suffit d'une adresse. Trois risques en découlent :

- **L'antenne ne doit jamais dépendre de Discord.** Un appel réseau dans un fil d'antenne, ou une file sans limite, transformerait une panne de Discord en panne d'antenne.
- **L'adresse d'un webhook est un secret** (qui la connaît écrit dans le salon), et elle est saisie par un humain : c'est une porte vers des requêtes sortantes du serveur.
- **Une panne qui oscille ne doit pas noyer le salon** : une sortie qui décroche toutes les minutes ferait des centaines de messages, et Discord finirait par refuser.

## Décisions

### Plusieurs webhooks, en base

Table `AlertWebhooks` : nom, adresse, actif, stations (codes séparés par des virgules ; vide = toutes, y compris celles créées plus tard, comme `Users.AllowedStations`), événements
choisis, gravité minimale, délai de regroupement. On peut ainsi envoyer les pannes sur un salon technique et le reste ailleurs.

Migration EF `AlertWebhooks` sur MariaDB. SQLite n'a pas de migrations (ADR-0007) : `EnsureCreated` pour une base neuve, `CREATE TABLE IF NOT EXISTS` dans `InitializeSchemaAsync`
pour une base existante, comme `SyncVersions`.

### Le catalogue tient en une ligne par événement

`AlertEvents` (`Radio.Server.Core/Alerts/AlertCatalog.cs`) : clé stable (gardée en base), libellé, gravité, explication, titre de fin s'il y a une fin, confirmation. La page, le filtre, le
regroupement et le message en découlent : un événement nouveau, c'est une ligne de catalogue et un `AlertSignal` là où il se produit.

| Clé | Événement | Gravité | Fin annoncée | Confirmation | Source |
|---|---|---|---|---|---|
| `silence` | Silence à l'antenne | Critique | Retour du son | 5 s | `SilenceDetector`, seulement si le serveur tient l'antenne |
| `station-panne` | Station en panne | Critique | Station de nouveau à l'antenne | 10 s | démarrage en échec, en attente d'une place (ADR-0049) ; contrôle de santé `audio` en panne |
| `station-arret` | Station arrêtée | Attention | Station redémarrée | 10 s | état d'hébergement : désactivée, supprimée, retirée de la liste |
| `sortie` | Sortie déconnectée | Critique | Sortie reconnectée | 20 s | `EncoderStatusDto` : reconnexion, en panne, bloquée |
| `traitement` | Stereo Tool hors traitement | Attention | Stereo Tool de nouveau actif | 20 s | `ProcessingState` : secours brut, bypass |
| `piges` | Piges interrompues | Attention | Piges rétablies | 30 s | contrôle de santé `logger` |
| `base` | Base de données injoignable | Attention | Base de données rétablie | 30 s | contrôle de santé `base` |
| `secours` | Flux de secours sans source | Attention | Flux de secours de nouveau prêt | 30 s | sorties en base des stations couvertes (`RADIO_SECOURS_STATIONS`, ADR-0051), toutes les 10 s |
| `fichier` | Fichier illisible | Attention | — | — | incidents `fichier` constatés par le serveur |
| `generation` | Génération en échec | Attention | Génération de nouveau réussie | — | `AutoGenerationService` |
| `horizon` | Peu d'heures planifiées d'avance | Attention | Programmation de nouveau planifiée | — | `AutoGenerationService`, son seuil existant (`alertDays`) |
| `demarrage` | Serveur démarré | Information | — | — | `run` |

Le silence ne compte que si le serveur tient l'antenne : en veille chaude, son bus est muet par construction, ce serait une fausse alerte permanente dès qu'un studio a la main. Une
station arrêtée volontairement est un événement à part de la panne : elle ne doit pas réveiller quelqu'un qui n'a demandé que le critique.

Les incidents d'un poste ne deviennent pas des alertes : `POST S/incidents` accepte un texte libre de tout animateur, qui ne doit pas pouvoir écrire dans un salon d'exploitation.

### Rien dans le chemin de l'antenne

- `AlertHub.Raise` : une écriture dans une file bornée (1 024 signaux, le plus ancien écarté et compté). Aucun appelant n'attend le réseau, la base ou Discord.
- `StationAlertWatcher` observe les stations (`IStationRuntimeObserver`), à côté d'elles : il lit une fois par seconde, dans sa propre tâche, des états déjà publiés, et ne signale que les
  changements. `StationHost` n'a reçu qu'une propriété. La seule chose appelée depuis un fil d'antenne est le gestionnaire d'`IncidentRaised`, qui ne fait que `Raise` et capture tout.
- La boucle du hub lit les signaux, filtre, regroupe, et passe les messages à **une tâche par webhook**, chacune avec sa file bornée (64 messages, le plus ancien écarté et journalisé) :
  un webhook en panne ne retarde pas les autres.
- Un envoi : 5 s au plus, jamais de redirection, au plus 4 essais (1 s, 3 s, 10 s entre eux pour une panne passagère), puis abandon journalisé. `429` : plus rien avant la fin de
  `Retry-After` (en-tête, sinon `retry_after` du corps, sinon 5 s) ; au-delà de 2 minutes le message est abandonné mais la pause reste respectée. Quota épuisé annoncé par
  `X-RateLimit-Remaining` : même pause, sans attendre le `429`. Refus définitif (`401`, `403`, `404`, autre `4xx`) : pas de nouvel essai, 10 minutes de silence vers ce webhook pour ne pas
  insister auprès de Discord (une adresse corrigée lève la pause).
- Les webhooks sont gardés en mémoire, relus toutes les 30 s dans une tâche à part (tout de suite après une modification dans ce processus). Une base coupée n'empêche pas d'annoncer
  qu'elle est coupée. Une table absente (migration pas encore passée) donne une ligne au journal, rien de plus.
- À l'arrêt, les alertes s'arrêtent d'abord (l'arrêt des stations n'est pas une panne) et laissent 3 s aux messages en attente, en parallèle : l'arrêt de l'antenne n'attend pas Discord.

### Anti-spam

Un état par webhook et par (station, événement), dans `AlertGrouper`, sans horloge propre (testable). Avec D le délai de regroupement du webhook (300 s par défaut, de 30 à 3 600) :

- La première annonce part au tour suivant (1 s), après la confirmation du catalogue pour un problème qui a une fin. Tout ce qui arrive dans le même tour fait un seul message : dix sorties
  qui tombent avec leur serveur de flux, un message.
- Un problème bref et isolé (sous sa confirmation) n'est jamais annoncé : une reconnexion de quelques secondes ne vaut pas un message. Mais trois dans D, si : c'est une oscillation.
- La fin d'un problème annoncé part après une stabilisation de 30 s (D au plus), avec sa durée, du vrai début du problème : « Retour du son après 2 min 10 ». La fin n'attend pas D.
- Au plus une annonce (début, nouveau, faits ponctuels) par D pour une même clé ; le reste est compté et résumé au message suivant. Un problème qui survient et se résout pendant D est
  résumé à la fin de D. Une panne qui oscille toutes les minutes fait une annonce, sa fin, puis un message par D au lieu de soixante en une heure.
- Plusieurs sujets d'un même événement (les sorties) sont un seul problème : la fin part quand tous sont revenus.

Les messages en attente d'un même webhook partent dans un seul message Discord (5 embeds, 5 500 caractères au plus ; un embed seul est borné à 1 500 caractères de description).

Un serveur qui redémarre en boucle n'a plus d'état en mémoire : la date de la dernière annonce de démarrage est gardée en base (`alerts.lastStart:*`), les redémarrages à moins de 5 minutes
sont comptés et résumés au message suivant.

### Secret et sûreté

- **Validation stricte** (`DiscordWebhookUrl`) : le texte saisi doit correspondre en entier à `https://{discord.com,discordapp.com, et leurs variantes ptb. et canary.}/api/webhooks/{id}/{jeton}`.
  Ni identifiants, ni port, ni requête, ni fragment, ni traversée. Le seul moyen d'envoyer passe par ce type : il n'existe aucune option pour assouplir la règle. Une valeur modifiée à la main en
  base est ignorée à la relecture, jamais appelée. Les tests joignent un faux Discord local en injectant le client HTTP, sans toucher à la validation.
- **Aucune redirection suivie** : elle mènerait hors des hôtes valides.
- **L'adresse reste en base.** Elle n'est ni chiffrée (la clé serait dans la même base, comme les mots de passe source d'ADR-0041), ni réaffichée : la vue de l'administration
  (`AlertWebhookView`) ne la contient pas, seulement sa forme masquée (`https://discord.com/api/webhooks/…8899/••••••`). Champ en écriture seule, le texte saisi ne revient jamais dans la page,
  même après une erreur. Une adresse collée dans le champ du nom est refusée sans être recopiée. Journal et audit ne connaissent que le nom du webhook, et « adresse modifiée ».
- **Contenu du message** (`AlertText.Clean`) : chemins de fichiers réduits au nom du fichier, adresses et IP masquées, mentions neutralisées deux fois (`allowed_mentions` vide, et caractère
  invisible après `@`). Les textes sont écrits pour l'occasion : ni l'erreur de ffmpeg (qui peut contenir l'adresse du flux et son mot de passe), ni le nom d'une exception.
- **Page réservée à l'administrateur de tout le serveur** (`PolicyServerAdmin`) : un webhook peut couvrir toutes les stations, un administrateur limité à certaines n'y a pas accès.

### Qui envoie

Le processus qui fait tourner l'antenne, et lui seul : `radio-server run` crée le hub. Une commande ponctuelle n'en envoie pas, le processus de secours non plus. Avec un pod par station
(ADR-0042), chacun n'annonce que sa station ; `RADIO_STATIONS` : un processus pour toutes. `--no-alerts` ou `RADIO_ALERTS=off` le coupent pour un lancement, utile pour un essai sur une copie de
la base : sans cela, cette copie enverrait dans les salons de production.

Un événement de tout le serveur (démarrage avec plusieurs stations) passe le filtre de stations de tous les webhooks : son message ne nomme aucune station, seulement leur nombre.

### Complément du 2026-11-05 : un événement ajouté au catalogue

Le filtre des webhooks est une liste d'événements cochés : un événement ajouté plus tard n'arriverait dans aucun salon existant, et personne ne le saurait. Un événement ajouté après la publication (`OnByDefault`, aujourd'hui `secours`) est donc reçu par tout webhook qui ne l'a pas refusé. Décoché puis enregistré, il est gardé sous la forme `!secours` dans `AlertWebhooks.Events` (`AlertEvents.ToStored`, `ChosenBy`), sans migration : une version antérieure ne connaît pas ce code et l'ignore. La gravité minimale du webhook s'applique toujours : un salon limité au critique ne reçoit pas cet événement Attention.

## Conséquences

- Page « Alertes » dans l'administration web ; `docs/administration-web.md`. Sortie HTTPS (TCP 443) vers Discord à ouvrir si `networkPolicy.egress` est rempli (`docs/kubernetes.md`).
- L'état d'envoi affiché (dernier envoi, dernier échec) est celui du processus qui sert la page, en mémoire : avec un pod par station, il ne dit rien des envois des autres pods.
- Après un redémarrage, le regroupement repart de zéro : un problème toujours là est annoncé à nouveau. On a préféré un message de plus à un état de plus en base.
- Un webhook ajouté pendant une panne n'apprend cette panne qu'à sa prochaine transition.

## Hors périmètre

- Rappel périodique d'un problème qui dure : un silence de deux heures fait un message au début et un à la fin. À ajouter si le besoin apparaît, le grouper s'y prête.
- Reprise d'antenne par le serveur après la perte d'un studio, et les autres genres d'incidents : un genre d'incident devient un événement par une ligne dans `StationAlertWatcher.IncidentEvents` et une
  ligne de catalogue.
- Autres canaux (Slack, courriel) : `DiscordWebhookClient` et `DiscordAlertMessage` sont les seuls à connaître Discord.
