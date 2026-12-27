# ADR-0056 — Double authentification : un code par téléphone aux connexions par mot de passe, jamais sur une session ouverte

[English](0056-double-authentification.md) · **Français**

**Date** : 2026-11-06 · **Statut** : accepté · **Origine** : « Rajouter du TOTP à la première connexion avec les instructions ». **Contrat** : 1.20 (mineur). **Liens** : ADR-0016 (comptes, jetons,
renouvellement), ADR-0044 (administration web, limitation des tentatives), ADR-0051 (secours en lecture seule), ADR-0055 (une version du poste attend son serveur), ADR-0057 (`ServerSecretBox`).

## Contexte
- Le poste et l'administration web partagent les mêmes comptes, protégés par un mot de passe seul (PBKDF2, limitation partagée, ADR-0044). Ces comptes pilotent une antenne.
- **Un poste à l'antenne ne doit jamais être coupé.** Son jeton de session vit 12 h, se renouvelle tout seul (`/api/auth/refresh`) et se reprend au démarrage. Rien de cela ne doit dépendre d'un
  téléphone, ni un jour de panne, ni à 3 h du matin.
- Comment le dépôt protège ses secrets : le secret des jetons, les clés de protection des données et les adresses de webhooks sont en clair en base (« la base est le coffre », `DbXmlRepository`). ADR-0057, écrit
  en même temps, a introduit `ServerSecretBox`, avec une clé hors de la base : c'est le modèle suivi ici.
- Produit loué à plusieurs radios : rien de propre à une station ou à un déploiement.

## Décisions

### Seules les connexions par mot de passe sont concernées
Un mot de passe bon ne donne plus de session : il donne l'étape suivante. Jetons existants, reprise, renouvellement, WebSocket, session web ouverte : aucune de ces routes ne regarde le second
facteur. Une réinitialisation ne coupe rien non plus. Un poste dont la session a expiré se reconnecte par le mot de passe puis le code ; l'écran du poste sait le faire sur le client de l'antenne ouverte
(`ConnectViewModel.ForReconnect`), le studio local continue alors de jouer. Dans le nouveau poste, un bandeau propose « Se reconnecter » dès que le serveur refuse le jeton, et cet écran s'ouvre à côté de l'antenne,
sans fermer la session ni couper l'audio .

### Deux étapes, avec un jeton court qui n'ouvre rien
`POST /api/auth/login` répond **403** avec `code` `totp_required` ou `totp_enrollment_required` et un jeton de deuxième étape (`challenge`). L'administration web pose le même jeton dans un cookie
`radio_2fa` (HttpOnly, SameSite=Strict, chemin `/admin/login`) et redirige vers `/admin/login/code` ou `/admin/login/enrolement`. Aucun cookie `radio_admin`, aucun jeton porteur avant le code. Le chemin
de retour (`rd`) traverse ces pages : une application déclarée (ADR-0058, `/oidc/authorize`) n'obtient rien avant le code, et son retour aboutit ensuite.

Le jeton : deux segments signés HMAC-SHA-256 avec une clé dérivée à part (HKDF). Il ne peut donc pas passer pour un jeton porteur (trois segments, autre clé), ni l'inverse. Il porte le compte,
l'étape, l'empreinte du mot de passe (le changer le rend caduc), un nonce et sa fin : **5 min** pour saisir un code, **20 min** pour un enrôlement (installer une appli prend du temps).

**Pas de remise à zéro des échecs au bon mot de passe.** Le limiteur (`LoginThrottle`) n'oublie les échecs qu'une fois le code accepté : sinon, qui connaît le mot de passe essaierait des codes sans
limite en se reconnectant tous les quatre essais. `LastLoginUtc` et la ligne d'audit `login` n'arrivent aussi qu'à la fin.

### RFC 6238, avec anti-rejeu en base
SHA-1, pas de 30 s, 6 chiffres : c'est ce que toutes les applis comprennent (Google Authenticator ignore le reste), et HMAC-SHA-1 reste sûr ici. Tolérance d'un pas de chaque côté. Comparaison à temps
constant, tous les pas comparés. Dernier pas accepté en base (`UserTotp.LastStep`), mis à jour par un `UPDATE … WHERE LastStep < pas` : de deux requêtes simultanées, y compris sur deux processus, une
seule passe. Le code qui confirme l'enrôlement consomme son pas. Un rejeu compte comme un échec dans le limiteur, mais il est dit à l'écran (« ce code vient déjà de servir ») : deux connexions dans
les mêmes 30 s arrivent à des gens honnêtes.

### Secret chiffré au repos : `ServerSecretBox`, clé hors de la base
`UserTotp.SecretProtected` passe par `ServerSecretBox` (ADR-0057) : AES-256-GCM, format `v1.nonce.tag.chiffre`, le compte dans le but du chiffrement (une ligne copiée sur un autre compte ne se déchiffre pas). La clé est
`RADIO_SECRETS_KEY`, sinon le fichier `secrets.key` tiré au sort dans `RADIO_TLS_DIR`. Le secret n'est rendu que pendant un enrôlement non confirmé, jamais après.

**Écarté : une clé dérivée de `RADIO_API_SECRET`**, la première version de cet ADR. Ce secret est gardé en base par défaut : une copie de la base aurait donné à la fois le secret chiffré et de quoi le déchiffrer.

Ce que ce chiffrement protège vraiment : une copie de la base seule ne donne pas les secrets des téléphones. La base **et** le volume (ou la variable), si : c'est pourquoi la clé se sauvegarde à part. Il ne ferme pas une
autre porte, qui existait avant lui : sans `RADIO_API_SECRET`, qui lit la base peut forger un jeton porteur et un cookie d'administration pour le serveur en service, sans passer par le code. Un déploiement qui veut fermer
aussi celle-là fixe `RADIO_API_SECRET` (chart : `api.secret.existingSecret`). Le jeton court de la deuxième étape reste signé avec une clé dérivée de ce secret : il ne vit que quelques minutes et n'est pas gardé.

**Si la clé est perdue ou change** (volume perdu, base restaurée ailleurs, `RADIO_SECRETS_KEY` remplacée) : les secrets ne se déchiffrent plus, aucun compte ne peut plus valider son code. Le serveur **refuse** (409
`totp_unreadable`, ligne d'audit, avertissement au journal) : jamais d'entrée sans vérification, jamais de réenrôlement automatique, qui donnerait la main à quiconque connaît le mot de passe. Les codes de secours passent encore
(ils ne dépendent pas de la clé). Réparer : `radio-server user totp-reset <compte>`, qui n'a pas besoin de la clé, ou la page du compte depuis un administrateur entré par un code de secours ; chaque compte relie alors de
nouveau son téléphone, sous la nouvelle clé. Pendant l'opération, `RADIO_TOTP=off` laisse entrer au mot de passe seul.

**Sans aucune clé utilisable** (dossier en lecture seule, `RADIO_SECRETS_KEY` trop courte) : `ServerSecretBox` refuse d'écrire, rien ne part en clair. Personne ne peut relier de téléphone (503 `totp_key_unavailable`, message à
l'écran) ni valider un code, seuls les codes de secours passent ; le journal le dit en erreur dès le démarrage. Les sessions ouvertes et l'antenne n'en souffrent pas. Issue : corriger la clé, ou `RADIO_TOTP=off`.

**Plusieurs processus `run` sur une même base** (plusieurs releases du chart) : ils doivent partager la clé (`RADIO_SECRETS_KEY`, chart : `secretsKey.existingSecret`, le même Secret partout). Chacun avec son propre `secrets.key`,
un téléphone relié par l'un serait refusé par l'autre. Même chose sur un volume non persistant, où le fichier se perd à chaque redémarrage : les notes du chart le signalent. **Le flux de secours n'en a pas besoin** : il ne lit
ni ces tables ni la clé, et le chart ne la lui donne pas.

### L'enrôlement n'est effectif qu'au premier code, et le titulaire garde la main
Une ligne sans `ConfirmedAtUtc` n'a aucun effet : le compte n'entre toujours pas. Le même jeton rend le même secret (recharger la page garde le QR code), une nouvelle connexion par mot de passe en tire
un autre et rend l'ancien jeton caduc (nonce `EnrollNonce`). Quelqu'un qui connaîtrait le mot de passe et aurait lancé un enrôlement avant le titulaire ne connaît donc pas le secret que celui-ci
confirmera. **Écarté** : réutiliser le secret en attente pour éviter une ligne en double dans l'appli ; c'est exactement cette attaque. L'écran dit de supprimer l'ancienne ligne.

**Reste possible** : un voleur de mot de passe qui enrôle le premier s'approprie le compte. C'est inhérent à un enrôlement à la première connexion. L'audit le montre (`totp.enroll`, adresse), le
titulaire se retrouve dehors et le signale, l'administrateur réinitialise.

### Codes de secours
Dix codes de 16 caractères (80 bits, base32 de Crockford, saisie tolérante : minuscules, sans tirets, O pour 0, I ou L pour 1), montrés une seule fois, empreintes SHA-256 liées au compte, usage unique
par un `UPDATE … WHERE UsedAtUtc IS NULL`. **Écarté** : PBKDF2 comme pour les mots de passe. À 80 bits, une recherche exhaustive est hors de portée ; dix PBKDF2 à chaque essai pèseraient sur un serveur
d'antenne pour rien. « Mon compte » montre ce qu'il reste et en génère de nouveaux, sur présentation d'un code frais. Rejouer la page qui les affiche ne les réaffiche pas : ils ne sont dans aucun cookie.

### Perte du téléphone
Dans l'ordre : un code de secours ; un administrateur, page Comptes (case à cocher, audit `totp.reset`) ; `radio-server user totp-reset <compte>` pour le dernier administrateur enfermé dehors (sur le
serveur, audit `totp.reset`). Le compte se réenrôle à sa prochaine connexion. **Écarté** : un point d'entrée d'API pour la réinitialisation, personne ne s'en servirait aujourd'hui ; l'écran
Paramètres › Comptes du poste ne la propose pas, elle se fait dans l'administration web.

### Issue de secours : `RADIO_TOTP=off`
Tout le serveur repasse au mot de passe seul, enrôlements gardés ; `on` les retrouve tels quels. Le chart l'expose par `api.totp.enabled` (vrai par défaut). Valeur inconnue : le démarrage s'arrête, une
faute de frappe ne doit ni ouvrir ni fermer un serveur en silence. Sur l'objet `ApiOptions`, le défaut est éteint, comme TLS (tests, hôtes embarqués) ; `radio-server run` l'active.

### Contrat 1.20 et postes anciens
Ajouts : `ApiErrorDto.Challenge`, `LoginResponse.RecoveryCodesLeft`, `ApiErrorCodes` (`totp_required`, `totp_enrollment_required`, `totp_invalid`, `totp_replayed`, `totp_challenge_expired`,
`totp_unreadable`, `totp_key_unavailable`), `POST /api/auth/totp/verify`, `/enroll`, `/enroll/confirm`.

Un poste qui annonce moins de 1.20, après le **bon** mot de passe seulement, reçoit **426** : tous les postes lisent déjà ce statut comme « mettez-vous à jour » (écran de connexion, reconnexion), et un
poste installé télécharge alors la version de son serveur (ADR-0037). **Écarté** : un 403 lisible, qui aurait laissé l'opérateur devant « connexion refusée » sans rien déclencher. Jeton et
renouvellement de ce poste continuent sans changement. Ordre de déploiement : le serveur d'abord ; le poste 1.20 l'attend de lui-même (ADR-0055).

### Tables à part, migration simple
`UserTotp` et `UserRecoveryCodes`, supprimées en cascade avec le compte. `UserRow` ne porte jamais le secret : il reste lu partout (jetons, pages) sans le transporter. Le secours (ADR-0051) ne lit ni ces
tables ni `Users` ; un processus d'une version précédente sur la même base, pendant une mise à jour, ignore ces tables. Migration `UserTotp` sur MariaDB, `CREATE TABLE IF NOT EXISTS` sur une base SQLite
existante.

### Les mêmes mots partout
Les textes sont dans `Radio.Contracts.TotpGuide`, partagés par le poste et l'administration web : phrases courtes, le mot « TOTP » n'apparaît pas à l'écran. QR code rendu côté serveur (QRCoder, MIT) : le
poste reçoit la matrice et la dessine (aucune dépendance de plus sur un poste en Native AOT) ; le web la pose en SVG par attributs (CSP sans style en ligne), noir sur blanc quel que soit le thème, avec les
quatre modules de marge de la norme.

## Conséquences
- **À la prochaine connexion par mot de passe**, chaque compte existant relie son téléphone. Les sessions ouvertes n'en voient rien.
- Un script qui se connecte par mot de passe doit franchir le code, ou garder un jeton et le renouveler. Pas de compte de service exempté : `RADIO_TOTP` vaut pour tout le serveur.
- Limitation par couple adresse + compte, comme le mot de passe (pas de blocage d'un compte toutes adresses confondues, ADR-0044). Une attaque répartie, avec le mot de passe, garde 5 essais par adresse et
  par quart d'heure, à trois chances sur un million l'essai.
- Une horloge de téléphone très décalée échoue : l'écran dit de mettre l'heure en automatique. Une horloge de serveur très décalée ferait échouer tout le monde : `RADIO_TOTP=off`, et NTP.

## Ce qui a été joué
Algorithme contre les vecteurs des RFC 6238, 4226 et 4648. Parcours complets sur Kestrel réel : API (`TotpApiTests`) et administration avec cookies et jetons antiforgery (`TotpAdminWebTests`), migration et
requêtes simultanées sur MariaDB réelle (`TotpMariaDbTests`), clé de chiffrement perdue, changée ou absente, poste 1.19, sessions existantes (`ApiClient` réel : reprise, renouvellement), retour d'une application déclarée à travers
les deux étapes (`OidcTotpTests`). Poste en headless ; le vrai écran de connexion du poste contre un vrai `radio-server` sur SQLite (`LiveServerSecondFactorTests`, même dépôt).

**Non joué** : un vrai téléphone qui scanne le QR code (matrice vérifiée, pas le scan), Kubernetes (`helm template` seulement), une vraie mise à jour glissante avec un ancien poste en production.

## Complément du 2026-11-07 — « Rester connecté », « Se déconnecter », code redemandé toutes les 2 heures (contrat 1.23)

Demande de l'exploitant : « Option "Rester connecté" sur le logiciel, et donc ajout d'un bouton pour se déconnecter. TOTP toutes les 2 heures ». Côté poste : complément du 2026-11-07 de l'ADR-0016.

### Une session par connexion, nommée dans le jeton
Le jeton porteur reste sans état (HS256, 12 h, renouvellement glissant) ; il porte désormais `sid`, l'identifiant d'une ligne `ApiSessions` ouverte à chaque connexion aboutie : dernier code du téléphone accepté, empreinte du jeton de renouvellement, empreinte du mot de passe à l'ouverture, fin. L'état d'une session se relit en base au plus une fois par 30 s et par session (comme les droits, ADR-0059), tout de suite dans ce processus après un code ou une déconnexion. Base injoignable : le dernier état connu, sinon la session vit ; l'antenne ne dépend jamais de la base. Un `sid` inconnu (base restaurée, ligne nettoyée) vaut un jeton sans session. Les sessions terminées, expirées ou abandonnées quittent la base après 14 jours. L'administration web garde sa session par cookie, inchangée.

### « Rester connecté » : un jeton de renouvellement, jamais le mot de passe
`remember: true` à la connexion rend `renewalToken` (`rs1.<session>.<secret>`, 256 bits), cette seule fois ; le serveur n'en garde que l'empreinte SHA-256. Au démarrage suivant, `POST /api/auth/resume` rouvre la **même** session, sans mot de passe, et repousse son échéance d'une durée pleine (`RADIO_SESSION_REMEMBER`, 30 jours sans reprise par défaut). Refus (`401 session_ended`, audité avec la raison) : jeton inconnu ou expiré, session terminée, compte supprimé ou désactivé, **mot de passe changé** depuis l'ouverture, plus de téléphone relié, « Rester connecté » éteint (`RADIO_SESSION_REMEMBER=off` : aucun jeton n'est tiré, ceux qui existent ne valent plus).
- **Le code n'est pas contourné** : une reprise dont le code est dû répond `403 totp_session_required` et ne rouvre qu'avec lui. Un jeton de renouvellement volé ne donne donc rien au-delà de l'échéance de la session.
- **Écarté** : la rotation du jeton à chaque reprise. Un poste qui s'arrête entre la réponse et l'écriture de son fichier perdrait sa session ; la détection de réutilisation n'arrête pas un voleur qui agit pendant que le poste est éteint. Le jeton se termine par « Se déconnecter », le mot de passe changé, le compte désactivé.
- **Écarté** : limiter les essais de jetons inconnus. 256 bits ne se devinent pas, et un poste qui présente un jeton expiré n'est pas une attaque : il ne doit pas bloquer les autres postes de son adresse.

### « Se déconnecter » termine la session sur le serveur
`POST /api/auth/logout` (public : le jeton porteur, ou le jeton de renouvellement quand le porteur a expiré) termine la session : plus aucun droit pour ses jetons (le WebSocket est fermé à sa revue suivante), plus de renouvellement (`401 session_ended`), plus de reprise. Toujours `204`. **Le serveur continue l'antenne** : le poste qui la tient en studio local la rend d'abord (`control/release`, après confirmation sur le poste). Un jeton de renouvellement faux ne termine rien.

### Le code toutes les 2 heures, sans jamais couper l'antenne
`RADIO_TOTP_REVERIFY` (`2h` pour `radio-server run`, de 5 min à 7 jours, `off` ; éteint par défaut sur `ApiOptions`, comme `Totp`) : le code se compte depuis le dernier code accepté pour la session, jamais le mot de passe. Chaque réponse de connexion dit l'échéance (`secondFactorDueUtc`) et l'intervalle (`secondFactorMinutes`), pour que le poste le demande à l'heure dite. Passé l'échéance, la session est **à confirmer** :
- **ni coupée, ni expirée** : `/api/auth/refresh` répond toujours 200, le WebSocket reste ouvert ;
- elle **regarde** : ses droits se réduisent aux lectures de l'ancien observateur (`Perm.KeptWhileCodeDue` : antenne, médiathèque et écoute, programmation, voix, cartwall, diffusion, traitement), station par station, refus compris, jamais plus que le compte (`AccountAccess.Within`) ; le WebSocket le dit au poste par son message « access », ses boutons suivent ;
- elle **garde l'antenne qu'elle tient** : le bail se renouvelle, le prochain titre se télécharge, ce qui a été joué se note, par le mécanisme de l'ADR-0059 (`Perm.KeptWhileOnAir`, détenteur du bail) ; prendre l'antenne attend le code ;
- tout autre geste répond `403 totp_session_required`, avec le droit en jeu : le droit n'est pas retiré, il revient avec le code (`POST /api/auth/totp/session`, 6 chiffres ou code de secours, même limitation et même anti-rejeu qu'à la connexion). Un vrai droit manquant reste `permission_denied`.

**Écarté : refuser `/api/auth/refresh` avec le jeton court de deuxième étape** (première idée). Le jeton porteur aurait vécu jusqu'à 12 h après l'échéance avec tous ses droits, puis serait mort : un poste en studio local sans personne devant à 3 h du matin aurait perdu son battement, et le serveur aurait repris l'antenne. Réduire les droits ferme les gestes dès l'échéance et laisse l'antenne en dehors. **Écarté aussi** : couper le jeton porteur à l'échéance (même effet sur le battement) ; un verrou d'écran du seul poste (rien n'empêcherait un autre client de jouer les gestes) ; redemander le mot de passe.
- **Jeton d'un serveur précédent** (sans `sid`, poste ouvert pendant la mise à jour) : son échéance part de son émission ; au renouvellement, il reçoit une session avec la même échéance. Un poste ouvert ne gagne pas 2 heures neuves en traversant la mise à jour.
- **Session ouverte sans code** (`RADIO_TOTP=off` à ce moment), puis exigence rallumée : l'échéance part de l'ouverture de la session.
- **Plus de téléphone relié** (réinitialisé par un administrateur) : le code ne peut pas venir ; `409 totp_enrollment_required`, le poste repasse par le mot de passe, qui mène à relier le nouveau téléphone.
- **Poste de moins de 1.23** : rien ne change à la connexion ; passé l'échéance, il lit `403` et le texte en clair (« Le serveur attend le code de votre téléphone… »), garde son antenne et son affichage, et retrouve ses gestes en se reconnectant (mot de passe et code). D'où l'ordre de déploiement : le serveur et le poste 1.23 ensemble, ou `RADIO_TOTP_REVERIFY=off` le temps que les postes se mettent à jour (ADR-0055).

### Complément du 2026-11-08 : retour des droits et trace des refus

Un poste qui ne redemandait pas le code après un changement d'antenne restait « sans aucune action » (corrigé côté poste), et le serveur n'en gardait aucune trace. Deux ajouts :
- **Le WebSocket redit les droits à l'ouverture** : le message `access` part au premier passage de la revue des droits (ADR-0059), puis à chaque changement. Un socket rouvert entre l'échéance du code et sa saisie (mise en veille, coupure) ne redisait jamais que les droits étaient revenus : les boutons restaient gris après le code. Un poste qui le reçoit sans changement ne fait que relire ses boutons.
- **Les refus « code requis » vont au journal** : quand la barrière refuse un geste parce que la session attend le code (`403 totp_session_required`), une ligne `session.code_due` (échec, compte, droit en jeu, station, méthode et chemin) est écrite, **une au plus par session toutes les 5 minutes** : un poste bloqué qui insiste ne remplit pas le journal. La reprise au démarrage qui demande le code (`POST /api/auth/resume`) n'y va pas : c'est le chemin normal. Le journal ne fait jamais échouer le refus.
- **Écarté** : journaliser chaque refus (un poste qui réessaie en boucle remplirait la table), ou seulement compter les refus dans une métrique (on veut savoir qui, quand et sur quel geste).

### Ce qui a été joué
API réelle sur Kestrel et SQLite (`SessionApiTests`) : rester connecté et reprise sans mot de passe (empreinte seule en base, jetons forgés refusés), code dû à la reprise (refus, mauvais code, anti-rejeu), session à confirmer qui lit, se renouvelle et ne change rien jusqu'au code (refus lisible par un poste 1.22), plus de téléphone relié, exigence éteinte, jeton d'un serveur précédent, déconnexion par le jeton porteur et par le jeton de renouvellement, mot de passe changé, compte désactivé, « Rester connecté » éteint, expiration du jeton de renouvellement ; **un poste en studio local dont le code est dû** (FFmpeg réel) : bail renouvelé, fichier, état, as-run, commandes et prise d'antenne refusées, code rendu sans mot de passe. Règles hors serveur (`SessionRulesTests`) : lecture des durées, droits gardés station par station. Chart rendu par `helm template` (valeurs et schéma). **Non joué** : un vrai téléphone, plusieurs processus réels sur MariaDB, une vraie mise à jour avec des postes 1.22 ouverts.
