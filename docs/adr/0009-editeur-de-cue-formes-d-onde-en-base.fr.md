# ADR-0009 — Éditeur de cue : formes d'onde compactes en base, marqueurs validés côté serveur, pré-écoute PFL

[English](0009-editeur-de-cue-formes-d-onde-en-base.md) · **Français**

**Statut** : accepté (2026-09-21)

**Décisions** :
- La forme d'onde est calculée **au scan**, dans la même passe que la loudness (`WaveformBuilder`) : un pic
  par 20 ms, encodé sur un octet en échelle racine carrée (les passages doux restent visibles). 15 Ko pour
  5 minutes, stocké dans `MediaItems.WaveformPeaks`. Aucun poste n'a besoin du fichier pour afficher
  l'onde ; le rendu réduit à la volée (max par pixel) quel que soit le zoom.
- Les marqueurs manuels sont envoyés au serveur tels quels (`ManualCuesDto`, null = revenir à l'automatique)
  et validés par `CueRules` (ordre cue-in ≤ intro ≤ segue ≤ cue-out, bornes de fondu et de gain) **avant**
  écriture ; l'éditeur applique les mêmes règles en local pour prévenir plutôt que refuser. Les mêmes valeurs
  effectives (`EffectiveCues`) nourrissent l'automation : ce qu'on entend dans l'éditeur est ce qui passera.
- La pré-écoute passe par un player dédié sur un **bus PFL** distinct (`CueAuditioner`) : rien de ce qui est
  écouté ne peut sortir sur le bus ON AIR. Trois écoutes ciblées : intro (cue-in → fin d'intro), segue
  (5 s avant le segue → cue-out), fin (5 dernières secondes).
- L'éditeur (`CueEditorViewModel`) ne connaît que `ICueStore` et `ICueAudition` : testable sans UI ni
  audio, branché sur l'API au jalon 11 sans changement. La fenêtre est détachable, sa position mémorisée
  par écran (`WindowPlacement`), tout est pilotable au clavier (chiffres = marqueur, flèches = réglage fin,
  Entrée = poser au point de lecture, Retour arrière = revenir à l'automatique).

**Alternatives écartées** : forme d'onde calculée à l'ouverture (nécessite le fichier sur le poste et
plusieurs secondes de décodage à chaque édition) ; pics stockés en fichier `.peaks` à côté de l'audio
(écriture sur le partage, incohérent en multi-stations) ; pré-écoute sur le bus ON AIR atténué (interdit :
un faux geste passe à l'antenne).

## Complément du 2026-09-22 (station pilote)
- **Forme d'onde à la demande** : après l'import mAirList (ADR-0032), 8 800 éléments attendent le scan (plusieurs heures) et l'éditeur de
  cue affichait « forme d'onde non disponible ». `MediaCueService` reçoit l'analyseur audio : un élément sans forme d'onde dont le fichier
  est présent est analysé à la première ouverture (sonie, marqueurs automatiques, forme d'onde, via `MediaScanner.ApplyAnalysis`), le
  résultat est gardé en base, deux analyses simultanées au plus, un échec est journalisé et laissé au scan. Les marqueurs manuels
  importés restent prioritaires (règle d'effectivité inchangée).

## Complément du 2026-12-01 : supprimer un marqueur, valeur « aucun » (contrat 1.37)

**Constat.** La règle d'effectivité fusionne `manuel ?? automatique` : une valeur manuelle vide veut dire « automatique ». Dans l'éditeur,
Suppr remet donc l'outro, l'intro et l'enchaînement sur la valeur de l'analyse et ne les efface vraiment que si l'analyse n'en a pas trouvé.
Il n'existait aucun moyen de dire « ce titre n'a pas d'outro ».

**Décision.**
- **Quels marqueurs.** Fin d'intro, début d'outro et enchaînement peuvent valoir « aucun ». Jamais le cue-in ni le cue-out (un titre a
  toujours un début et une fin) ; les marqueurs étendus (intro 2/3, extrait, boucle, ancre) n'ont pas de valeur automatique en dehors de
  l'extrait détecté et restent hors du sujet.
- **Encodage : trois drapeaux à part, pas de valeur sentinelle.** `ManualCuesDto.NoIntro`, `NoOutro`, `NoSegue` (booléens facultatifs) et,
  en base, trois colonnes `MediaItems.NoIntro / NoOutro / NoSegue` non nulles, défaut 0 (migration `MediaItemNoMarkers`, pendant SQLite par
  `AddSqliteColumnIfMissingAsync`). Une sentinelle (`-1` dans `OutroStartMs`) aurait été plus courte mais aurait été lue telle quelle par un
  poste plus ancien (marqueur à −1, éditeur en erreur) et, après un retour arrière du serveur, par l'ancien moteur : enchaînement ramené au
  cue-in, titre coupé net. Avec des drapeaux à part, aucun champ existant ne porte de valeur inventée.
- **Règle d'effectivité** (`CueRules.Effective`, `MediaItem.EffectiveCues`, catalogue du générateur, via `CueNoneRules.Resolve`) :
  valeur manuelle, sinon rien si « aucun », sinon automatique. Une valeur manuelle l'emporte : poser le marqueur efface « aucun ».
- **Écriture** (`PUT /api/media/{id}/cues`, `CueNoneRules.Merge`) : `true` = aucun, `false` = de nouveau automatique, `null` (absent) =
  inchangé. Un poste de moins de 1.37 n'envoie jamais les drapeaux : en enregistrant un autre marqueur, il ne défait pas un « aucun » qu'il ne
  voit pas. En lecture, un serveur 1.37 rend toujours `true` ou `false`.
- **Moteur partagé, voix, analyse : aucun changement de code.** « Aucun » se traduit par un marqueur effectif `null`, c'est-à-dire l'état
  déjà connu d'un titre où l'analyse n'a rien trouvé : sans enchaînement, `AirTime` fait durer la ligne jusqu'au cue-out, le moteur lance le
  suivant à la fin sans fondu de sortie (`SegueMs is null ? 0 : FadeOutMs`), `MixTransition` part du cue-out ; sans outro ni intro, pas de
  compte à rebours de parole ni d'intro pour le placement d'une voix (`VoiceTrackPlanner`). L'analyse continue de calculer et d'enregistrer
  ses valeurs (`Auto*`) : « Revenir à l'automatique » les retrouve, une nouvelle analyse ne défait pas le choix de l'opérateur.
- **Ce qui est déjà généré** garde ses repères, comme pour toute modification de marqueur : les lignes de log et de playlist sont des copies
  faites à la génération ; la règle vaut pour les heures générées ensuite (et pour une ligne retouchée dans l'éditeur ouvert depuis
  l'Antenne).
- **Poste** (ADR du poste, même numéro) : deux gestes distincts, « Revenir à l'automatique » et « Supprimer » ; face à un serveur de moins de
  1.37 (`CueNoneRules.FirstContractMinor`), « Supprimer » n'est pas offert et le poste dit pourquoi.

**Compatibilité.** Poste plus ancien face à un serveur 1.37 : il ignore les drapeaux, lit le marqueur absent dans les valeurs effectives
(« non posé »), peut en poser un à la main (qui l'emporte) mais ne peut pas revenir à l'automatique ; ses lignes retouchées depuis l'Antenne
recalculent l'automatique localement (limite connue, ligne seule). Serveur plus ancien face à un poste 1.37 : le poste n'envoie pas « aucun ».
Retour arrière du serveur après la migration : les colonnes sont ignorées, les titres concernés reviennent à l'automatique.
