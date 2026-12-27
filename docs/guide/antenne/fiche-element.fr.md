# La fiche élément

[English](fiche-element.md) · **Français**

La fiche rassemble tout ce que le serveur sait d'un élément : identité, marqueurs, règles de diffusion, fichier et historique. Elle s'ouvre
par F2 ou par un double-clic sur une ligne de la médiathèque, et de la même façon depuis le volet Médiathèque du LOG (l'écran Médiathèque
s'ouvre alors sur la fiche) ; l'enregistrement demande le droit `mediatheque.modifier`.

## Les cinq sections

| Section | Contenu |
|---|---|
| **Identité** | Titre, artiste, album, année, genre, droits (auteur, compositeur, éditeur, label, ISRC), catégorie principale et nature. Éditables. Dessous, les [autres catégories du titre](mediatheque.fr.md#un-titre-dans-plusieurs-catégories) en **étiquettes** (voir plus bas). |
| **Antenne** | Les marqueurs effectifs **en lecture** (début, intro, outro, enchaînement, fin, extrait…), la sonie ; bouton **Éditeur de cue…** pour les changer. |
| **Diffusion** | Période de validité (au calendrier), gain forcé, **masque de diffusion 7 × 24**. |
| **Fichier** | Format, sonie, dossiers, chemin. |
| **Historique** | Les passages datés, et les compteurs sur 7 et 30 jours. |

Les champs ont la largeur de leur contenu (une année : 4 chiffres). Le pied propose **Supprimer…** (rouge : la fiche et son fichier, définitivement, après confirmation ; la fiche se ferme) et, pour une fiche hors diffusion, **Remettre en diffusion**.

## Les étiquettes : « Aussi dans »

Sous la **catégorie principale**, chaque [catégorie secondaire](mediatheque.fr.md#un-titre-dans-plusieurs-catégories) du titre est une
**étiquette**. La catégorie principale reste à part : elle se change en déplaçant le titre.

| Geste | Effet |
|---|---|
| **✕** sur une étiquette | Le titre sort de cette catégorie ; il reste dans sa catégorie principale. |
| **+ Ajouter une catégorie** | Tapez quelques lettres : la fiche propose les catégories possibles, avec le chemin du parent (« Club · dans Gold ») pour distinguer deux catégories de même nom. **Entrée** ajoute la proposition en surbrillance (**↑ ↓** pour en choisir une autre), un clic aussi ; **Échap** efface la frappe. |

- Chaque geste part **tout de suite** au serveur, sans **Enregistrer** ; la phrase en bas de la fiche dit ce qui s'est passé, et la liste
  de la médiathèque suit (AUSSI ICI, « +1 », compteurs de l'arbre). Enregistrer la fiche ne touche jamais aux étiquettes.
- Ne sont proposées que les catégories que la **nature** du titre admet : un titre de musique ne se propose pas aux jingles, un flux ou une
  commande n'entrent dans aucune autre catégorie.
- Les étiquettes sont **en lecture seule**, avec la raison écrite dessous, si le serveur est trop ancien (avant le contrat 1.33), si votre
  compte n'a pas le droit de classer la médiathèque, ou si la fiche est hors diffusion.
- Pour **plusieurs titres à la fois**, passez par la liste : sélection, **clic droit › Ajouter aussi à…** ou **Retirer de « … »**.

### Les catégories à cocher

Sous les étiquettes, un cadre montre l'arbre des catégories que la nature du titre admet, rangées comme dans la médiathèque (une catégorie
parente qui ne l'admet pas est écrite en gris, sans case, pour situer ses sous-catégories) :

- **cocher** une case ajoute le titre à cette catégorie, **décocher** l'en retire : c'est le même geste que l'étiquette, parti tout de
  suite, sans **Enregistrer**, et l'étiquette apparaît ou disparaît avec la case ;
- la **catégorie principale** est marquée **PRINCIPALE** et n'a pas de case : elle se change dans la liste « Catégorie principale » ;
- au clavier, **Tab** jusqu'à une case, puis **Espace** ; le focus reste sur la case (ou, si l'arbre change de forme, sur la case la
  plus proche) ;
- une case cochée pendant que la fiche se relit, s'enregistre ou envoie un autre geste est **notée** : elle montre votre choix, la phrase
  en bas de la fiche le dit, et le geste part dès que la fiche est libre, dans l'ordre des clics (le dernier clic sur une case
  l'emporte). Si plusieurs cases partent ainsi, la phrase les cite toutes, les refus d'abord. **Recharger** et **Fermer** abandonnent les
  cases encore en attente (Fermer le demande avant) : rien ne part après ;
- si vous avez choisi une autre **catégorie principale** ou une autre **nature** sans enregistrer, les cases se cachent et la fiche vous
  demande d'enregistrer d'abord : les catégories possibles en dépendent ;
- si le serveur refuse (le titre a été rangé ailleurs entre-temps…), la case revient à son état et la phrase en bas de la fiche dit
  pourquoi ; sans réponse du serveur, la fiche relit le titre et la case montre ce que la relecture a trouvé (« peut-être », jamais
  « refusé »). Si la fiche ne peut même pas être relue, la case reprend son état d'avant et la phrase vous invite à recharger la
  fiche ;
- en lecture seule (mêmes raisons que les étiquettes), le cadre ne se montre pas : les étiquettes disent les catégories du titre.

## Le masque de diffusion

La section Diffusion montre une grille cliquable **7 jours × 24 heures** (lundi en premier) :

- clic = une case ;
- clic sur le nom d'un jour (« Lun », « Mar »…) = tout le jour : la colonne entière s'ouvre, ou se ferme si elle était déjà entièrement
  ouverte. L'infobulle dit ce que fera le clic (« Mercredi : fermer les 24 heures »). Au clavier, **Tab** jusqu'au jour, puis **Espace**
  ou **Entrée** ;
- clic sur une heure (« 06h ») = la même heure les 7 jours ;
- **Tout ouvrir**, **Inverser** ;
- compteur « n/168 heures diffusables ».

Le générateur respecte ce masque sans jamais l'assouplir ; une insertion à la main hors masque est **signalée, jamais refusée**. Voir
[Le masque de diffusion 168 h](../programmation/masque-168h.fr.md).

## Enregistrer et fermer

- **Ctrl+S** enregistre (sans le droit de modifier, la fiche est en lecture seule). La ligne de la médiathèque est relue après l'enregistrement.
- Fermer (Échap) ne demande confirmation **que si une modification serait perdue**.
- Le fichier et l'analyse ne sont jamais touchés par une modification de fiche ; les champs auteur, compositeur et éditeur ne sont jamais
  écrasés par un nouveau scan.

Décisions : [ADR-0028](../../adr/0028-masque-diffusion-168h.fr.md), [ADR-0022](../../adr/0022-refonte-ui.fr.md) (complément lot D).
