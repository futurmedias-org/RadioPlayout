# ADR-0059 — Droits par compte : plus de rôle fixe, des règles par catégorie et par station

[English](0059-droits-par-compte.md) · **Français**

**Date** : 2026-11-06 · **Statut** : accepté · **Origine** : « Pour les utilisateurs, pas de role animateur etcc mais du IAM granulaire par catégorie ». **Contrat** : 1.21 (mineur). **Liens** : ADR-0016 (comptes, jetons), ADR-0044 (administration web), ADR-0051 (secours), ADR-0056 (code par téléphone, inchangé), ADR-0058 (applications déclarées).

## Contexte
- Quatre rôles cumulatifs (Observer, Host, Programmer, Admin) et une liste de stations par compte décidaient de tout, dans 150 routes, 26 pages, les commandes d'antenne, l'OIDC. Une radio ne pouvait pas dire « écoute les piges mais ne les télécharge pas » ou « pilote mais ne force pas l'antenne ».
- **Compris comme des droits par catégorie de fonctions** (antenne, médiathèque, programmation, piges, comptes, serveur…), pas par catégorie de médias. Si la demande visait les catégories de la médiathèque, c'est un autre chantier : le modèle des règles l'accueillerait sans changer la vérification.
- Un jeton de poste vit 12 h et portait le rôle : retirer un droit ne se voyait qu'à son renouvellement. Un compte supprimé gardait ses droits jusque-là.
- **Un poste à l'antenne ne doit jamais être coupé.** Le flux de secours et un retour arrière d'image lisent la même base.
- Produit loué à plusieurs radios : rien de propre à une station ou à un client.

## Décisions

### Un catalogue en code, des règles par compte
`src/Shared/Radio.Contracts/Permissions.cs`, partagé par le serveur et le poste : 62 droits en 13 catégories, tirés des routes et des pages, avec libellés et explications en français courant. Un code ne change jamais. Catégorie de plus, dynamique : `applications.<id>`.

Une règle : motif (code exact, `categorie.*` ou `*`), station (aucune : toutes), refus ou autorisation. Table `UserPermissions`, à part : une image plus ancienne l'ignore. **Refusé par défaut, un refus qui s'applique gagne toujours**, quelle que soit sa portée. Un droit est par station ou de tout le serveur ; une règle de station sur un droit de tout le serveur est refusée, un motif inconnu aussi : une faute de frappe ne passe jamais pour une règle qui ne fait rien.

`AccountAccess` est la seule évaluation : le serveur décide avec, le poste règle ses boutons avec.

**`AllowedStations` disparaît comme notion** : une station existe pour un compte s'il y a au moins un droit. La colonne reste, voir plus bas.

### Super administrateur
Colonne `Users.IsSuperAdmin` : contourne tout, même un refus. Seul un super administrateur l'accorde, et seul il modifie, réinitialise ou supprime un autre super administrateur. Il en reste toujours au moins un actif : le compte se fait **sous un verrou**, une écriture sur une ligne fixe de `ServerSettings` en tête de chaque transaction de compte (verrou de ligne sur MariaDB, verrou d'écriture sur SQLite). Deux requêtes simultanées, y compris sur deux processus, passent l'une après l'autre. Une base sans super administrateur (uniquement d'anciens administrateurs limités) le signale au journal au démarrage : `radio-server user set <compte> --super`.

### On n'accorde que ce qu'on détient
La garde compare les **droits effectifs**, pas les lignes : retirer un refus accorde autant qu'ajouter une autorisation ; un joker vaut tout ce qu'il couvre ; un droit pour toutes les stations demande de le détenir partout. Ce que le compte avait déjà ne compte pas. Retirer et refuser restent libres. On ne change pas ses propres droits : personne ne s'enferme dehors par mégarde. Réinitialiser le mot de passe d'un compte plus large que soi est refusé. Chaque nature de changement a son droit (`comptes.creer`, `.modifier`, `.droits`, `.securite`, `.supprimer`). La ligne de commande, qui a déjà la main sur le serveur, ne passe que par la règle du dernier super administrateur.

**Écart assumé avec « aucun droit perdu »** : un ancien administrateur limité à une station gérait tous les comptes et pouvait se donner tout le serveur (il effaçait ses stations autorisées). Il garde `comptes.*`, mais la garde l'en empêche désormais. C'est le seul droit retiré, et c'est le but.

### Un seul point de vérification, une décision par route
- **Chaque route déclare sa décision à côté de son code** : `.OnStation(Perm.X)`, `.OnAnyStation`, `.OnServer`, `.SignedIn("raison")`, `.Public("raison")`, `.InHandler("raison")`, `.OwnCredential("raison")`. `AccessGate`, dans le pipeline, l'applique. Route sans décision : refusée, et un test échoue.
- **Chaque page et chaque formulaire** : `[Need(Perm.X)]`, `[SignedInPage("raison")]`, `[PublicPage("raison")]`, vérifiés par `PageAccessFilter`, qui charge la station avant le gestionnaire : le droit se juge sur elle.
- **Commandes d'antenne** : `Perm.ForAirCommand(kind)` ; un refus est au journal. Il n'y a pas de commande par WebSocket : le WebSocket ne fait que recevoir, ouvert par `antenne.voir`, revu toutes les 15 s.
- **OIDC** : `applications.<id>`, relu à l'échange et à chaque `userinfo`.
- **Stereo Tool** : `traitement.regler` pour le ticket, relu à chaque requête du mandataire ; idem pour `auth-check`.
- `RoleEquivalenceTests` et `RouteDecisionTests` énumèrent un vrai serveur.

**Écarté : une table centrale des décisions.** Elle aurait évité de toucher 150 lignes, mais éloigné la décision de la route. **Écarté : les politiques ASP.NET** (`RequireAuthorization` et un fournisseur dynamique) : le 403 ne peut pas dire le droit manquant, et le jugement sur une station lue en base reste dans le gestionnaire de toute façon.

### Un droit retiré s'applique en moins d'une minute
`AccessService` : droits relus par compte au plus une fois toutes les **30 s**, deux requêtes sur un index, jamais par battement. Un changement fait par ce processus s'applique tout de suite (`UserService.Changed`) ; d'un autre processus ou de la ligne de commande, à l'expiration. Le WebSocket est revu toutes les **15 s**. Total : 45 s au plus. Les pages de l'administration relisent à chaque page : un humain, une page à la fois. Base injoignable : la dernière lecture reste valable ; l'antenne n'en dépend pas.

**Le jeton ne porte plus de droits lus**, seulement l'identité. `TokenAuthenticationHandler` reste sans base. `role` et `stations` y sont encore écrits : une image plus ancienne, après un retour arrière, les exige pour le reconnaître. Un compte désactivé ou supprimé n'a plus aucun droit dans le même délai (403) ; `/api/auth/refresh` reste refusé (401), comme avant.

**Écarté : couper la session** (401). Le poste y verrait une session expirée. **Écarté : renouveler le jeton plus souvent** : aucun droit lu dedans vaut mieux que des droits frais de quelques minutes.

### Un poste à l'antenne n'est jamais coupé
- Le **bail se renouvelle** : `heartbeat` passe avec `antenne.studio`, ou avec le jeton du bail en cours, vérifié en base (`IsHeldByAsync`) pour le seul compte qui n'a plus le droit. Rendre l'antenne pareil.
- `AirHolders` note en mémoire qui tient l'antenne, à la prise et à chaque battement renouvelé. Tant que dure le bail, **les lectures dont le son dépend restent ouvertes** (`Perm.KeptWhileOnAir` : `antenne.voir`, `mediatheque.voir`, `mediatheque.ecouter`, `programmation.voir`, `cartwall.voir`, `voix.voir`, plus `antenne.studio` pour l'as-run et les incidents). Le WebSocket reste ouvert.
- **Les commandes sont refusées**, y compris reprendre l'antenne. Ce dont le son ne dépend pas aussi. Le bail rendu ou perdu, tout le reste suit.
- En studio local, les gestes de transport sont locaux au poste : c'est le poste qui les refuse, d'après ses droits, relus par le message WebSocket `access`.

### Migration, sans perte
Migration EF `Iam` (MariaDB), `InitializeSchemaAsync` (SQLite) : table `UserPermissions`, colonnes `Users.IsSuperAdmin` (valeur par défaut en base, pour qu'une image ancienne insère encore), `Users.IamStamp`.

`IamAccounts.MigrateAsync`, à `migrate` et à chaque démarrage, idempotente : chaque compte reçoit des **codes exacts**, pas de joker, pour qu'un droit ajouté plus tard au catalogue ne soit accordé à personne par ricochet. Exception : `applications.*`, tout ancien compte ouvrait déjà toutes les applications. Un ancien administrateur sans restriction de station devient super administrateur. Audit `iam.migration` par compte.

**Les colonnes `Role` et `AllowedStations` restent, rien n'est effacé.** Elles sont tenues à jour : le plus haut ancien rôle **entièrement couvert**, jamais plus que les règles (`LegacyRoles.Deduce`). Aucun rôle couvert : `Observer` et la station `-`, qu'aucune station ne reconnaît : une ancienne image n'ouvre rien. Administrateur par station partout sans le reste du serveur : ses stations sont nommées, sinon une ancienne image lui donnerait tout.

**`IamStamp`, l'empreinte de ces deux colonnes** quand les règles ont été écrites. Absente ou différente : une image plus ancienne a créé ou changé le compte depuis, et elle a raison ; ses règles sont refaites. Identique : gardées, un refus posé à la main compris. C'est ce qui rend l'aller-retour sûr.

**Écarté : la migration en SQL** : le catalogue est en C#, et il faudrait le redire. **Écarté : une colonne qui remplace `Role`** : plus de retour arrière.

### Contrat 1.21
Mineur. `UserDto` et `UserUpsertRequest` gagnent `isSuperAdmin` et `rules` ; `ApiErrorDto` gagne `permission`, code `permission_denied` ; message WebSocket `access` ; `GET S/airchecks/{date}/{heure}?ecoute=true`. Un poste de moins de 1.21 reste servi : `role` et `allowedStations` remplis, déduits ; un `PUT /api/users` avec un rôle écrit les règles de ce rôle, s'il a changé, et passe la garde. Un poste 1.21 face à un serveur plus ancien se replie sur le rôle (`UserDto.Access`).

**Écouter et télécharger une pige** servent les mêmes octets : le droit décide du geste offert et du journal (`airchecks.listen`, `airchecks.download`), il n'empêche pas de capturer un flux qu'on a le droit d'écouter. Un poste de moins de 1.21, qui ne dit pas ce qu'il fait, demande `piges.telecharger` ; un compte migré a les deux.

### Applications déclarées
`applications.<id>`, joker possible. `minRole` reste lu pour ne rien ouvrir de plus à la mise à jour : sa valeur s'ajoute au droit, par l'ancien rôle déduit, avec un avertissement au journal. **Une valeur sans `minRole` n'a rien à changer** ; un compte créé depuis la mise à jour reçoit le droit sur sa page, puisqu'un compte neuf n'a rien.

### Pas de groupes ni de profils
Ce serait refaire des rôles. À la place, « copier les droits d'un autre compte », à la création ou ensuite. Les groupes restent ajoutables : `AccountAccess` prend une liste de règles, il suffira d'y ajouter celles du groupe.

### Administration web
Formulaire sans JavaScript, CSP inchangée : un bloc « toutes les stations » puis un bloc d'exceptions par station ; par catégorie, un choix rapide (aucun, tout, personnalisé) qui déplie le détail (autoriser, refuser, hériter), par `:has()`. Une règle en base correspond à une case : ce qu'on relit est ce qui s'applique. Une case grisée n'est pas envoyée : le champ absent garde l'état précédent. Résumé en français (`AccessSummary`) sur la page du compte et dans Mon compte. Un refus dit quel droit manque.

**Écarté : « toutes les stations / seulement » en haut du formulaire**, plus naturel à lire, mais qui dédouble les règles et oblige à les recomposer à la lecture ; le résumé fait ce travail.

### Ligne de commande et chart
`user add|set` : `--allow`, `--deny` (s'ajoutent, `antenne.*,piges.voir@RADIO`), `--clear`, `--super`, `--no-super` ; `user show`. **`--role` et `--stations` restent acceptés** : de vieux scripts s'en servent, ils écrivent les règles de cet ancien rôle ; `--role admin` sans station pose le drapeau. Un compte créé sans rien de tout cela n'a aucun droit, alors qu'il était observateur. Le compte `admin` du chart est super administrateur.

### Le poste
Chaque test de rôle devient un droit (`StationSession.Can`), sélecteur d'antenne compris. Un bouton sans droit se cache ou se désactive avec sa raison ; un droit retiré en cours de session arrive par le message `access` et règle ce qui décide à l'instant du geste (boutons d'antenne, entrée de l'administration, envoi d'un fichier).

**Plus d'écran de comptes dans le poste** : le poste n'en a pas et renvoie vers l'administration web. Le refaire au même niveau aurait dédoublé la grille de droits, ses exceptions et sa garde pour un écran qu'on ouvre rarement, à côté d'une page web qui le fait mieux. 

**Limites assumées** : les onglets de Programmation sont composés à l'ouverture de la session ; un droit retiré se voit au geste (refus du serveur et sa raison), et les onglets à la session suivante. Un onglet de Programmation qu'on peut lire sans le modifier porte un bandeau qui le dit ; ses boutons ne sont pas grisés un par un, le serveur refuse et le poste affiche la raison.

## Ce qui a été joué
Le 2026-11-06, builds en `-warnaserror`, MariaDB 10.11 portable sur la boucle locale et SQLite, sans Docker :
- `RoleEquivalenceTests` compare, à la table figée extraite par programme du code d'avant , toutes les routes pour huit formes d'ancien compte, sur les décisions puis par HTTP sur un vrai serveur : aucun droit gagné, aucun perdu.
- `RouteDecisionTests` énumère les routes et les pages d'un vrai serveur.
- `LastSuperAdminTests` et `IamMariaDbTests` : gestes simultanés sur SQLite et sur MariaDB, migration et retour d'une image ancienne simulée.
- `SessionWithdrawalTests` : un poste à l'antenne avec une vraie station, droits retirés et compte désactivé.
- Ligne de commande sur une base SQLite jetable : `user add`, `set`, `show`, `--allow`, `--deny`, `--clear`, `--super`, `--no-super`, `--role`, droit et station mal écrits, dernier super administrateur.
- Captures de l'administration à 1280 px, clair et sombre, 500 et 390 px ; du poste en headless. `helm template` du chart, sans cluster.

## Ce qui n'a pas été joué
- **Aucune mise à jour réelle** d'une base de production, ni déploiement, ni retour arrière d'une vraie image. L'insertion d'une image ancienne est simulée par du SQL sans les nouvelles colonnes ; le jeton et le cookie sont relus par leur format, pas par une image ancienne.
- Un poste réel à l'antenne avec un vrai son : le bail et les lectures sont joués par HTTP, l'écran du poste en headless.
- Application réelle derrière `applications.<id>`  : les tests OIDC, avec un faux client.
- Ingress réel pour `auth-check`.
