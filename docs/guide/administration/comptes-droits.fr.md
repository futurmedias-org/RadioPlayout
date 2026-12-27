# Comptes et droits

[English](comptes-droits.md) · **Français**

Chaque personne a son compte, et chaque compte a ses droits : il n'y a pas de rôle tout fait. Un droit s'accorde ou se refuse par catégorie de fonctions, pour
toutes les stations ou station par station. Les comptes se règlent dans l'administration web du serveur, ou en ligne de commande pour le dépannage.

## Ce qu'est un droit

- Un **droit** porte le nom de sa catégorie et du geste : `antenne.voir`, `mediatheque.ecouter`, `programmation.voir`, `piges.telecharger`…
- `antenne.*` vaut toute la catégorie, `*` vaut tout. `@RADIO` limite la règle à une station.
- **Refusé par défaut** : un compte neuf ne peut rien faire. **Un refus gagne toujours** sur une autorisation.
- Un **super administrateur** a tout, partout. Il en reste toujours au moins un actif.
- On n'accorde que ce qu'on détient soi-même, et on ne change pas ses propres droits.

Une station où un compte n'a aucun droit n'apparaît nulle part pour lui. Au poste, un bouton sans droit est grisé, avec la raison en infobulle, ou caché.

La liste des écrans et le droit qui ouvre chacun sont dans [Administration web](../../administration-web.fr.md#qui-voit-quoi) ; le catalogue complet est dans
`src/Shared/Radio.Contracts/Permissions.cs`.

## Quelques comptes types

Ces exemples sont des points de départ. « Copier les droits d'un autre compte », dans l'administration web, évite de tout refaire.

| Personne | Droits |
|---|---|
| Elle regarde l'antenne sans y toucher | `antenne.voir`, `mediatheque.voir`, `programmation.voir` |
| Elle anime sur une station | `antenne.*@RADIO`, `cartwall.*@RADIO`, `voix.*@RADIO`, `mediatheque.voir@RADIO`, `mediatheque.ecouter@RADIO`, `programmation.voir@RADIO` |
| Elle programme la station | les mêmes, plus `mediatheque.*@RADIO` et `programmation.*@RADIO` |
| Elle exploite le serveur | super administrateur |

## Gérer les comptes

Dans l'administration web, écran **Comptes** : créer, régler les droits, désactiver, changer le mot de passe, réinitialiser le téléphone, supprimer. Voir
[Régler les droits d'un compte](../../administration-web.fr.md#régler-les-droits-dun-compte).

En ligne de commande :

```bash
radio-server user list
radio-server user add julie --name "Julie" --password "…" --allow 'antenne.*@RADIO,mediatheque.voir@RADIO,mediatheque.ecouter@RADIO'
radio-server user show julie                     # règles, puis résumé en français
radio-server user set julie --deny 'antenne.forcer@RADIO'
radio-server user disable julie
radio-server user totp-reset julie               # téléphone perdu
radio-server user remove julie
```

`--allow` et `--deny` s'ajoutent aux règles du compte ; `--clear` les efface d'abord ; `--super` et `--no-super` posent ou retirent le drapeau de super
administrateur.

- **Premier démarrage** sans compte : `run` crée `admin` avec `RADIO_ADMIN_PASSWORD`, sinon avec un mot de passe tiré au sort, écrit une seule fois au journal.
- Les mots de passe sont hachés (PBKDF2-SHA256), jamais journalisés, jamais conservés par le poste.
- **Gardes** : on ne peut ni supprimer ni désactiver son propre compte, ni retirer le dernier super administrateur actif.

## Le code par téléphone

Une connexion par mot de passe demande aussi un code à six chiffres, donné par une application d'authentification. Le compte la relie à sa première connexion, au
poste ou dans l'administration web, et reçoit des codes de secours. `RADIO_TOTP=off` retire cette étape pour tout le serveur. Voir
[Connexion et session](../../administration-web.fr.md#connexion-et-session).

## La session du poste

- Le poste reçoit un jeton de 12 heures, qu'il renouvelle tout seul tant qu'il tourne.
- **Rester connecté**, sur l'écran de connexion : le poste relancé reprend la session sans mot de passe. Le secret gardé est chiffré par Windows, ou rangé dans un
  fichier lisible par le seul utilisateur sous macOS. À laisser décochée sur un poste partagé.
- Le code du téléphone est **redemandé** régulièrement (toutes les 2 heures par défaut) : le poste prévient cinq minutes avant et ouvre un volet pour le
  saisir. L'antenne continue pendant ce temps.
- **Se déconnecter**, dans la barre de titre, termine la session sur le serveur. En studio local, l'antenne est d'abord rendue au serveur.
- Session expirée ou compte désactivé : le poste l'écrit et propose **Se reconnecter**. En studio local, il continue de jouer.
- Un droit retiré s'applique en moins d'une minute, sans fermer la session. Un poste à l'antenne n'est jamais coupé.

Les durées se règlent par variables : voir [API REST + WebSocket](../../configuration.fr.md#api-rest--websocket).

## L'audit

Connexions, prises et rendus d'antenne, commandes acceptées et refusées, changements de comptes, de marqueurs, de sorties, imports, exports, ajouts et suppressions
de la médiathèque, téléchargements de piges : qui, quand, d'où, quoi, avec quel résultat. L'écran **Audit** de l'administration web les filtre.

Décisions : [ADR-0016](../../adr/0016-api-rest-websocket-securite.fr.md), [ADR-0056](../../adr/0056-double-authentification.fr.md),
[ADR-0059](../../adr/0059-droits-par-compte.fr.md).
