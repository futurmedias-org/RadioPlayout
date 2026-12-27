# La grille

[English](grille.md) · **Français**

La grille affecte une horloge et une séquence musicale à chacune des 168 heures de la semaine (7 jours × 24 heures, heure locale de la
station), avec des rotations de semaines et des exceptions datées. C'est l'équivalent de l'affectation jour × heure de mAirList.

## Lire la grille

- La semaine entière à gauche : 7 jours × 24 heures, **les 24 heures visibles sans défiler dès 1280 × 720**.
- Chaque case écrit le **code de son horloge** sur sa couleur (comme le planning mAirList). La séquence n'est écrite, en petit, que si elle
  diffère de celle que l'horloge reçoit d'habitude (« sans séq. » quand elle manque). Nom, séquence et résumé de l'horloge en infobulle
  (« 12 créneaux · ≈ 59:30 planifié · à l'heure »).
- Case héritée de « toutes les semaines » à 50 % ; case modifiée avec un cadre ambre ; case courante avec un liseret pointillé.

## Affecter

Les outils sont à droite, dans l'ordre du geste :

1. **Affichage** : la liste (principale ou écran, s'il y en a plusieurs), la couche de semaines, « 168 cases sur 168 affectées ».
2. **Horloge à poser** : la palette des horloges de la liste affichée ; clic = pinceau.
3. **Séquence**.
4. **Affecter** (Entrée) sur les cases sélectionnées · **Pinceau** (Ctrl+B : clic ou glisser affecte directement, bandeau ambre
   « PINCEAU : STD + JOURNEE ») · **Effacer** (Suppr).
5. **Copier une journée** (lundi sur mardi, toutes rotations).
6. **Exceptions de date**.
7. Pied : statut, sélection, cases modifiées, Annuler, **Enregistrer la grille** (le seul vert). Seules les cases modifiées sont écrites.

Sélection : clic = une case, glisser = un rectangle, Ctrl+clic = ajouter, Maj+clic = étendre ; clic sur un jour = la colonne, sur une heure
= la ligne ; flèches et Maj+flèches au clavier. Clic droit d'une case : séquence seule, copier / coller la journée, tout sélectionner,
« Modifier l'horloge STD… ». Échap arrête d'abord le pinceau, puis désélectionne.

## Rotations

Une case est identifiée par (liste, jour, heure, rotation). Chaque rotation est une **couche** de la grille ; sur une couche de rotation,
les cases sans valeur montrent la valeur par défaut en filigrane.

| Rotation | Clé | Sens |
|---|---|---|
| Toutes les semaines | `default` | la valeur par défaut |
| Semaine k sur n | `w1of2` … `w4of4` | cycle de 2 à 4 semaines, compté depuis le lundi 1er janvier 2024 (pas de rupture au changement d'année) |
| 1er du mois | `month-first` | le premier jour de ce nom dans le mois |
| Dernier du mois | `month-last` | le dernier jour de ce nom dans le mois |

La plus spécifique gagne : mensuelle, puis cycle de semaines, puis défaut.

## Exceptions de date

Une exception remplace l'horloge (et la séquence) pour **une journée entière** ou **une heure précise** d'une date : « ven. 25/12 · toute
la journée ». Elle est prioritaire sur toutes les rotations. Une exception sans séquence veut dire « aucune séquence ».

## Les changements d'heure

Les heures sont parcourues en UTC : le jour du passage à l'heure d'été compte 23 heures, celui du passage à l'heure d'hiver 25, sans cas
particulier.

## En ligne de commande

```bash
radio-server program grid RADIO all 6-19 STD --sequence JOURNEE
radio-server program grid RADIO ven 6-9 STD --rotation w2of2
radio-server program grid RADIO all all <horloge-d-ecran> --list PUB15
radio-server program exception RADIO 2026-12-25 day NOEL --sequence WEEKEND
radio-server program clocks RADIO          # horloges, grille, exceptions, règles
```

Décisions : [ADR-0020](../../adr/0020-grille-rotations-listes.fr.md), [ADR-0025](../../adr/0025-sequences-musicales.fr.md),
[ADR-0033](../../adr/0033-editeur-horloges-grille-ergonomie.fr.md).
