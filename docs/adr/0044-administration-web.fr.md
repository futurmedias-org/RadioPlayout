# ADR-0044 — Administration web servie par le serveur sous /admin

[English](0044-administration-web.md) · **Français**

**Statut** : accepté (2026-10-31). **Complète** ADR-0016 (comptes, rôles, audit, contrat), ADR-0041 (Stereo Tool intégré, sorties de
diffusion) et ADR-0043 (chart Helm : `adminIngress` et `stereoToolIngress`, préparés « à venir », fonctionnent désormais).

**Contexte** : Radio Playout est un produit générique, loué à plusieurs radios et opéré par l'éditeur en service managé. Le nouveau poste
(Avalonia) n'a plus de fenêtres Stereo Tool ni Diffusion, et les réglages du serveur (comptes, stations, sorties, Stereo Tool) en sortent :
son menu « Administration du serveur… » ouvre `{API}/admin/` dans le navigateur, qui répondait 404. Tout ce qui se configure côté serveur
devait donc pouvoir se faire depuis un navigateur, sans ligne de commande, avec les mêmes comptes que le poste. Contraintes : pas de
service à part (le chart déploie un pod par station), pas de Node ni de npm (le runner de CI n'en a pas), peu ou pas de JavaScript, aucun
CDN, aucun secret renvoyé au navigateur, et la logique métier ne doit pas être dupliquée entre la ligne de commande, l'API des postes et
le web.

## Décision

### Servie par radio-server, sur les écouteurs de l'API

L'administration est une partie de `Radio.Server.Api` (SDK `Microsoft.NET.Sdk.Razor`), montée par `ApiServer` sur le même `WebApplication`
que l'API : mêmes ports (HTTP en clair et HTTPS d'ADR-0039), même ingress des postes (`https://<hôte>/admin`), mêmes mandataires de
confiance. Rien à déployer en plus, et le lien du poste (`{API}/admin/`) marche partout où l'API répond.

### Razor Pages en rendu serveur, plutôt que Blazor

- **Razor Pages** : un formulaire HTML, un gestionnaire `OnPost…` par action, redirection après chaque envoi (un rafraîchissement ne rejoue
  jamais une action), message flash en `TempData` (cookie). **Antiforgery appliqué d'office** à tout POST des pages, jeton inséré par la
  balise `<form>` : aucun formulaire ne peut l'oublier.
- **Blazor en rendu statique** a été écarté : ses formulaires SSR demandent `FormName` / `[SupplyParameterFromForm]` sur chaque composant, et
  tout ce qu'il apporte au-delà (navigation améliorée, interactivité, circuits) passe par `blazor.web.js` et un WebSocket qu'une
  administration ne demande pas. Razor Pages fait la même chose avec moins de pièces, et sans JavaScript du tout.
- **Pages compilées dans l'assemblage** (pas de compilation à l'exécution), **feuille de style et polices incorporées** comme ressources et
  servies sous `/admin/assets/` (pas de `wwwroot` ni de fichiers statiques à copier à côté du binaire, rien à changer à l'image Docker).
  L'`ApplicationPartManager` ne connaît que cet assemblage : la découverte par défaut chercherait l'assemblage nommé `radio-server`.
- **Aucun JavaScript** : rafraîchissement du tableau de bord et du suivi du scan par `<meta http-equiv="refresh">`, confirmations par une case à
  cocher, ouverture de l'interface Stereo Tool par un formulaire `target="_blank"`. Polices Inter et JetBrains Mono (SIL OFL 1.1, reprises du
  poste) servies par le serveur avec leurs licences ; icônes Lucide (ISC) en SVG intégré. Style du poste « Studio sombre pro » : couches
  quasi noires, filets d'un pixel, couleurs d'état toujours accompagnées de texte, grille de 4 px (repris depuis : voir
  [Complément : présentation](#complément-du-2026-11-05--présentation)).

### Mêmes comptes, session par cookie

- **Comptes** : `UserService` (table des utilisateurs, PBKDF2). Connexion sur `/admin/login`, audit `login` avec le détail
  « administration web », déconnexion auditée `logout`.
- **Cookie** `radio_admin` (authentification par cookie d'ASP.NET Core, schéma `RadioAdmin`) : chiffré, `HttpOnly`, `SameSite=Strict`,
  `Secure` dès que la requête est chiffrée, chemin `/` (l'authentification externe de l'ingress Stereo Tool doit le recevoir), **expiration
  glissante de 2 h**, **12 h au plus** même active. À chaque requête le compte est relu : désactivé, supprimé ou mot de passe changé
  (empreinte du hachage dans le cookie) → session fermée ; rôle ou stations changés → repris tout de suite.
- **Clés de la protection des données** (cookie, antiforgery, messages flash) **en base**, table `ServerSettings` (`dataprotection.key:…`),
  comme le secret des jetons des postes : elles survivent au redémarrage et au remplacement du pod (racine en lecture seule) et valent pour
  toute instance sur la même base. Non chiffrées au repos, comme ce secret : la base est déjà le coffre du serveur.
- **Séparation stricte** : le schéma par défaut reste `Bearer`. Le cookie n'authentifie jamais `/api` (les pages exigent explicitement
  le schéma `RadioAdmin`), sauf `/api/admin/auth-check` qui le lit lui-même ; un jeton porteur n'ouvre pas les pages.
- **Transport** : tout `/admin` exige une requête chiffrée (HTTPS direct, ou ingress déclaré dans `RADIO_TRUSTED_PROXIES`) ou venue de la
  boucle locale ; sinon page « Connexion chiffrée requise » (403) avec le lien https quand le serveur écoute en TLS. Un mot de passe ne
  traverse jamais le réseau en clair.
- **En-têtes** sur tout `/admin` : CSP `default-src 'none'; style-src 'self'; font-src 'self'; img-src 'self' data:; form-action 'self';
  frame-ancestors 'none'; base-uri 'none'` (aucun script, aucun style en ligne, aucun cadre), `X-Content-Type-Options: nosniff`,
  `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`, `Cross-Origin-Opener-Policy`, `Cache-Control: no-store` sur les pages.
  L'interface de Stereo Tool, qui a besoin de ses scripts, n'est pas sous `/admin` : elle garde son mandataire (ADR-0041).

### Limitation des tentatives, pour les deux connexions

`/api/auth/login` n'avait qu'un délai de 400 ms par échec. `LoginThrottle`, partagé par l'API et la page de connexion : au-delà de
**5 échecs pour un même couple adresse + compte**, ou de **20 depuis une même adresse**, en 15 minutes, les essais suivants sont refusés
pendant 15 minutes **sans vérifier le mot de passe** (429 `trop de tentatives` + `Retry-After` pour l'API, message pour le web, refus
audité). Pas de blocage d'un compte pour toutes les adresses : un tiers pourrait sinon fermer la porte à l'administrateur. En mémoire (un
redémarrage remet à zéro ; le coût PBKDF2 et le délai restent). Derrière un ingress, l'adresse est celle du client grâce à
`RADIO_TRUSTED_PROXIES`.

### Rôles et périmètre de stations

La plupart des écrans règlent le serveur : ils sont **réservés à l'administrateur**, comme leurs équivalents de l'API (`/api/users`,
`S/outputs`, `S/stereotool/*`). Deux écrans suivent le rôle que le poste exige déjà pour la même action :

| Écran | Rôle minimal | Stations |
|---|---|---|
| Tableau de bord, Mon compte (changer son mot de passe) | tout compte actif | stations autorisées seulement |
| Médiathèque (catégories, racines, scan), Piges (réglages du logger) | programmateur (`PUT S/airchecks/settings` l'est déjà) | autorisées |
| Stations, Comptes, Journal d'audit | administrateur | création de station : administrateur sans restriction de stations |
| Diffusion, Stereo Tool | administrateur | autorisées |

Une station non autorisée donne 403 (page « Accès refusé »), même par un formulaire forgé. Comme pour l'API, un administrateur limité à
certaines stations gère tous les comptes et lit tout le journal.

### Écrans

- **Tableau de bord** : version, contrat, station tenue ; pour la station tenue par ce processus, état d'antenne (ON AIR serveur, studio,
  arrêtée, mode, titre, reste), santé (horloge audio, base, sorties, logger, Stereo Tool, silence), sorties, logger, Stereo Tool ; pour
  toutes les stations visibles, alertes des 48 dernières heures (incidents en base).
- **Stations** : créer (code fixe, nom, fuseau IANA), renommer, changer de fuseau (relu au redémarrage du serveur qui la tient),
  activer / désactiver (une station désactivée n'est plus proposée aux postes).
- **Comptes** : liste, création (mot de passe initial saisi, jamais généré puis affiché), rôle, stations autorisées, activation,
  réinitialisation du mot de passe (ferme les sessions web du compte), suppression avec confirmation. Règles de `UserService` : jamais son
  propre compte rétrogradé, désactivé ou supprimé, jamais le dernier administrateur actif.
- **Diffusion** : sorties Icecast / SHOUTcast par station (hôte, port, point de montage, identifiant, mot de passe, codec, débit,
  échantillonnage, canaux, signal traité ou brut, titres et délai, mount des titres, annuaire), activation, **test de connexion** (8 s,
  sans enregistrer), suppression.
- **Stereo Tool** : état, activation (sauf si `RADIO_STEREOTOOL_CMD` l'impose), bypass, licence, envoi d'un `.sts` qui devient actif,
  historique et réactivation, téléchargement du preset actif, **ouverture de l'interface web relayée avec la même session** (le formulaire
  demande un ticket à usage unique au mandataire d'ADR-0041, qui l'échange contre son cookie) ; lien vers l'interface publiée par
  `stereoToolIngress` (`RADIO_STEREOTOOL_UI_URL`).
- **Médiathèque** : catégories (code, nom, nature, couleur), racines de scan **sous la médiathèque montée** (`RADIO_MEDIA_ROOT` ; un
  chemin relatif s'y rattache, `..` qui en sort est refusé, le dossier doit exister), activation, retrait ; **scan** des racines actives en
  tâche de fond (un à la fois par station, même `MediaScanner` que `radio-server scan`), état en direct et historique des passages.
- **Piges** : format (MP3, un fichier par heure), qualité, rétention, occupation du disque, état de l'enregistrement.
- **Journal d'audit** : lecture, filtres période / compte / action (préfixe) / station / issue.

### Une seule logique

- `StationAdminService` et `MediaAdminService` (`Radio.Server.Core.Administration`) : stations, catégories, racines ; `radio-server station
  add`, `category add`, `root add` et `scan` les appellent aussi.
- `StereoToolSettings` : clés et bornes de `stereotool enable / disable / bypass`, reprises par `StereoToolService.SetEnabledAsync`.
- `AdminOperations` (`Radio.Server.Api`) : réglages des piges, test de connexion d'une sortie, textes d'audit (sortie, compte, licence,
  preset, bypass), extraits des points d'entrée de l'API qui les appellent désormais.
- Le reste était déjà partagé : `UserService`, `EncoderProfileService` (sorties, mot de passe `null` = inchangé), `StereoToolService`,
  `AuditService`, `StereoToolUiProxy`.

### Secrets en écriture seule

Mot de passe des sorties, licence Stereo Tool, mots de passe des comptes : champs `password` jamais préremplis (« inchangé » / « inchangée »
quand un secret existe, champ vide = inchangé), jamais réaffichés même après une erreur de saisie ou un test, jamais dans l'audit (la
licence n'y laisse que ses quatre derniers caractères, un mot de passe seulement le fait qu'il change).

### Authentification externe d'un ingress

`GET /api/admin/auth-check` (contrat 1.9) : 200 pour une session d'administrateur valide qui a accès à la station tenue, 401 sinon ; sans
en-tête de contrat, sans corps, `no-store`. Le chart s'en sert pour `stereoToolIngress` (`auth-url` d'ingress-nginx), avec `auth-signin`
vers `/admin/login?rd=…` du même hôte ; `rd` n'est accepté que vers un chemin local (ou une adresse du même hôte, réduite à son chemin).

## Conséquences

- `https://<hôte>/admin` marche dès cette version, par l'ingress des postes, Docker Compose (`https://<machine>:8443/admin`) ou un
  serveur nu. `adminIngress` (deuxième hôte, avec le mandataire Stereo Tool routé) et `stereoToolIngress` restent facultatifs ; le chart
  refuse un `stereoToolIngress` sur un hôte où `/admin` n'est pas routé (la session ne passe pas d'un hôte à l'autre).
- **Contrat 1.9** : ajout de `/api/admin/auth-check` et du 429 de `/api/auth/login`. Aucun point d'entrée des postes ne change ; un poste
  ancien affiche le 429 comme tout refus de connexion.
- Nouvelles variables : `RADIO_MEDIA_ROOT` (chart : `media.mountPath` ; Compose : `/srv/audio`) et `RADIO_STEREOTOOL_UI_URL` (posée par le
  chart avec `stereoToolIngress`). Sans `RADIO_MEDIA_ROOT`, les racines ne s'ajoutent qu'en ligne de commande.
- `radio-server station add` valide désormais le code (lettres, chiffres, `-`, `_`, 32 caractères au plus) à la création ;
  `category add` refuse un code déjà pris (au lieu d'une erreur de base) et une couleur qui n'est pas `#RRGGBB`.
- Les scans lancés depuis le web vivent dans le processus : un redémarrage les interrompt (la ligne `ScanRuns` reste, le scan suivant
  reprend où il faut, les fichiers inchangés étant reconnus).
- La journalisation d'ASP.NET Core avertit une fois, à la création d'une clé de protection des données (tous les 90 jours), qu'elle est
  gardée sans chiffrement : c'est voulu (voir plus haut).
- Limites : pas de suppression de catégorie (règles, horloges et grille y font référence), pas de réglage du port, du retard ni de `-l` de
  Stereo Tool (ligne de commande : le port doit rester celui du chart), pas d'écran pour la programmation, les événements ou la
  médiathèque élément par élément (c'est le poste), état d'antenne détaillé seulement pour la station tenue par le processus consulté.

## Complément du 2026-11-05 : présentation

Refonte de la présentation de toutes les pages. Mêmes adresses, mêmes champs, mêmes gestionnaires, mêmes rôles, même audit, même CSP ; la
seule adresse nouvelle est `POST /admin/theme`. Le mandataire de Stereo Tool n'est pas touché.

### Direction

Un **pont de présélections** : une bande sombre permanente, en haut de chaque page, porte une touche par station, comme les mémoires d'un
tuner : lampe, code, état écrit, triangle s'il y a quelque chose à regarder. La touche choisie est la seule allumée. Sous le pont, une façade qui
suit le thème : aluminium en clair (`#E6E9ED`, panneaux `#F8F9FB`), graphite en sombre (`#1A1D22`, panneaux `#22262C`), volontairement moins noir
que le poste (`#0A0C0F`, retour d'utilisateur : « trop dark »). Même famille que le poste, pas sa copie : Inter, JetBrains Mono pour les heures,
les durées et les codes, grille de 4 px, même sens des couleurs d'état, états écrits en capitales (T12) ; le reste passe en casse normale, en-têtes
de colonnes compris. Pas d'ombre, rayons de 4 et 6 px : des panneaux à bandeau de titre, comme des modules de rack.

### Tableau de bord

La page répond d'abord à « tout va bien ? » : une phrase en titre, reprise dans le titre de l'onglet (« 2 à regarder »). Ensuite une ligne par station,
colonnes alignées comme un conducteur, plutôt qu'une grille de cartes : ça se compare d'un coup d'œil et ça tient avec dix stations. Ce qui va bien
reste discret, ce qui ne va pas se lit sur la ligne. La fiche détaillée n'est montrée que pour une station, choisie par `?station=CODE`
(`IndexModel` devient une `StationPageModel`). Le choix tient dans l'adresse parce que la page se recharge toutes les 30 s : un `<details>` se
refermerait à chaque fois.

Les états viennent de `StationSignal` : état d'antenne et santé pour une station tenue ici, état d'hébergement d'ADR-0049 sinon. Lecture en mémoire,
plus une lecture de la liste des stations par page. Une station qui ne tourne pas montre maintenant son état et sa raison au tableau de bord.

### Thème sans script

La préférence du système par défaut (`prefers-color-scheme`), ou clair / sombre forcé par ce navigateur. Le choix tient dans un **cookie lu par le
serveur** (`radio_theme`, un an, `Path=/admin`, `HttpOnly`, `SameSite=Lax`, sans lien avec le compte), qui pose `data-theme` sur la balise `html`.
Écarté : `localStorage` et un script. Il aurait fallu `script-src 'self'` dans la CSP, et un script bloquant en tête de page contre l'éclair du
mauvais thème, pour trois boutons. Le cookie n'a aucun de ces défauts, marche sur la page de connexion, et ne coûte qu'un rechargement.

`POST /admin/theme` garde le jeton antiforgery, comme tout formulaire, et ne renvoie que vers un chemin sous `/admin`. La page reste ouverte sans
session (la connexion le propose), mais lit la session quand il y en a une : le jeton d'une page ouverte en session est lié au compte.

Les deux blocs du thème sombre (système, forcé) se recopient, faute de chaîne de build. `AdminThemeTests` vérifie qu'ils restent identiques, et que
chaque couple texte / surface atteint **4,5:1** dans les deux thèmes, pastilles teintées, lignes sélectionnées et touches du pont comprises.

### Téléphone et clavier, sans script

- Menu en **tiroir par l'attribut `popover`** sous 900 px : Échap et clic à côté le ferment, le navigateur gère le focus. Un navigateur qui ne connaît
  pas `popover` le montre en haut de page. Touches du pont : un ruban qui défile seul, la touche choisie passée en tête par CSS.
- Un tableau `.table-stack` devient une pile de fiches sous 680 px, chaque valeur précédée du libellé de sa colonne (`data-label`). Les tableaux qui
  n'ont de sens qu'en colonnes (grille 7 × 24, créneaux d'une horloge) défilent dans leur panneau. La page elle-même ne défile jamais en largeur.
- Lien d'évitement, anneau de focus au clavier, `aria-current` sur la touche et l'entrée de menu, `aria-pressed` sur les boutons de thème,
  mouvement réduit respecté, contraste forcé de Windows pris en compte.

### Actions dangereuses

Rouge réservé à ON AIR, rose à la panne et au danger, comme au poste. Une suppression est dans sa propre zone, jamais dans la barre d'enregistrement.
La case de confirmation arme le bouton, qui passe en plein ; non cochée, le serveur refuse et dit quoi faire. Trois actions sans confirmation jusque-là
en demandent une seconde, sans changer leur gestionnaire : retirer la licence Stereo Tool, retirer une racine de scan, abandonner un plan.

### Défaut corrigé

Une case décochée n'envoie aucun champ. `Input.IsEnabled` (sortie) et `RootRecursive` (racine de scan) valaient `true` par défaut : décocher ne faisait
rien. Toutes les autres cases ont été relues, et les tests envoient désormais les formulaires tels que le balisage les décrit (`AdminBrowser.FormFields`).

### Limites

- Changer de thème recharge la page : une saisie en cours est perdue.
- Les pages à rafraîchissement automatique gardent `<meta http-equiv="refresh">` (décision ci-dessus) : Lighthouse le signale, à juste titre, pour qui
  navigue au clavier sur le tableau de bord. Le remplacer demanderait un script.
- Le reste affiché à l'antenne est celui de la dernière lecture, sans décompte entre deux rafraîchissements ; la page écrit l'heure de cette lecture.
- `:has()` (bouton armé) et `popover` demandent un navigateur de 2024 ; plus ancien, le bouton reste en contour et le menu en haut de page.

## Complément du 2026-11-05 : un rechargement automatique n'efface plus une saisie

**Constat.** La médiathèque se rechargeait toutes les 5 s pendant un scan, la page Stations toutes les 3 s pendant qu'une station démarre ou s'arrête : ce qui était en train d'être saisi disparaissait.

**Décision : une page qui porte des champs ne se recharge jamais seule ; le suivi en direct est une vue à part, sans aucun champ.** `?suivi` sur `/admin/mediatheque` et `/admin/stations`. Lancer un scan, créer, activer ou désactiver une station ouvre cette vue : elle se recharge, ne montre que l'avancement et les boutons, et rend la page complète d'elle-même quand plus rien ne bouge. La page normale écrit qu'une opération est en cours et propose « Actualiser » et « Suivre ». Sur Stations, la vue attend 10 s avant de conclure que rien ne bouge : juste après l'action, le gestionnaire n'a pas encore vu le changement. Conversation : le champ de titre facultatif n'est pas montré pendant que l'agent travaille, seul le bouton reste. Le tableau de bord (30 s) n'a pas de champ.

**Écartés.**
- **Un cadre (`<iframe>`) pour l'état** : il faudrait assouplir `frame-ancestors 'none'`, `X-Frame-Options: DENY` et ajouter `frame-src`, pour une seule ligne d'avancement. La CSP est plus précieuse que ce confort.
- **Ne plus rien recharger du tout** : on perdrait le suivi en direct d'un scan de plusieurs heures, qu'on demande justement à voir.
- **Un script** qui suspend le rechargement pendant la saisie : l'administration n'en a aucun (décision ci-dessus).

## Complément du 2026-11-06 : plus de politiques par rôle

`PolicySignedIn`, `PolicyProgrammer`, `PolicyAdmin` et `PolicyServerAdmin` disparaissent ([ADR-0059](0059-droits-par-compte.fr.md)). Chaque page et chaque formulaire déclarent leur droit (`[Need(Perm.X)]`, `[SignedInPage]`, `[PublicPage]`), un filtre unique l'applique, relit le compte en base à chaque page et un test échoue sur une page sans décision. La page **Comptes** remplace le choix du rôle par la grille de droits. `/admin/telecharger` reste ouverte à tout compte connecté.

## Complément du 2026-11-22 : le titrage se règle sur la page Diffusion

**Constat.** Le titrage d'une station (`NowPlayingSettings` : format, natures titrées, texte par défaut, comportement des autres natures) ne
se réglait que par `PUT S/nowplaying` ou `radio-server nowplaying`. Par défaut, seule la musique est titrée : une émission posée dans une
heure libre, de nature « Autre », laissait le titre précédent à l'antenne, sans qu'aucun écran ne montre pourquoi.

**Décision.** Une carte « Titrage » sur `/admin/diffusion`, sous les sorties : format, une case par nature (sauf « Commande » : une commande
s'exécute pendant l'élément à l'antenne sans le remplacer, et `NowPlayingFormatter.Display` ne la titre plus jamais, même quand les
natures non cochées remettent le texte par défaut, sinon une commande à heure fixe effaçait le titre en pleine chanson), texte par défaut, garder ou remplacer le titre sur les natures non cochées, raccourcis « Tout titrer » et « Musique
seule » (boutons d'envoi, l'administration n'a pas de script). Voir la carte suit le droit de la page (`diffusion.sorties`) ; enregistrer
demande en plus `diffusion.encodeurs`, celui de l'API, contrôlé dans le gestionnaire pour qu'un compte qui ne voit pas la page ne puisse pas
poster le formulaire. L'enregistrement ne touche que ces quatre champs : fichiers et webhook, réglables par l'API et la CLI, restent tels
quels. Il va au journal (`nowplaying.save`) et recharge les encodeurs quand ce serveur tient la station ; sinon la relecture de 60 s suffit.
Aucun changement de contrat. La carte reste sur la page des sorties, réservée à
`diffusion.sorties` : un programmateur qui n'a que `diffusion.encodeurs` règle toujours le titrage par l'API ou la CLI. Ouvrir la page
Diffusion à `diffusion.voir` ou `diffusion.encodeurs` exposerait la liste des sorties (hôtes, montages) : à décider à part si le besoin
se présente. Une nature inconnue en base (écrite par un serveur plus récent) est ignorée à la lecture au lieu de faire échouer la page.

**Écartés.**
- **Une page à part** (`/admin/diffusion/titrage`) : un réglage de quatre champs, qui vaut pour toutes les sorties de la station, se lit
  mieux à côté d'elles.
- **Titrer toutes les natures par défaut** : changerait l'antenne des stations existantes sans que personne ne l'ait décidé.
