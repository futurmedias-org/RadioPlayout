# ADR-0058 — Connexion d'applications déclarées par la session de l'administration web (OpenID Connect)

[English](0058-connexion-des-applications-par-la-session-d-administration.md) · **Français**

**Date** : 2026-11-06 · **Statut** : accepté · **Contrat** : inchangé (routes hors de `/api`, aucune API côté poste)

## Contexte

Une radio installe à côté du serveur des applications web qui ont leurs propres comptes (un wiki comme Outline, par exemple). L'exploitant veut qu'on n'y entre qu'en étant connecté à l'administration du serveur, avec les mêmes comptes, et sans mot de passe de plus.

La plupart de ces applications savent déléguer leur connexion à un fournisseur OpenID Connect (OIDC). Le serveur a déjà ce qu'il faut pour en être un : des comptes, une session de navigateur vérifiée à chaque requête (`AdminAuth.ValidateAsync`, ADR-0044), une limitation des tentatives, un journal d'audit. Trois contraintes :

- **Le cookie de session est `SameSite=Strict`.** Sur une navigation venue d'un autre site, il n'arrive pas : le serveur croirait à tort qu'il n'y a pas de session.
- **La page de connexion porte `form-action 'self'`.** Chromium applique cette directive à toute la chaîne de redirections d'un formulaire : après le mot de passe, une redirection vers l'application serait bloquée.
- **Rien de tout cela ne doit toucher l'antenne**, ni son démarrage.

Une bibliothèque de fournisseur complète (IdentityServer, Duende, OpenIddict) apporterait des tables, des migrations et bien plus de surface qu'un flux par code pour quelques applications déclarées par l'exploitant. Le flux tient en quelques centaines de lignes, écrites ici et testées.

## Décisions

### Un fournisseur minimal, seulement s'il y a une déclaration

Sans déclaration, aucune route n'existe, aucune clé n'est créée, rien n'est lu en base. Avec une déclaration :

| Route | Rôle |
|---|---|
| `GET /oidc/authorize` | Le navigateur. Exige la session de l'administration, en connexion chiffrée. |
| `POST /oidc/token` | L'application : le code contre les jetons. |
| `GET` ou `POST /oidc/userinfo` | L'application : l'identité, avec le jeton d'accès. |
| `GET /oidc/jwks` | La clé publique de signature. |
| `GET /.well-known/openid-configuration` | La découverte. |

Hors de `/api` : ni en-tête de contrat, ni jeton des postes. Pas de compression sur `/oidc` (un jeton ne voyage jamais dans une réponse compressée, comme `/api/auth`).

Code d'autorisation seulement : ni implicite, ni mot de passe, ni jeton de renouvellement, ni client public. Secret de l'application obligatoire (`client_secret_basic` ou `client_secret_post`). PKCE accepté s'il est présent, méthode `S256` seulement ; une preuve sans défi est refusée, pour qu'on ne puisse pas retirer PKCE en chemin.

### L'ordre des contrôles sur `authorize`

1. **L'application et son adresse de retour.** Adresse comparée à l'identique à celle déclarée (ni casse, ni barre finale, ni paramètre de plus). Sinon : page d'erreur 400 sur le serveur, **aucune redirection**, audit.
2. **La demande.** Une demande mal formée revient à l'application avec `error` et `state` (`unsupported_response_type`, `invalid_scope`, `request_not_supported`…). `scope` doit contenir `openid`.
3. **La session.** Mêmes contrôles que `ValidateAsync`, puisque c'est elle qui s'exécute : compte actif, mot de passe inchangé, session de moins de 12 h et active depuis moins de 2 h.
4. **Le rôle.** En dessous du rôle minimal déclaré : `access_denied` vers l'application, audit.

`prompt=none` sans session : `login_required`, sans formulaire. `prompt=login` et un `max_age` dépassé : `login_required`, car ce fournisseur ne sait pas refaire une connexion sans fermer celle de l'administration, et ne fait pas semblant de l'avoir refaite. `state` et `nonce` sont rendus tels quels.

### `SameSite=Strict` : une page de relais, pas un cookie de plus

Une navigation venue d'un autre site arrive sans cookie, même pour un compte connecté. Affaiblir le cookie de session (`Lax`) ouvrirait toutes les pages de l'administration aux navigations d'autres sites pour ne servir qu'une route. Un second cookie plus laxiste rouvrirait la même porte.

`authorize` sans cookie rend donc une **page de relais** : `<meta http-equiv="refresh">` vers la même adresse, avec `relais=1`, et un lien de secours. Cette navigation part d'une page du serveur : le navigateur envoie le cookie Strict s'il existe. Sans script, CSP inchangée.

```text
Application ──navigation──► authorize                     (pas de cookie, ou pas de session)
                               │ 200, page de relais
                               ▼
                            authorize?relais=1             (le cookie arrive s'il existe)
                               ├─ session valide ─────────► 302 vers l'application, avec le code
                               └─ pas de session ─────────► /admin/login?rd=authorize?relais=2
                                                               │ formulaire (et étape TOTP)
                                                               ▼
                                                            authorize?relais=2
                                                               │ 200, page de relais
                                                               ▼
                                                            authorize?relais=1 ──► 302 vers l'application
```

`relais=2` existe pour la seconde contrainte : le formulaire de connexion ne doit jamais s'enchaîner en redirections jusqu'à l'application. La page de relais casse la chaîne, le rafraîchissement n'est plus l'envoi d'un formulaire.

**Rien ne boucle tout seul** : la seule façon de repasser par la connexion est un formulaire à remplir. `relais` est un simple marqueur, sans valeur de sécurité : un tiers qui l'ajoute à la main n'obtient que le formulaire de connexion.

Cette page laisse un autre site déclencher `authorize` avec la session de la victime, ce que `SameSite=Strict` empêchait. C'est le fonctionnement normal d'un fournisseur OIDC : le code ne part que vers l'adresse déclarée, et l'application rejette un `state` qu'elle n'a pas émis. Aucune donnée ne revient au site qui a lancé la navigation. La protection reste entière pour tout le reste de l'administration.

Vérifié dans un vrai navigateur Chromium, le 2026-11-06, sur un banc local avec un faux client sur un autre site (`localhost` contre `127.0.0.1`) : un clic depuis l'autre site arrive sans cookie, la page de relais le fait repartir avec, le code revient sans mot de passe. Sans session, on arrive au formulaire de connexion. Un formulaire `form-action 'self'` qui redirige directement vers un autre site est bien bloqué (`violates the following Content Security Policy directive: "form-action 'self'"`) ; le même avec une page intermédiaire passe. Firefox et Safari n'ont pas été essayés : le lien « Continuer » de la page de relais reste un secours dans tout navigateur, car un clic sur un lien de même origine porte toujours le cookie.

### Code et jeton d'accès : en mémoire, à usage court

- **Code** : aléatoire, 60 s, usage unique, lié à l'application, à l'adresse de retour et à l'empreinte du mot de passe. Un second usage échoue et retire le jeton déjà délivré (RFC 6749, 4.1.2). Une application, une adresse ou une preuve PKCE fausses brûlent le code : il a fuité.
- **Jeton d'accès** : opaque (32 octets aléatoires, aucun contenu), 5 minutes par défaut (`RADIO_OIDC_ACCESS_TOKEN_MINUTES`, de 1 à 720, soit la durée maximale d'une session). Pas de jeton de renouvellement.
- En mémoire, gardés par leur empreinte SHA-256, 20 000 au plus. Un redémarrage les perd : l'application refait la connexion. Pas de table, pas de migration.
- `token` et `userinfo` **relisent le compte à chaque appel** : désactivé, supprimé, mot de passe changé ou rôle retiré, et c'est fini.

Conséquence voulue : une application qui revérifie son jeton sur `userinfo` après son expiration perd sa session et doit repasser par `authorize`, donc par la session de l'administration. Voir « Une session déjà ouverte ».

### `id_token`

JWT RS256 (l'algorithme que tout client OIDC doit connaître), `iss`, `sub`, `aud`, `azp`, `iat`, `exp`, `auth_time`, `nonce` s'il a été donné, et les revendications des scopes accordés. Clé RSA 2048 créée à la première demande, gardée en base (`ServerSettings`, `oidc.signing.rsa`), publiée sur `/oidc/jwks`. Elle n'est pas chiffrée, comme le secret des jetons des postes et les clés de protection des données : la clé de chiffrement serait dans la même base (mêmes raisons qu'ADR-0041 et ADR-0053). Une base coupée au démarrage n'empêche rien : elle n'est lue qu'au premier besoin. Pas de rotation automatique : supprimer la ligne et relancer le serveur en crée une autre.

`iss` vient de la configuration, jamais de l'en-tête `Host` de la requête.

### L'identité

| Revendication | Scope | Valeur |
|---|---|---|
| `sub` | `openid` | Le numéro du compte, jamais réattribué. |
| `name` | `profile` | Le nom affiché, sinon l'identifiant. |
| `preferred_username` | `profile` | L'identifiant. |
| `email` | `email` | `<identifiant>@<domaine réglé>`. |

**Les comptes de ce produit n'ont pas d'adresse de courriel** (`UserRow`), or beaucoup d'applications en exigent une. L'adresse est donc **synthétique** : aucun courrier n'y arrive, elle ne sert que d'identifiant stable. L'identifiant en minuscules si c'est déjà une partie locale correcte (`julie`). Sinon lettres sans accent, le reste en tirets, suivi de `+<numéro du compte>` : `Éric` donne `eric+12`, et le signe `+` ne vient jamais du premier cas, donc deux comptes ne se confondent pas.

`email_verified` n'est **jamais** affirmé : personne n'a vérifié cette adresse. C'est aussi une sûreté : une application qui rattache les comptes par adresse vérifiée ne donnera pas à un compte recréé sous le même identifiant les données de l'ancien (`sub` différent, adresse non vérifiée : refus).

### Déclaration et secrets

Par la configuration, jamais dans le code : `RADIO_OIDC_CLIENTS` (JSON : identifiant, adresse de retour, fichier du secret, rôle minimal, libellé, adresse du menu), `RADIO_OIDC_ISSUER`, `RADIO_OIDC_EMAIL_DOMAIN`. Chart : `oidc.*`, secret par `existingSecret`.

**Le secret est un fichier relu à chaque échange** : avec un Secret monté, le changer ne demande pas de relancer le serveur, donc pas de coupure d'antenne. Comparaison à temps constant sur les empreintes, avec le même travail pour une application inconnue. Un fichier illisible, vide ou de moins de 16 caractères ne laisse entrer personne, et le journal le dit (le chemin, jamais le contenu).

**Une déclaration fausse ne bloque jamais le démarrage** : une ligne au journal, l'application fautive (ou le module entier si l'émetteur ou le domaine sont faux) reste éteinte. Un rôle illisible écarte l'application : il ne devient jamais « tout le monde ».

Déclarer ou modifier une application change la ConfigMap, donc relance le pod (quelques secondes hors antenne, comme tout changement de configuration du chart). Le secret, non.

### Transport

`authorize` n'est jamais servi en clair depuis le réseau (mêmes en-têtes et même page que `/admin`) : il porte le cookie de session. `token` et `userinfo` exigent une connexion chiffrée ou locale, **sauf si l'exploitant accepte le clair** (`RADIO_OIDC_PLAIN_BACKCHANNEL=true`) : une application voisine dans le même cluster appelle le port http du Service, sur le réseau des pods, et n'a pas à faire confiance au certificat auto-signé du serveur (ADR-0039). Sans cette valeur, elle aurait à embarquer ce certificat, et à le suivre s'il change. C'est un choix explicite, éteint par défaut. Le navigateur, lui, ne passe jamais en clair vers le serveur.

### Limitation, audit, journal

- **`token`** : `LoginThrottle` à part, 10 échecs par application et par adresse, 30 par adresse, en 15 minutes, puis 15 minutes de 429 sans regarder le secret. Pas de blocage pour toutes les adresses : un tiers ne peut pas fermer la porte à l'application.
- **Audit** : `oidc.connexion` (accordée ou refusée, compte, application, raison), `oidc.jeton` (échecs d'échange). Ni jeton, ni code, ni secret, ni adresse fournie par le demandeur.
- **Journal** : les redirections sont posées à la main (`Results.Redirect` écrit son adresse au journal, et celle-ci porte le code). Un test vérifie sur le journal complet, niveau Trace, qu'aucun code, jeton ni secret n'y figure.

### Rien ne touche l'antenne

Aucune tâche de fond, aucune ressource partagée avec l'antenne : le module ne s'exécute que dans une requête HTTP, comme une page de l'administration. Toute exception devient une réponse d'erreur et une ligne de journal. Rien n'est lu en base au démarrage.

### Une session déjà ouverte

**Le fournisseur ne ferme pas une session déjà ouverte par une application** : il n'a aucun moyen de la joindre. Ce qui se passe ensuite dépend de l'application. Il ne peut que refuser ce qu'elle lui demande : `authorize` et `userinfo`. Chaque application doit donc être regardée à sa déclaration, et cette durée dite à l'exploitant.

Exemple : Outline 1.12.0. Sa session dure 3 mois, en dur, sans réglage. Une tâche relit `userinfo` au chargement d'une page, à partir d'une heure après la connexion, avec le jeton obtenu à la connexion. Avec un jeton court, ce jeton a expiré : il perd sa session à la première vérification, et repasse par `authorize`. En pratique, sa session suit donc celle de l'administration, à une heure près, tant que l'onglet est rechargé.

## Conséquences

- Route `/oidc/*` et `/.well-known/openid-configuration` à publier si l'administration passe par un ingress dédié (`adminIngress` ne route que `/admin`) ; l'ingress des postes les publie déjà.
- Groupe « Applications » dans le menu de l'administration, pour les comptes qui ont le rôle requis et les applications qui déclarent une adresse (`url`).
- Une application voisine qui appelle le port http doit être ouverte par `networkPolicy.extraIngress`.
- Un redémarrage du serveur invalide les codes et jetons en cours : une connexion en cours de route échoue, et se refait.
- Avec un pod par station (ADR-0042), codes et jetons sont propres au pod : `authorize` et `token` doivent aller au même.

## Hors périmètre

- **Jeton de renouvellement**, flux implicite et client public (pas de secret). La connexion repasse par la session de l'administration, c'est le but.
- **Déconnexion pilotée par le fournisseur** (back-channel logout, `end_session_endpoint`). Pas utile tant que les applications visées ne la prennent pas en charge.
- **Écran de consentement** : les applications sont déclarées par l'exploitant, et pas par des tiers.
- **`POST` sur `authorize`**, paramètres `request`, `request_uri` et `claims` : refusés ou ignorés, annoncés comme tels par la découverte quand elle le prévoit.

## Complément du 2026-11-06 : un droit par application

Le rôle minimal est remplacé par le droit `applications.<id>`, joker `applications.*` possible ([ADR-0059](0059-droits-par-compte.fr.md)). `minRole` reste lu pour qu'une mise à jour n'ouvre rien de plus : sa valeur s'ajoute au droit, par l'ancien rôle déduit, avec un avertissement au journal. Aucune valeur n'a à changer ; les comptes d'avant la mise à jour ont reçu `applications.*`, un compte créé depuis reçoit le droit sur sa page.
