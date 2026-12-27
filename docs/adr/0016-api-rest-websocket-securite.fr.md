# ADR-0016 — API REST + WebSocket, comptes, contrat de version, GPIO

[English](0016-api-rest-websocket-securite.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- **ASP.NET Core minimal (Kestrel) dans `Radio.Server.Api`**, référence de framework seulement (aucun paquet NuGet supplémentaire),
  hébergé dans le processus du serveur d'antenne (`run --api-port 8080 --api-bind 0.0.0.0`, `--no-api` pour l'éteindre). L'API lit
  l'état en mémoire de `StationPlayoutService` et écrit en base par les services existants : une seule vérité, pas de second processus.
- **Jetons HS256 signés maison** (`TokenService`, 12 h) plutôt qu'un fournisseur d'identité : secret de 256 bits généré au premier
  démarrage et conservé dans `ServerSettings` (`api.jwt.secret`, surchargé par `RADIO_API_SECRET`), mots de passe en PBKDF2-SHA256
  210 000 itérations. Quatre rôles ordonnés **Observer < Host < Programmer < Admin**, périmètre par station (`AllowedStations`, vide = toutes).
  Le premier démarrage sans utilisateur crée `admin` avec un mot de passe généré, affiché une seule fois dans le journal.
- **Contrat de version obligatoire** : en-tête `X-Radio-Contract: <majeur>.<mineur>` sur chaque appel (paramètre `contract` pour le
  WebSocket). Absent → 400 ; majeur différent → **426 Upgrade Required** avec le contrat serveur dans le corps, et le client affiche
  « Mettez à jour le client » plutôt qu'un comportement dégradé. Le mineur n'est qu'informatif (ajouts compatibles).
- **WebSocket par station** (`/ws/stations/{code}`) : état complet poussé à chaque changement de signature (playlist, élément courant,
  reste au quart de seconde, mode, verrou, décalage) et au moins toutes les 10 s, plus les événements `incident`, `encoder`, `silence`,
  `health`. Pas de diff : un état complet de quelques dizaines de ko est simple à réconcilier et impossible à désynchroniser.
- **Télécommande sans verrou** : les commandes d'antenne (`/air/commands` : PlayNext, Fade, Stop, SetMode, MakeNext, Remove, Move,
  Insert) s'exécutent sur le moteur serveur pour un rôle ≥ Host, sauf si un studio tient le verrou (verrou relu en base à chaque
  commande) : le studio local garde toujours la main. Toute commande, prise ou rendu d'antenne, connexion, modification de cue,
  d'utilisateur ou de configuration est **auditée** (`Audit` : qui, quand, d'où, quoi, succès).
- **Client** : `ConnectWindow` (serveur, compte, mot de passe jamais conservé, jeton de session mémorisé, choix d'**une** antenne),
  `LiveStationBinder` projette l'état serveur sur la fenêtre d'antenne (lignes réconciliées par identifiant, decks = courant et suivant,
  compteurs lissés entre deux états) et `IAirController` envoie les commandes (`RemoteAirController` par l'API, `LocalAirController`
  vers le moteur local en studio local). En mode relié, la fenêtre ne simule plus aucun enchaînement. Fichiers : lettre réseau si la
  correspondance de chemins est configurée, sinon téléchargement HTTP (`/api/media/{id}/file`, plages) dans le cache local.
- **GPIO** : `IRemoteControlDevice` et `SerialGpioDevice` (boîtiers USB série, lignes texte tolérantes `GPI 3 ON`, `3:1`, `I3+`…),
  chaque front devient un déclencheur `Gpio` du moteur d'actions (clé `nom:broche:up|down`) ; reconnexion si le port disparaît.
  Les déclencheurs REST (`/triggers/{kind}/{key}`) couvrent les pupitres IP.

**Alternatives écartées** : gRPC ou SignalR (dépendances et outillage côté client pour un besoin couvert par REST + WS) ; OAuth /
OpenID (radio locale sans annuaire ; la porte reste ouverte par `TokenAuthenticationHandler`) ; diffs de playlist sur le WebSocket
(complexité et risque de désynchronisation) ; API dans un processus séparé (double état, double déploiement).

**Complément du 2026-09-24 — gestion des comptes depuis le client** : demande de la direction (« côté client, si admin, pouvoir ajouter / supprimer
des utilisateurs »). Les points d'entrée d'administration existaient (jalon 11, ligne de commande `radio-server user …`) ; il manquait l'écran et
deux règles.
- **Section COMPTES de la fenêtre Paramètres** plutôt qu'une fenêtre dédiée : la fenêtre est déjà découpée en sections (navigation à gauche) et les
  comptes sont un réglage d'administration, pas un outil d'antenne ; la section n'est **listée que pour un administrateur connecté** (les autres
  rôles lisent une phrase dans SERVEUR). Contrairement aux autres sections, chaque action part tout de suite au serveur et la liste est relue
  après : l'aide de la section le dit, les boutons ENREGISTRER / ANNULER du pied restent ceux du poste. La liste occupe toute la hauteur (hors du
  défilement des sections à champs), le formulaire s'ouvre **en ligne sous la liste** (création, modification, nouveau mot de passe), les
  raccourcis Ins / Suppr / F5 / Entrée / Échap ne valent que quand la section est affichée (`IsActive`) et un champ de texte qui traite lui-même la
  touche garde la main.
- **Magasin `IUserAdminStore`** dans `Radio.Client.Core` (`ApiUserAdminStore` : 403 → « rôle administrateur requis », 409 → « Opération refusée :
  … » avec la phrase du serveur, 400 → « Requête refusée par le serveur : … » ; `DemoUserAdminStore` : quatre comptes en mémoire avec les mêmes
  règles), règles partagées `UserAdminRules` (identifiant 3–32 caractères `[A-Za-z0-9._-]`, mot de passe ≥ 8, dernier administrateur actif, mot de
  passe lisible de 12 caractères sans caractères ambigus), libellés `UserRoles`.
- **Règles serveur ajoutées** (`UserService`, 409 par `InvalidOperationException`, auditées comme refus) : l'appelant ne peut ni **supprimer**, ni
  **rétrograder**, ni **désactiver son propre compte** ; le **dernier administrateur actif** ne peut être ni rétrogradé, ni désactivé, ni supprimé —
  la règle de suppression existait mais comptait un administrateur désactivé comme protégé, corrigé. L'acteur est transmis par les points d'entrée
  ; la ligne de commande (sans acteur) garde seulement la règle du dernier administrateur. Le client reprend ces gardes avant l'appel (message
  immédiat, pas d'aller-retour) et revérifie l'unicité de l'identifiant sur la liste du serveur juste avant une création, car le `PUT` est un
  upsert qui écraserait un compte homonyme.
- **Mot de passe** : jamais journalisé (l'audit note seulement « mot de passe modifié »), jamais conservé par le poste ; montré **une seule fois**
  après création ou réinitialisation (bandeau Copier / Masquer, effacé à l'action suivante ou en quittant la section).
- **Écarté** : un drapeau « création seule » dans `UserUpsertRequest` (changement de contrat pour un cas couvert par la vérification côté client) ;
  la révocation immédiate des jetons d'un compte désactivé (les jetons restent valables jusqu'à 12 h : limite connue, à traiter avec une liste de
  révocation si le besoin apparaît) ; une modale pour le formulaire (le formulaire en ligne garde la liste sous les yeux).

**Complément du 2026-09-26 — renouvellement du jeton et session expirée** : constaté sur le serveur d'essai, le jeton de 12 h expirait pendant que le poste
tournait ; le poste ne le renouvelait jamais et continuait d'envoyer un heartbeat par seconde et des `GET /encoders/status`, tous refusés en 401 (714
requêtes refusées en 10 minutes, journal du serveur inondé) en se croyant connecté. « Session reprise » reprenait aussi un jeton qui n'avait parfois plus
que quelques minutes à vivre.
- **`POST /api/auth/refresh`** (politique observateur, contrat **1.3**, ajout compatible) : un jeton encore valide contre un jeton neuf de durée pleine,
  même réponse que la connexion ; le compte est **relu en base** (rôle et stations à jour : une promotion ou un retrait de station passe au
  renouvellement suivant, sans reconnexion) ; compte supprimé ou désactivé → 401 « compte désactivé » (le renouvellement borne donc à la durée de vie
  d'un jeton la limite connue « un compte désactivé garde ses jetons ») ; un jeton expiré n'atteint pas le point d'entrée (401 du schéma Bearer). Une
  ligne d'audit `refresh` par renouvellement : quelques-unes par jour et par poste.
- **Renouvellement glissant côté poste** (`TokenRenewer`, `Radio.Client.Core`, horloge injectable) : quand il reste moins d'un tiers de la durée de vie
  ou moins de 30 min, le premier des deux atteint (4 h avant la fin d'un jeton de 12 h), jamais avant la moitié de la vie (jetons courts : pas de
  boucle) ; échec réseau → nouvel essai après 30 s, 1, 2, 4 puis 5 min tant que le jeton est valide ; 401 → session expirée ; 404 / 405 (serveur 1.2) →
  arrêt, le jeton va jusqu'à sa fin. L'expiration vient de la réponse du serveur, ou du champ `exp` d'un jeton repris (charge utile lue sans vérifier la
  signature : elle sert à planifier, jamais à faire confiance). Une session reprise sous le seuil est renouvelée avant d'ouvrir l'antenne. Chaque
  jeton neuf est réécrit dans `client.json`.
- **401 sur un appel** (`ApiClient`) : une seule tentative de renouvellement (sérialisée entre les appels concurrents ; un jeton déjà remplacé par un
  autre appel suffit), puis un seul rejeu ; jamais pour `/api/auth/*`, jamais de boucle. Si le renouvellement est refusé (4xx), la **session est
  expirée** : `SessionExpired` est levé une seule fois et plus aucun appel authentifié ne part jusqu'à la connexion suivante (échec sur place). Un
  échec réseau du renouvellement ne conclut pas (30 s sans nouvel essai).
- **Session expirée à l'écran** : heartbeat (`ClientSession`), sondages encodeurs / santé (`LiveStationBinder`) et reconnexions WebSocket
  (`HttpStationLink`, socket fermé) s'arrêtent ; la bande d'état écrit **SESSION EXPIRÉE** dans la puce du serveur (ambre, texte et couleur) et un
  bandeau ambre dit « Session expirée : reconnectez-vous pour reprendre la télécommande. » avec **« Se reconnecter »** : l'écran de connexion en mode
  reconnexion (serveur de l'antenne non modifiable, identifiant prérempli, même compte exigé, mot de passe seul) rouvre la session sur le même
  client, et tout repart (`SessionRestored`) sans fermer la fenêtre d'antenne. En studio local, le poste continue de jouer (le serveur reprendra à la
  fin du bail, comportement existant de la perte de lien) et le bandeau le dit. Règle générale : une boucle qui reçoit 401 s'arrête (session
  expirée) ou recule (2 s → 60 s), jamais une requête refusée par seconde.
- **Pas de jeton de rafraîchissement séparé** (paire accès court + refresh long, rotation, révocation) : le jeton dure 12 h et se renouvelle tant que le
  poste tourne, ce qui couvre une antenne 24 h / 24 sans jamais redemander le mot de passe ; un second jeton de longue durée conservé sur le poste
  serait un secret de plus, plus puissant, pour le même résultat. Le mot de passe n'est jamais conservé : un poste arrêté plus de 12 h, ou dont le
  compte a été désactivé, redemande le mot de passe, ce qui est voulu.
- **Écarté** : une période de grâce pour renouveler un jeton tout juste expiré (le renouvellement proactif a quatre heures de marge) ; la fermeture de
  l'antenne à l'expiration (la fenêtre reste ouverte, rien ne se coupe) ; une modale de reconnexion (elle masquerait l'antenne).

## Complément du 2026-11-06 : plus de rôles

Les quatre rôles et les `AllowedStations` décrits ici sont remplacés par des droits par compte ([ADR-0059](0059-droits-par-compte.fr.md), contrat 1.21). Le jeton garde son format et sa durée, mais plus aucun droit n'y est lu : chaque requête juge sur les droits du compte, relus au plus toutes les 30 s. `role` et `stations` y restent écrits pour qu'une image plus ancienne le reconnaisse après un retour arrière.

## Compléments : la session gardée sur le poste

**Complément du 2026-11-07 — « Rester connecté », « Se déconnecter », code du téléphone redemandé (contrat 1.23)** : demande de l'exploitant (« Option "Rester connecté"
sur le logiciel, et donc ajout d'un bouton pour se déconnecter. TOTP toutes les 2 heures »). Côté serveur : complément du même jour de l'ADR-0056
(sessions, jeton de renouvellement, réduction des droits à l'échéance du code). Ici, le poste.
- **Ce complément revient sur « pas de jeton de rafraîchissement séparé »** (complément du 2026-09-26) : il est désormais demandé que le poste se rouvre sans mot de passe après
  un arrêt. Le second secret de longue durée existe donc, mais il ne suffit pas seul : passé l'échéance du code, il ne rouvre rien sans le code du téléphone, et le serveur peut le
  terminer (« Se déconnecter », mot de passe changé, compte désactivé, `RADIO_SESSION_REMEMBER=off`).
- **Case « Rester connecté »** sur l'écran de connexion, décochée la première fois, puis reprise du dernier choix (`ClientConfig.StaySignedIn`, une préférence). Cochée, le poste
  garde le jeton de renouvellement (`SessionKeeper`, `SessionVault`) ; décochée, rien : le prochain démarrage redemande le mot de passe. **Le jeton porteur ne s'écrit plus jamais en
  clair dans `client.json`** : il vit en mémoire (`ClientConfig.SessionToken`, d'où le changement d'antenne le relit). Un jeton laissé en clair par un poste antérieur est lu une fois,
  passe dans le coffre (case cochée : ce poste le gardait déjà), et le fichier se réécrit sans lui.
- **Le coffre : `session.dat`, à côté de `client.json`** (donc redirigé avec lui : `--settings-dir`, `RADIO_SETTINGS_DIR`, tests). Windows : **DPAPI pour l'utilisateur courant**
  (`CryptProtectData`, appel direct à crypt32, sans paquet : le poste se publie en Native AOT), avec une entropie propre au poste ; une copie du fichier sur un autre poste ou pour un
  autre compte Windows ne se déchiffre pas. macOS (et Linux) : **un fichier créé en 0600** dans le dossier du poste, comme une clé SSH. **Écarté : le Trousseau de macOS** : le
  poste est signé ad hoc (ADR-0037), chaque mise à jour change sa signature, et le Trousseau redemanderait à chaque fois l'autorisation d'y lire, mot de passe de session compris ; une
  protection qui dérange à chaque mise à jour se fait désactiver. Ce que protège le fichier : un autre compte du poste, une copie du disque sans la session Windows (DPAPI). Ce qu'il
  ne protège pas : un programme qui tourne déjà sous le compte de l'opérateur, comme pour tout navigateur ; c'est pourquoi le code reste redemandé, et sur un poste partagé la case
  reste décochée (la phrase sous la case le dit). Fichier illisible, corrompu, d'un autre serveur : oublié, le mot de passe est demandé, jamais d'erreur.
- **Au démarrage** : jeton de renouvellement (serveur 1.23) → `POST /api/auth/resume`, sans mot de passe ; code dû → l'écran ne montre que le champ du code (« Code de votre
  téléphone », « Changer de compte » pour revenir au mot de passe) ; session terminée → le coffre est oublié, le compte reste prérempli. **Face à un serveur antérieur à 1.23** :
  seul le jeton porteur est gardé, protégé de la même façon, et suivi à chaque renouvellement ; il se reprend comme avant (`GET /api/auth/me`) tant qu'il vit, et l'écran dit qu'un
  arrêt de plus de 12 heures redemandera le mot de passe. Serveur 1.23 qui refuse « Rester connecté » : rien n'est gardé, l'écran le dit.
- **Code redemandé, antenne ouverte** : l'échéance vient de chaque réponse de connexion (`SecondFactorDueUtc`) ; un geste refusé `403 totp_session_required` la déclenche aussi
  (`ApiClient.CodeDue`). La coquille la relit chaque seconde (`ShellViewModel.CheckCode`) : à l'échéance, **le volet de la reconnexion s'ouvre de lui-même sur le seul champ du code**
  (`ConnectViewModel.ForSessionCode`), sans voile, avec ce que fait le poste en attendant ; un bandeau ambre reste jusqu'au code (« Saisir le code »), « Plus tard » ferme le volet ;
  cinq minutes avant, un bandeau prévient. **Rien ne s'arrête** : ni la session (elle se renouvelle), ni le battement, ni le son ; le serveur ne laisse que les lectures et l'antenne
  tenue, et le message `access` du WebSocket grise les boutons. Le code (`POST /api/auth/totp/session`, jamais le mot de passe) rend tout. Compte sans téléphone relié (réinitialisé) :
  le volet passe au mot de passe, qui mènera à relier le nouveau.
- **« Se déconnecter »** dans la barre de titre (texte et icône ; icône seule à 1280 px) et dans la palette, seulement relié à un serveur. Mêmes gardes que changer d'antenne (micro
  ouvert refusé, modification en cours gardée ou abandonnée, reconnexion en cours terminée d'abord ; le volet du code n'empêche rien). **En télécommande** : « Se déconnecter ? Le
  serveur continue l'antenne. » **En studio local** : « Rendre l'antenne de RADIO et se déconnecter ? », geste destructif, choix sûr « Rester à l'antenne » ; confirmé, l'antenne est
  rendue au serveur (`ReleaseAirAsync`, le serveur reprend à l'heure courante sans attendre la fin du bail) **avant** la fin de session, comme un changement d'antenne (ADR-0008) : jamais
  une antenne perdue sans geste confirmé, jamais un bail qui expire en silence. Puis `POST /api/auth/logout` avec le jeton porteur et le jeton de renouvellement, au mieux (un serveur
  injoignable n'empêche pas le poste d'oublier), le coffre est effacé et l'écran de connexion revient, compte prérempli, mot de passe vide. « Changer de compte » sur l'écran de connexion
  termine aussi la session sur le serveur.
- **Écarté** : un verrou d'écran du poste seul pendant l'attente du code (rien n'est plus sûr que ce que refuse le serveur, et un verrou cacherait l'antenne) ; une modale pour le code
  (même raison que la reconnexion) ; redemander le mot de passe toutes les 2 heures ; garder le jeton porteur en clair « comme avant » face à un serveur ancien.
- **Vérifié** : `SessionStayTests` (poste réel en headless contre un serveur simulé, dossier temporaire ; coffre chiffré relu par DPAPI, `client.json` sans jeton, reprise, code dû,
  session terminée, serveur 1.22, jeton en clair d'un ancien poste, volet à l'échéance et après un refus, déconnexion en télécommande et en studio local avec l'ordre rendu puis fin de
  session) ; côté serveur, `SessionApiTests`. **Non joué** : un vrai serveur et un vrai téléphone ensemble, macOS réel, plusieurs postes sur un même compte.

**Correctif du 2026-11-08 — la reprise au démarrage n'était jamais lancée** : la case cochée, le poste relancé redemandait le mot
de passe et le code, sous Windows comme sous macOS. Le jeton de renouvellement était bien gardé dans `session.dat`, mais rien n'appelait `ConnectViewModel.TryResumeAsync` dans le
poste Avalonia : `App.axaml.cs` n'ouvrait que la démonstration (`--demo`), et l'écran attendait le mot de passe. Seul le premier poste l'appelait.
Les tests ne l'ont pas vu parce que le banc appelait `TryResumeAsync` à la main.
- **Qui lance la reprise** : l'écran de connexion, à son premier affichage (`ConnectView.OnLoaded` → `ConnectViewModel.StartAsync`). La logique reste dans le
  ViewModel ; `StartAsync` ne la lance **qu'une fois par écran** : l'écran qui revient après « Se déconnecter » ou une antenne qui n'a pas pu s'ouvrir ne reprend rien, et la
  reconnexion comme le code redemandé de l'antenne ouverte sont ignorés par `TryResumeAsync`. Avec `--demo`, la démonstration s'ouvre avant tout affichage de l'écran : rien n'est
  repris. **Écarté** : l'appel dans `App.axaml.cs`, seul chemin que les tests headless ne parcourent pas (pas de durée de vie de bureau) ; un oubli y redeviendrait invisible.
- **Pendant la reprise** : le compte gardé est prérempli et l'écran dit « Reprise de la session gardée sur ce poste… » (l'action est grisée tant qu'elle dure) ; un mot de passe tapé
  entre-temps est effacé quand la session s'ouvre. Code dû : seul le champ du code s'affiche, le curseur dedans.
- **Serveur injoignable au démarrage** (poste lancé avant le réseau ou le VPN) : l'erreur s'écrit sous l'adresse du serveur, **la session gardée n'est pas oubliée** (seul un refus
  du serveur, `401`, l'efface), le mot de passe reste possible, et le démarrage suivant la reprend. Pas de nouvel essai automatique.
- **Vérifié** : `SessionStayTests` passe désormais par le vrai lancement (fenêtre ouverte sur un dossier qui garde une session, aucun appel du banc) : reprise sans mot de passe puis
  antenne ouverte (`Issue_2_…`), code dû, session terminée (coffre effacé, mot de passe), serveur plus ancien, jeton d'un ancien poste, serveur injoignable puis revenu, « Se
  déconnecter » après une reprise (fin de session côté serveur avec le jeton de renouvellement, coffre effacé, rien de repris au démarrage suivant). Avant le correctif, 9 de ces 16
  tests échouent.

**Complément du 2026-11-08 — le code redemandé survit au changement d'antenne** : constaté en exploitation, « si on reste trop
longtemps sur le logiciel, au bout d'un moment, on ne peut plus rien faire ». Cause : changer d'antenne (barre de titre, palette, passage télécommande ↔ studio local) ouvre la nouvelle
antenne sur un client API neuf, repris sur le jeton de la session (`ConnectViewModel.PrepareSwitchAsync`, `ApiClient.ResumeAsync`, `GET /api/auth/me`). Cette route ne dit que le
compte : le client neuf ignorait le contrat du serveur et l'échéance du code. La nouvelle antenne se croyait donc face à un serveur sans sessions : ni bandeau cinq minutes avant, ni
volet à l'échéance, ni entrée « Saisir le code » dans la palette, et un refus `403 totp_session_required` levait bien `ApiClient.CodeDue` mais ne trouvait aucun volet à ouvrir. Passé
l'échéance (2 heures après le dernier code), le serveur ne laissait que les lectures, le message `access` grisait les boutons, et seul un redémarrage du poste (mot de passe et code)
rendait la main. Les journaux de production (depuis un redéploiement du 2026-11-07 à 22 h 22 ; le serveur n'écrit pas les gestes refusés) sont compatibles, sans le prouver : code
redemandé toutes les 2 heures, aucun code jamais redonné sur une session ouverte (aucune ligne `session.totp`), des reconnexions par mot de passe en rafale, et le chemin fautif bel et
bien emprunté : un changement d'antenne (WebSocket fermé puis rouvert sans `login` ni `resume`), après lequel tous les gestes de la nuit sont passés par un client qui ignorait l'échéance.
- **Le client neuf reprend ce que le serveur a dit de la session** (`ApiClient.ContinueSessionOf`) : même jeton, donc même session ; contrat, échéance et intervalle du code, code déjà
  attendu viennent du client de l'antenne qu'on quitte, sans appel de plus au serveur. Le renouvellement suivant ou le code accepté les remplacent par la réponse du serveur. Autre compte :
  rien n'est repris. **Écarté** : un `POST /api/auth/refresh` à chaque changement d'antenne (un jeton et une ligne d'audit de plus par geste, pour une information que le poste a déjà).
- **Le code accepté rend les droits tout de suite** (`LiveStationBinder.ApplyAccess` sur `ApiClient.CodeAccepted`) : la réponse porte tous les droits du compte. Le message `access` du
  WebSocket ne part qu'à un changement vu par la connexion ouverte : un socket rouvert entre l'échéance et le code (mise en veille du PC, coupure réseau) ne le redisait jamais, et les
  boutons restaient gris après le code.
- **Non corrigé ici, côté serveur** : un WebSocket qui se rouvre ne reçoit pas les droits du moment (le premier passage de la revue fixe l'empreinte sans rien envoyer) ; un droit
  retiré ou rendu par l'administration pendant une coupure n'arrive au poste qu'au changement suivant. Piste : envoyer `access` au premier passage quand
  la session n'a pas ses droits entiers (code dû), ou toujours, le poste ignorant une empreinte inchangée.
- **Vérifié** : `SessionStayTests` (poste réel en headless contre le serveur simulé) : après un changement d'antenne, le volet s'ouvre à l'échéance et le code rend les gestes ; un geste
  refusé pour le code ouvre le volet au lieu de laisser le poste bloqué, et le geste se refait après le code ; un code accepté rend les droits sans le WebSocket. **Non joué** : un poste
  réel laissé ouvert plus de 2 heures contre le serveur de production, une vraie mise en veille.
