# Le cartwall

[English](cartwall.md) · **Français**

Le cartwall lance jingles et effets en moins de 20 ms : chaque case de la page affichée a son propre player, déjà chargé. La disposition
est stockée par station sur le serveur ; tous les studios d'une antenne voient le même cartwall.

## Jouer

- **Un appui joue, un second appui arrête** (avec le fondu de la case). 
- **Deux volets**, une page chacun : F1 à F9 et F11 pour les cases du volet de gauche (F10 et F12 restent FADE et STOP de l'antenne) ; Maj+F1 à Maj+F12 pour celles
  du volet de droite. Une station d'une seule page y trouve ses cases 13 à 24.
- **SOLO | MIX** : en solo, lancer une case fond les autres ; en mix, elles se superposent.
- **STOP CARTS** (rouge) : arrête tout le cartwall.
- Le cartwall a **son propre bus** : un jingle lancé pendant un enchaînement n'est jamais fondu avec le titre par l'automation. Il reste
  actif en AUTO.

## Lire une case

Raccourci en haut à gauche, état en haut à droite, libellé au centre, durée ou reste en bas à droite, couleur de la case en bordure basse.

| État | Rendu |
|---|---|
| Prête | bordure fine |
| ON AIR | fond rouge plein, textes clairs, « ON AIR » |
| Fichier manquant | fond ambre atténué, « MANQUANT » |
| Vide | case à 40 % d'opacité |

La latence du dernier déclenchement est dans l'infobulle du titre « Cartwall » ; elle ne s'écrit à l'écran (en ambre) qu'au-delà de 40 ms,
signe d'une machine en difficulté.

## Remplir une case

- **Clic sur une case vide**, ou clic droit sur une case : un choix s'ouvre, avec une recherche dans la médiathèque ; ↑ ↓ puis Entrée pose le son sur la case.
- **Glisser** un élément depuis la Médiathèque : passer sur Cartoucheur dans le rail, puis lâcher sur la case.
- **Clic droit › Retirer le son…** vide la case.

Chaque changement est enregistré sur le serveur et vaut pour tous les postes de la station. Il demande le droit `cartwall.modifier`.

## Chiffres

Mesuré avec 24 cases préchargées et 300 déclenchements : **9,75 ms au p99** entre l'appui et le premier échantillon rendu, soit
**19,8 ms** jusqu'au convertisseur avec un tampon de 10 ms (objectif : moins de 50 ms).

Décision : [ADR-0010](../../adr/0010-cartwall-players-precharges.fr.md).
