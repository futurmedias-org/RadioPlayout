# Les horloges

[English](horloges.md) · **Français**

Une horloge est le modèle d'une heure : une suite de créneaux (top horaire, blocs musicaux, écrans pub, remplissage). Elle donne la
structure ; la séquence musicale donne la couleur. Les horloges s'éditent dans l'onglet HORLOGES, avec un compteur de temps qui dit si
l'heure tombe juste.

## Les natures de créneau

| Nature | Pastille | Ce qu'il fait |
|---|---|---|
| **Titre tiré** | bleu | Un élément tiré dans une catégorie (ou un dossier), selon les règles de rotation. |
| **Élément fixe** | or | Un élément précis de la médiathèque (jingle top horaire, flux, commande…). |
| **Bloc de séquence** | violet | Les catégories du bloc n de la séquence, tirées en boucle. |
| **Repère horaire** | ambre | Une heure fixe ou souple à une position de l'heure (« 30:00 »). |
| **Remplissage** | turquoise | Des titres jusqu'au prochain repère, à une borne « jusqu'à », ou à la fin de l'heure. |
| **Spots (bloc pub)** | bleu clair | Les spots réservés par les [campagnes](campagnes.fr.md) pour cet écran, ce jour, cette heure. |
| **Extraits à venir** | gris | Les extraits des N prochains titres, montés à la volée. |
| **Écran (liste séparée)** | rose | Recopie les lignes d'une liste d'écran (PUB15, PUB45) à cette place. Voir [Les écrans pub](ecrans-pub.fr.md). |
| **Condition** | cyan (comme AUTO) | Selon le jour et l'heure, à la minute : un élément fixe, un titre tiré ou rien. Voir [Le créneau Condition](#le-créneau-condition). |

Chaque créneau a un **départ** : **enchaîné** (après le précédent), **fixe** (part à son heure et coupe ce qui joue) ou **souple** (attend
la fin de ce qui joue, jamais avant son heure). Un créneau à heure fixe qui produit plusieurs éléments ne donne son heure **qu'au
premier** ; un créneau vide ne pose aucune heure.

## Le créneau Condition

Un créneau **Condition** change de contenu selon le jour et l'heure, à la minute : « s'il est entre telle heure et telle heure, je fais
ça ; sinon, entre telle et telle heure, je fais ça ; sinon rien ». Il porte une liste de **cas**, lus dans l'ordre : **le premier qui
correspond gagne**. Le dernier cas, **Sinon**, est toujours là : il vaut quand aucun cas au-dessus ne correspond.

Chaque cas a :

- des **jours** cochés (lun … dim) ;
- une plage **de [06:30] à [09:15]** : début compris, fin exclue. Les heures se tapent « 6:30 », « 06h30 », « 18 h 30 » ou « 0630 »,
  et comptent quand on quitte le champ (Tab, clic ailleurs) ou à Entrée ; **Échap** abandonne ce qui vient d'être tapé (le champ reprend
  l'heure d'avant, l'horloge ne change pas). Une heure illisible est refusée, le champ reprend l'heure d'avant et une phrase sous le cas (et
  la ligne d'état) dit pourquoi. Enregistrer (Ctrl+S) ou fermer le poste pendant la saisie l'applique d'abord. Une fin à « 00:00 » veut dire minuit en fin de journée. **Toute la journée** coche 00:00 à minuit. Une fin avant le début **passe minuit** (« jusqu'au
  lendemain ») : la plage appartient au jour où elle commence (vendredi 23:00 à 02:00 vaut le vendredi soir et la nuit de vendredi à
  samedi, jamais la nuit de jeudi à vendredi) ;
- un **contenu** : **Élément fixe** (un élément précis de la médiathèque), **Titre tiré** (dans une catégorie, selon les règles de
  rotation) ou **Rien**.

Exemple, juste après le jingle du top :

| Cas | Jours | Plage | Contenu |
|---|---|---|---|
| 1 | lun–ven | 06:30 à 09:15 | Élément fixe « Jingle matin » |
| 2 | sam, dim | 07:00 à 12:00 | Titre tiré dans JINGLE |
| Sinon | | | Rien |

La ligne de la liste le dit en une phrase : « lun–ven 06:30–09:15 : Jingle matin · sam, dim 07:00–12:00 : un titre de JINGLE · sinon :
rien », suivie de la pastille **jugé à +00:00**.

### À quel moment le créneau est jugé

Le cas est choisi **à la position prévue du créneau dans l'horloge**, sans compter la durée des titres (le tirage ne change donc jamais le
cas, et l'heure garde sa durée) :

1. le créneau a une **heure fixe ou souple** : à cette heure ;
2. sinon, l'heure du **repère** (ou du créneau à heure dite) qui le précède ;
3. sinon, la fin du **remplissage** qui le précède : sa borne « jusqu'à », ou la dernière milliseconde avant le prochain repère (ou la
   fin de l'heure) — le créneau appartient encore à ce qui finit là ;
4. sinon, le **top** de l'heure.

Un créneau enchaîné derrière plusieurs titres est donc jugé à l'heure qui ouvre son bloc, même s'il part quelques minutes plus tard.
**Pour qu'il soit jugé à sa propre minute, donnez-lui une heure souple** : il est jugé à cette heure-là, et part à la fin du titre en
cours. Le volet prévient quand le départ estimé changerait de cas à au moins une heure de la semaine : « prévu vers 40:30, jugé à 30:00 :
donnez-lui une heure souple ».

### Dans le volet

- une carte par cas : bascules des jours, « de … à … », **Toute la journée**, contenu (pour un élément fixe : **Choisir…**, tapez quelques
  lettres, puis un clic sur le résultat, ou ↓ et Entrée ; Entrée seule prend le premier) ; monter, descendre, **dupliquer** (une deuxième
  plage pour le même contenu), retirer ; **Ajouter un cas** (12 au plus, « Sinon » compris) ;
- sous chaque cas, « s'applique à 15 heures sur 168 » (les heures de la semaine où il gagne, à la position jugée) ; un cas que les cas
  au-dessus couvrent déjà porte la pastille ambre **jamais atteint à +00:00** ; « Sinon » dit le reste ;
- sous le cadran, **Aperçu pour [samedi] à [08:00]** (maintenant par défaut) : le cas retenu par chaque créneau Condition, avec la pastille
  **APERÇU** sur sa carte ; le cadran et la durée prévue comptent ce que cette heure jouerait.

L'enregistrement refuse un cas incomplet, en le nommant : « Créneau 3 (condition), cas 1 : choisissez un élément », « … : cochez au moins
un jour », « … : la fin doit différer du début ». Une Condition ne se pose que dans une horloge de la **liste principale** (un écran passe
à sa minute d'insertion, la condition y serait jugée au début de l'heure) : dans l'horloge d'un écran, l'entrée est grisée.

Un serveur trop ancien (avant le contrat 1.30) ne connaît pas ce créneau : l'entrée « Condition » est grisée avec la raison, et le poste
n'envoie jamais une horloge qui en contient. Un créneau venu d'une version plus récente que le poste s'affiche « Créneau d'un type plus
récent », en lecture seule, et l'horloge ne s'enregistre pas depuis ce poste.

## Un exemple : une heure de journée

Une horloge avec un top, trois blocs musicaux et deux écrans pub :

| # | Créneau | Départ |
|---|---|---|
| 1 | Élément fixe tiré dans « TOP HORAIRE AUTO » | fixe 0:00 |
| 2 | Remplissage, bloc 1 de la séquence, jusqu'à 14:30 | enchaîné |
| 3 | Écran pub H15 (liste PUB15) | fixe 15:00 ou enchaîné |
| 4 | Jingle court | enchaîné |
| 5 | Remplissage, bloc 2 | enchaîné |
| 6 | Écran pub H45 (liste PUB45) | enchaîné |
| 7 | Jingle court | enchaîné |
| 8 | Remplissage, bloc 3, jusqu'à la fin de l'heure | enchaîné |

## L'onglet HORLOGES

Trois colonnes à toutes les tailles :

1. **Les horloges** : « Nouvelle », puis la liste (filet de couleur, code, nom, « 10 créneaux · à l'heure »).
2. **Les créneaux en lecture** : une ligne de 28 px par créneau, texte entier — poignée ⋮⋮ · numéro · départ « 15:00 » · pastille de
   nature · libellé et source (« HIT · Succès », « séquence de l'heure · bloc 1 », « PUB15 · cible 1:35 ») · heure dite (« fixe 15:00 »,
   « souple 30:00 ») · durée « ≈ 3:10 » · fin. Pastille « trou 0:45 » / « retard 0:20 » (ambre) ou « déborde 0:20 » (rouge) quand il y a
   un écart. Dessous, la **vue de l'heure** : un bandeau de segments proportionnels, numérotés, repères en traits ambre, trous hachurés,
   cible en pointillé.
3. **Le volet d'édition** du créneau choisi : Nature, Catégorie, Séquence + Bloc, Élément (recherche dans la médiathèque, Entrée = premier
   résultat), Écran, Libellé, Départ (Enchaîné · Fixe · Souple), Heure, Jusqu'à, Au plus (titres ou spots), Prévu (départ → fin, durée,
   écart). Chaque modification recompte l'heure tout de suite.

   **La catégorie** d'un titre tiré, d'un remplissage ou d'un cas « Titre tiré » se choisit dans l'**arbre des catégories**, le même que
   l'onglet [SÉQUENCES](sequences.fr.md) : le bouton dit la catégorie et son chemin (« CLUB · Genres › Électro
   › Club ») ; il déplie l'arbre, avec la catégorie actuelle marquée **ACTUELLE** et ses dossiers dépliés. Recherche, **Musique / Toutes**,
   ↓ puis Entrée ou double-clic pour choisir, Échap pour refermer sans rien changer.

En-tête : « Horloge STD · Standard musique + habillage », contexte « Liste principale · 10 créneaux · 1 repère · 1:00:00 planifié (écart
+0:00) · cible 1:00:00 », badge **À L'HEURE**, **MANQUE 1:30** (ambre) ou **DÉBORDE 1:40** (rouge). « Propriétés ▸ » : code, nom,
couleur, liste, notes. « ⋯ » : Dupliquer, Renommer (F2), Voir dans la grille, Supprimer l'horloge… Pied : **Enregistrer l'horloge**
(le seul vert, neutre tant que rien n'a changé).

Ajout : **Ajouter un créneau ▾** (menu des natures ; « Condition » en dernier, après un trait) ou « Ajouter après ▸ » au clic droit ; Inser ajoute un titre tiré après le
créneau choisi ; Ctrl+D duplique ; Suppr retire ; Ctrl+↑ / Ctrl+↓ déplacent.

## Le compteur de temps

Chaque créneau reçoit une durée planifiée :

| Créneau | Durée estimée |
|---|---|
| Élément fixe | son temps d'antenne réel (du début à l'enchaînement) |
| Titre tiré | la moyenne d'antenne de la catégorie (≈), sinon 3:30 |
| Bloc de séquence | nombre de catégories du bloc × 3:30 |
| Remplissage | jusqu'à sa borne, au prochain repère, ou à la fin de l'heure |
| Spots | 30 s par spot |
| Extraits à venir | 8 s par titre |
| Écran (liste séparée) | la durée cible de l'écran |
| Condition | ce que joue le cas retenu pour l'heure de l'aperçu (« Rien » : 0) |

Les repères et heures fixes déplacent le curseur : **trou** ou **débordement** écrits. Le total est comparé à 60:00 (ou à la durée cible
d'un écran pour une horloge d'écran).

## En ligne de commande

```bash
radio-server program clocks RADIO                 # horloges, grille, exceptions, règles
radio-server program demo RADIO                   # horloge standard STD + grille complète, pour démarrer
radio-server clock screens RADIO --dry-run        # convertit les spots de liste principale en créneaux Écran
```

Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md), [ADR-0033](../../adr/0033-editeur-horloges-grille-ergonomie.fr.md).
