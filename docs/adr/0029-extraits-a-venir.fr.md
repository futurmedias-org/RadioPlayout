# ADR-0029 — « Extraits à venir » : hooks des prochains titres montés à la volée

[English](0029-extraits-a-venir.md) · **Français**

**Date** : 2026-09-22 · **Statut** : accepté · **Origine** : analyse d'une base mAirList de production

## Contexte
L'`AutoHookContainer` de mAirList joue, quand il démarre, le hook (`HookIn` → `HookOut`) des N prochains titres avec un fondu interne :
le « dans un instant » se fabrique tout seul. Nos marqueurs portent déjà les hooks (contrat 1.1, détectés ou posés dans l'éditeur de cue),
mais rien ne les enchaînait à l'antenne.

## Décision
- **Un élément de playlist « à rendre »** : `Kind = Hook`, chemin `hook:N` (N titres, 1 à 10, 3 par défaut), durée nominale
  8 s × N pour le backtiming. Il s'écrit comme n'importe quelle ligne (log généré, action, insertion), se persiste tel quel et se
  résout au dernier moment.
- **Le montage se fait au préchargement, hors thread audio.** Quand l'automation s'apprête à charger l'élément (tick de préchargement :
  quelques éléments avant l'antenne), elle prend les N prochains **titres musicaux en attente qui ont un hook**, lance le rendu en tâche
  de fond (`IHookRenderer`), puis remplace chemin, durée et marqueurs de la ligne dès que le fichier est prêt. Un lancement manuel ou
  une heure fixe qui tombent avant la fin du rendu attendent au plus 1,5 s, sinon l'élément est **sauté avec un incident écrit**
  (jamais de silence) ; idem sans moteur de rendu (FFmpeg absent) ou sans titre suivant porteur de hook.
- **Rendu FFmpeg** (`FfmpegHookRenderer`, comme le décodage, ADR-0003) : découpe à l'entrée (`-ss`/`-t`), enchaînement `acrossfade`
  (1 s par défaut, `AutomationOptions.HookCrossfadeMs`), WAV 48 kHz stéréo dans un dossier de travail purgé au-delà d'un jour ; la durée
  réelle vient de la taille du fichier. Les extraits plus courts que le fondu sont écartés quand il y a un enchaînement.
- **Trois portes d'entrée** : créneau d'horloge `AutoHook` (MaxItems = N, Label = titre affiché) pour le générateur ; action
  `InsertHook count=3 [position] [timing]` pour un événement, un bouton, une touche, un GPIO ou un cart (via `TriggerCart` d'une liste
  d'actions) ; `InsertMedia file=hook:3` reste accepté (même chemin). Le serveur crée l'élément lui-même sans passer par la médiathèque.
- **Affichage** : type `HOOK` (badge et couleur de la famille habillage), note « extraits : titre A · titre B » écrite au montage.

## Écarté
- **Rendre au démarrage de l'élément** (mot pour mot mAirList) : le rendu FFmpeg prend une fraction de seconde à quelques secondes ;
  au préchargement, il est prêt bien avant et la liste ne bouge presque jamais entre-temps. Si elle bouge, le montage reflète l'état
  au moment du rendu : acceptable et tracé dans la note.
- **Enchaîner les hooks en direct dans le player** (lecture multi-segments) : plus élégant, mais nouveau chemin dans le cœur RT
  (zéro allocation, fondus internes, seeks multiples) pour un usage rare ; le fichier rendu réutilise tout ce qui existe.
- **Un élément de cartwall dédié** : un cart tient un média ; un cart qui déclenche `InsertHook` couvre le besoin sans nouveau moteur.

## Conséquences
- Contrat : `ItemKind.Hook = 8`, `ClockSlotKind.AutoHook = 6` (compatibles). `PlaylistEntry.DurationMs` devient modifiable
  (`HookPlaceholder`, `IsHookPlaceholder`, `HookCount`). `AutomationOptions.HookRenderer` / `HookCrossfadeMs`.
- `Radio.Audio.Rendering` (`IHookRenderer`, `HookSource`, `HookRender`, `FfmpegHookRenderer`) ; `AutomationEngine.PrepareHook` ;
  `IActionHost.InsertHookAsync` (défaut = `InsertMedia hook:N`), `InsertHookAction` ; `LogGenerator.PlaceHook` ; serveur et client
  branchent le renderer quand FFmpeg est trouvé.
- Tests : moteur (rendu au préchargement, saut avec incident), générateur, actions (aller-retour XML), rendu FFmpeg réel sur WAV.
