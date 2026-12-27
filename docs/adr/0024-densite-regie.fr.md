# ADR-0024 — Densité de régie : une heure de playlist à l'écran

[English](0024-densite-regie.md) · **Français**

> [!NOTE]
> Décision écrite pour le premier poste studio, remplacé depuis par le poste Avalonia (`src/Client/Radio.Client.Desktop`). Les choix d'ergonomie valent toujours ;
> les fichiers, contrôles et classes cités ici peuvent avoir changé de nom ou disparu.

**Date** : 2026-09-22 · **Statut** : accepté · **Demande** : L'exploitant (« tout est trop gros, il faut que ce soit comme mAirList »)

## Décision
- L'échelle « lisible debout à 2 m » (courant 22 px, boutons 48 px) est abandonnée pour une **densité de régie** proche de mAirList,
  un cran au-dessus pour rester confortable : courant **15 px**, secondaire **12 px**, titres 20 / 26 px, affichage 72 px pour le temps
  restant à l'antenne ; lignes de playlist **28 px**, boutons **32 px**, boutons d'antenne 48 px, icônes 16 px, marges et
  paddings à 65 % de l'échelle précédente. Un premier essai à 13 px / lignes 22 px a été jugé trop petit.
- Règle de dimensionnement qui fixe l'échelle : **une heure complète de playlist tient de haut en bas sans défilement** sur l'écran
  de régie (1440 px de haut), avec un léger dépassement toléré. Toute évolution des tailles se vérifie sur ce critère avec la démo.
- Les jetons restent la seule source (`Tokens.xaml`, `Typography.xaml`, `Icons.xaml`) ; le test `DesignSystemTests` borne les tailles
  (courant 14-16 px, secondaire 11-13 px, affichage ≥ 56 px).

## Écarté
- Copier mAirList à l'identique (9 pt, lignes 20 px) : illisible pour l'exploitant sur son écran ; l'échelle retenue est le juste milieu.
- Une préférence utilisateur « taille de police » : une seule échelle testée vaut mieux que trois mal réglées ; à revoir si un poste l'exige.
