# ADR-0021 — Éditeur de mix : la transition se règle sur la ligne, à chaud si besoin

[English](0021-editeur-de-mix.md) · **Français**

**Date** : 2026-09-21 · **Statut** : accepté

## Décision
- La transition entre deux lignes consécutives est un objet à part (`MixTransition`, immuable, dans Radio.Automation) : segue, cue-out et fondu de sortie du précédent, cue-in et fondu d'entrée du suivant. Elle se calcule à partir des marqueurs des deux lignes et s'y réapplique (`ApplyToPrevious` / `ApplyToNext`) sans toucher aux autres marqueurs ; intro et outro sont ramenés dans les bornes.
- **Les réglages vont sur la ligne de playlist, pas sur le titre** (`PlaylistEntry.Cues` devient modifiable, `Playlist.UpdateCues`). « Appliquer aux titres » écrit en plus les marqueurs manuels des deux médias. Même modèle que le voice tracking.
- **À chaud** : `AutomationEngine.UpdateCues` recharge le player d'une ligne préchargée mais pas partie ; pour la ligne à l'antenne, seuls le segue et le fondu de sortie bougent, par écriture atomique dans le player (`Player.SetSegue`, `SetFadeOut`, lus par le thread audio à chaque bloc). Aucune coupure, aucun rechargement pendant la diffusion.
- Commande d'antenne `SetCues` (autorisée à la télécommande même quand un studio tient l'antenne, comme les autres éditions de playlist) ; `IAirController.SetCuesAsync` côté client, moteur local en studio.
- **Écoute** : `MixAuditioner` charge les deux fichiers sur deux players du bus PFL, le suivant armé sur le segue du précédent (`ArmNext`) avec son fondu d'entrée pré-posé (`Player.SetStartFadeIn`) : le départ est à l'échantillon près, exactement le chemin de l'automation, sans timer ni dérive.
- Client : `MixEditorViewModel` (sans interface) et `MixEditorControl` (deux formes d'onde alignées sur le départ du suivant, poignées glissables, règle en secondes autour du départ, têtes de lecture). Ouverture par MIX / Ctrl+X sur une ligne en attente ou à l'antenne.

## Écarté
- Régler la transition dans l'éditeur de cue (titre par titre) : on n'entend ni ne voit l'enchaînement réel, et un réglage de titre s'applique à toutes les diffusions.
- Réutiliser l'éditeur de mix dans la fenêtre de voice tracking : le VT est une transition à trois pistes déjà planifiée par `VoiceTrackPlanner` avec sa propre timeline ; fusionner les deux aurait alourdi les deux fenêtres pour peu de gain.
- Départ du suivant par timer dans la pré-écoute : jitter de plusieurs ms, faux par rapport à l'antenne.

## Complément du 2026-09-29 — le départ du suivant est la mesure commune (complément ADR-0011 du même jour)
- Le « départ du suivant » que montre et règle l'éditeur de mix est `AirTime.NextStartMs` (segue, sinon cue-out, borné au cue-in et au
  cue-out) : le point que le moteur pose dans le player, que le générateur compte dans l'heure et que le poste projette. Déplacer le
  segue dans l'éditeur change donc tout de suite le temps d'antenne de la ligne dans la playlist (heures projetées, écart au point
  fixe, bouche-trou) ; le log en base n'est pas modifié (« Appliquer aux titres » vaut pour les heures générées ensuite).
- Si le suivant n'est pas prêt au segue (players occupés), il part dès qu'il l'est, sans attendre la fin du précédent ; la transition
  entendue commence alors un peu plus tard que réglée, jamais plus tôt.

## Complément du 2026-10-01 — refonte 2026-10, lot D (détail dans l'ADR-0022, complément lot D)
- Poignées et textes dans le glossaire (« 1 · Enchaînement », « 2 · Fin du précédent », « 3 · Fondu de sortie », « 4 · Début du suivant »,
  « 5 · Fondu d'entrée » ; « Chevauchement 2,8 s » / « Enchaînement sec ») ; valeurs en `TimeText.Precise` comme le cue.
- **Un seul vert** : « Appliquer à cette transition » (Ctrl+S) ; **Entrée applique et ferme** ; « Écouter la transition » devient neutre ;
  « Enregistrer dans les deux titres… » confirmé (non destructif) ; fermeture sans appliquer confirmée (destructif, « Continuer l'édition »).
- Touches : flèches ← 100 ms, Maj 1 s, **Ctrl 10 ms** (comme le cue et le voice track), **S** pose l'enchaînement à la tête de lecture, F1.
- Le suivant est dessiné en neutre (`Brush.Text.Secondary`, `Brush.Border.Strong`) : le vert garde un seul sens dans la fenêtre.

## Complément du 2026-12-01 — écouter depuis le point de mix — côté poste

- « Écouter la transition » (Espace, P) part 10 s avant l'enchaînement, ce qui reste l'écoute par défaut. **Maj+P** et le bouton
  **▶ Depuis l'enchaînement** partent du point de mix lui-même : le précédent reprend à l'enchaînement avec son fondu de sortie, le suivant
  (armé sur ce point) démarre aussitôt avec son fondu d'entrée ; arrêt automatique 15 s après son départ, comme l'autre écoute. Une écoute
  en cours repart de ce point. Rien ne change dans l'auditionneur ni dans le moteur (`MixTransition.PreviewStartMs(0)`). Tests :
  `ListenFromPointTests`.
