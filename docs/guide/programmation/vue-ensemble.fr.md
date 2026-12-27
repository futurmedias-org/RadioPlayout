# La fenêtre Programmation et le LOG

[English](vue-ensemble.md) · **Français**

La programmation fabrique à l'avance, heure par heure, le LOG de chaque journée ; le serveur charge ensuite chaque heure dans la playlist
d'antenne vers H:45. La fenêtre Programmation (Ctrl+L) regroupe les six métiers de la programmation en onglets.

## Du modèle à l'antenne

```mermaid
flowchart LR
    H[Horloges<br/>structure de l'heure] --> G
    S[Séquences<br/>couleur musicale] --> G
    G[Grille 7 × 24<br/>rotations, exceptions] --> GEN[Génération<br/>règles de rotation]
    R[Règles] --> GEN
    C[Campagnes] --> GEN
    GEN --> LOG[LOG<br/>heures planifiées]
    LOG -->|chargement vers H:45| PL[Playlist d'antenne]
    PL --> AR[Historique de diffusion]
```

1. Une **horloge** donne la structure d'une heure (top, blocs musicaux, écrans pub, remplissage).
2. Une **séquence musicale** donne, par bloc, l'ordre des catégories à tirer.
3. La **grille** affecte une horloge et une séquence à chaque heure de la semaine.
4. La **génération** tire les titres en respectant les règles de rotation et pose les spots réservés par les campagnes. Le serveur génère
   seul chaque nuit jusqu'à J+14.
5. Le **LOG** garde les heures planifiées, éditables à la main.
6. Le serveur **charge** l'heure suivante dans la playlist vers H:45. Une heure chargée ne se modifie plus que dans la playlist.

## Les sept onglets

| Onglet | Rôle | Page |
|---|---|---|
| **LOG** | Lire et corriger la journée heure par heure | cette page |
| **GRILLE** | Affecter horloge + séquence aux 168 heures | [La grille](grille.fr.md) |
| **HORLOGES** | Éditer la structure des heures | [Les horloges](horloges.fr.md) |
| **SÉQUENCES** | Éditer les enchaînements de catégories | [Les séquences musicales](sequences.fr.md) |
| **RÈGLES** | Séparations et assouplissement du tirage | [Règles et tirage par pénalités](regles-rotation.fr.md) |
| **CAMPAGNES** | Réservations des spots publicitaires | [Les campagnes](campagnes.fr.md) |
| **VOICE TRACK** | Voix à enregistrer dans les heures à venir | [Le voice tracking](../antenne/voice-tracking.fr.md) |

Chaque onglet a son en-tête, son corps et son pied ; au plus un bouton vert ; jamais deux « Enregistrer ». **Échap** quitte l'écran, avec une confirmation qui nomme ce qui serait perdu (« Non enregistré : la grille, les règles »).

## L'onglet LOG

- **En-tête** : la journée, son résumé, la navigation (◀ Aujourd'hui ▶, Actualiser) et **Régénérer…**.
- **Rail des heures** (à gauche) : l'heure, son écart (ambre hors de −5 s / +10 s), son état écrit — **NON GÉNÉRÉE**, **PLANIFIÉE**,
  **CHARGÉE**, **INTÉGRÉE** (heure d'un écran recopiée dans l'heure principale) — et une pastille de conflits (« 1 à corriger · 2 à
  vérifier »). Le nom d'horloge n'apparaît que quand il change.
- **La journée** groupée par heure, chaque heure en bloc repliable comme les blocs horaires de mAirList. Colonnes : Heure · Type · Titre ·
  Artiste · Durée · Fin · Catégorie ; lignes passées grisées ; écrans groupés sous « ÉCRAN PUB H15 · 1:35 ». Sous les lignes de l'heure :
  « n éléments · total 57:05 · 2 écrans intégrés 02:55 · heure 60:00 ».
- **Les conflits** (à droite) : une ligne par conflit, le détail (phrase et conseil) du conflit choisi dessous, « ? » pour l'aide de la
  nature affichée. Voir [Comprendre les conflits](conflits.fr.md).
- **Audit de l'heure** : « modifiée par julie (studio-1) le 22/09 à 14:05 ».

## Corriger une heure

| Action | Geste | Remarque |
|---|---|---|
| **Remplacer** | R (dans la liste) | Nouveau tirage dans la source du créneau, règles vérifiées contre le reste du log. |
| **Retirer** | Suppr | Confirmation nommée. Une ligne seule part comme avant. |
| **Choisir plusieurs lignes** | Ctrl+clic (Cmd+clic sur Mac) ajoute ou enlève une ligne ; Maj+clic ou Maj+↑ / Maj+↓ étend depuis la dernière ligne choisie ; Ctrl+A prend toute l'heure ; Échap revient à une seule ligne | Les lignes choisies portent une coche et un fond ; la barre dit « 5 lignes choisies · 14:00 et 15:00 ». Remplacer, Monter et Descendre ne portent que sur une ligne : ils sont grisés. |
| **Retirer plusieurs lignes** | Suppr, ou **Retirer 5 lignes** | Une seule confirmation dit combien de lignes partent, lesquelles et dans quelles heures, et celles qui **ne seront pas retirées** avec leur raison : heure déjà chargée, ligne d'un écran pub (elle se retire avec l'écran ou dans sa liste), ligne déjà passée ou commencée, voix enregistrée (voice track, emplacement rempli, voix posée ; elle se retire seule). Un emplacement encore vide part avec les autres. Le serveur retire tout en une demande (une écriture par heure, une ligne d'audit) et dit s'il a gardé une ligne de plus, et pourquoi. Sans réponse du serveur, le poste relit le log et dit ce qu'il y trouve (« peut-être retirées »). Serveur trop ancien (avant le contrat 1.32) : grisé avec sa raison, les lignes se retirent une à une. Déplacer plusieurs lignes d'un coup n'existe pas (encore). |
| **Monter / descendre** | Ctrl+↑ / Ctrl+↓, ou glisser la ligne à la souris | Dans son heure seulement, heure planifiée (pas encore chargée), hors écran pub ; un trait montre où la ligne tombera. L'heure fixe reste attachée à la position, pas à l'élément déplacé. |
| **Insérer** | **Inser** ou **Ajouter…** (fenêtre « Ajouter des éléments »), glisser des titres dans l'heure, ou le volet Médiathèque (Ctrl+M) | Après la ligne choisie, en fin d'heure, ou à la place où on lâche. Voir [Composer une heure depuis la médiathèque](#composer-une-heure-depuis-la-médiathèque). |
| **Voice track** | Clic droit › avant / après / pendant | Voir [Voice track libre](../antenne/voice-track-libre.fr.md). |
| **Régénérer l'heure** | « ⋯ » ou clic droit du rail | Sur une heure chargée pas encore finie, le bouton devient **Régénérer la suite** (voir plus bas). |
| **Exporter / importer** | Ctrl+Maj+E / Ctrl+I | XML Radio (réimportable) ou M3U étendu. |

Toute édition marque l'heure **modifiée à la main** : une régénération avec « conserver les heures modifiées » la garde. Une ligne d'écran
pub ne se modifie pas dans l'heure principale (« modifiez-la dans la liste de l'écran ») : choisir la liste de l'écran.

## Composer une heure depuis la médiathèque

**Inser** (ou le bouton **Ajouter…** sous la journée) ouvre la fenêtre **Ajouter des éléments** à droite du LOG. Elle ne cache pas la
journée : on peut cliquer une autre ligne pendant qu'elle est ouverte.

- **Chercher** : tapez un titre ou un artiste ; les pastilles (Tout, Musique, Jingles…) filtrent par nature, le bouton **Toute la
  médiathèque** ouvre l'arbre des catégories (le même que dans les séquences et les horloges : recherche, ↓ puis Entrée) pour chercher dans une seule ; « × » revient à toute la médiathèque.
- **Au clavier** : la frappe reste dans le champ, **↑ ↓** choisissent le résultat (il porte un filet bleu à gauche), **Entrée** l'insère
  après la ligne choisie, **Maj+Entrée** en fin d'heure, **Échap** ferme. Sous le titre, la fenêtre dit où le prochain titre ira
  (« Heure 19:00 · après « Artiste — Titre » »).
- **La fenêtre reste ouverte** : le titre inséré devient la ligne choisie, le suivant se pose après lui. On compose l'heure dans l'ordre,
  titre après titre.
- **Glisser** : attrapez un résultat et lâchez-le dans la journée. Un trait montre la place : moitié haute d'une ligne = avant elle,
  moitié basse = après. **Ctrl** ou **Maj** + clic en choisissent plusieurs : ils partent ensemble et gardent leur ordre. Le volet
  Médiathèque (Ctrl+M) se glisse de la même façon.
- **Écrans pub** : un titre n'est jamais posé au milieu d'un écran. Lâché entre deux spots, il va au bord le plus proche de l'écran, et la
  ligne d'état le dit (« placé avant l'écran « Écran pub H15 », pour ne pas le couper »). Une ligne d'écran choisie : le titre se pose après
  tout l'écran.
- **Quand rien n'entre**, la raison est écrite sur la ligne visée pendant le glisser, puis dans la ligne d'état : **heure passée**, **heure
  chargée** dans la playlist (elle se modifie à l'antenne), heure non générée, ou **autre heure** que celle sur laquelle vous travaillez
  (cliquez d'abord dans cette heure).

## Quand l'heure arrive à l'antenne

- Le serveur charge l'heure suivante **15 minutes avant son début** (vers H:45) ; « Charger l'heure suivante » le fait tout de suite.
- L'heure est insérée **à sa place** (après l'heure précédente, avant ce qui est prévu plus tard), jamais deux fois.
- Au démarrage à froid en cours d'heure, les lignes déjà dépassées sont sautées pour reprendre à l'horaire.
- La première ligne d'une heure de la liste principale part **à 00:00 en heure fixe**, même si l'horloge ne pose pas de repère.
- Une heure **CHARGÉE** se retouche dans le LOG comme une heure planifiée (serveur 1.35 ; avant, lecture seule) : remplacer, retirer, déplacer,
  insérer. **La playlist d'antenne ne change pas** : l'heure porte la puce **LOG MODIFIÉ** et **Recharger l'heure** (bouton de l'heure ici, ou
  « RECHARGER… » dans l'en-tête d'heure de l'Antenne, droit « Charger ou retirer une heure ») y applique le LOG après un aperçu : ce qui joue, ce
  qui est passé, préchargé ou part dans les 20 secondes ne bouge pas ; les lignes inchangées restent telles quelles (retouches comprises) ; les
  lignes ajoutées entrent à leur place, celles retirées sortent ; une ligne ajoutée au LOG avant ce qui est déjà parti ne passe pas (le LOG le
  note) ; vos ajouts à la main dans la playlist restent, une ligne retirée à la main ne revient pas ; aucune heure fixe ne revient d'elle-même.
  L'aperçu prévient d'un silence devant un repère souple ou d'une voix dont la voisine change ; la confirmation est rouge quand un spot sort.
  Ne se modifient pas dans le LOG d'une heure chargée (le serveur refuse en disant pourquoi ; voix et lignes sautées grisées) : les lignes déjà passées, celle à l'antenne et celles déjà
  préparées (préchargées), les voix, les lignes d'un écran, une heure libre, l'heure qui suit une heure libre encore à l'antenne. Une ligne ajoutée
  dont l'élément a quitté la médiathèque n'entre pas. Tant que le LOG est modifié, « Régénérer la suite » attend le rechargement.
- Sur une heure chargée, **Régénérer la suite**
  (le bouton de l'heure, serveur 1.26, droits « Générer » et « Charger ou retirer une heure ») tire à nouveau **ce qui reste à venir** avec la grille, les
  horloges et les règles actuelles, calé sur les repères de l'horloge. La suite part à la fin de ce qui joue et de ce que l'automation a déjà
  préchargé (souvent les deux titres suivants, soit quelques minutes), et s'arrête à la **première ligne gardée** (ou à tout ce qui n'est pas de
  l'heure glissé au milieu) : celle-ci et tout ce qui la suit dans l'heure gardent leur place et leur heure. Un aperçu dit à partir de quand et
  jusqu'où, combien d'éléments et ce qui reste en place ; la confirmation est rouge, et refusée si la playlist ou l'horloge ont changé entre-temps
  (relire l'aperçu). Ne bougent jamais : ce qui joue, ce qui est passé, ce qui est préchargé ou part dans les 20 secondes, les extraits à venir
  déjà montés et les titres qu'ils annoncent, les ajouts, déplacements et retouches à la main, les voix et leurs voisines, un écran pub commencé
  ou inséré par son événement, les autres heures ; un spot déjà diffusé ne revient jamais. **L'antenne d'abord** : rien n'est remplacé, avec un
  message qui dit quoi faire, si la nouvelle suite ne tombe pas juste avant la ligne gardée (retirez ou déplacez cette ligne, ou régénérez une
  fois qu'elle est passée), si un spot ou un écran ne retrouve pas sa place, si l'heure joue avant son heure (chargée « en suivant »), ou tant
  qu'un studio local tient l'antenne (sa playlist est sur son poste : rendre l'antenne au serveur d'abord).

Voir [Heures fixes et top à 00:00](heures-fixes.fr.md). Décisions : [ADR-0011](../../adr/0011-programmation-musicale.fr.md),
[ADR-0020](../../adr/0020-grille-rotations-listes.fr.md), [ADR-0033](../../adr/0033-editeur-horloges-grille-ergonomie.fr.md) (cadre, lot B).
