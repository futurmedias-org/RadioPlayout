# Radio.Audio — architecture et contrat temps réel

[English](ARCHITECTURE.md) · **Français**

`Radio.Audio` est le cœur du moteur de lecture. Il est partagé entre le poste
(`Radio.Client.NativeAudio` : WASAPI et Core Audio ; `Radio.Client.Audio` : ASIO) et le serveur Linux sans carte son
(`NullAudioBackend` : horloge logicielle). Il ne dépend d'aucune UI, d'aucune base, d'aucun pilote.

## Les trois contextes d'exécution

```
 thread de contrôle            thread décodeur (1 par player)         thread audio (1 par sortie)
 (UI, scheduler, API)          peut allouer, faire des I/O            CONTRAT RT STRICT
 ─────────────────────         ─────────────────────────────          ────────────────────────────
 Player.Load(item) ──signal──► ouvre FFmpeg / NAudio                  IAudioOutput ──► MixBus.Render
                               seek cue-in, reéchantillonne                 │
                               remplit le ring audio ─────────────────► Player.RenderAdd (lit le ring,
 Player.Play/Stop/Fade ──────────────── ring de commandes ───────────►   gain, enveloppe, segue)
                                                                            │
 AudioEngine.Events ◄── pump ◄─────────────── ring d'événements ◄───── Post(AudioEvent)
 (Channel<AudioEvent>)  (thread dédié)
```

Aucun verrou n'est jamais partagé entre le thread audio et un autre thread. Les seuls
`lock` du moteur protègent les threads de contrôle entre eux (`Player._controlLock`), jamais le RT.

## Le contrat temps réel

Dans `IAudioRenderCallback.Render`, `MixBus.Render` et `Player.RenderAdd` :

| Interdit | Pourquoi | Ce qu'on fait à la place |
|---|---|---|
| `new`, boxing, closures, LINQ, `string` | une allocation peut déclencher un GC ; un GC bloque le thread | tampons pré-alloués à la construction (`_rtScratch`, rings), structs blittables |
| `lock`, `Monitor`, `SemaphoreSlim.Wait`, `Task.Wait` | inversion de priorité, blocage non borné | `Volatile`, `Interlocked`, rings SPSC |
| accès disque, réseau, base | latence non bornée | le décodeur pré-remplit 6 s d'audio par player |
| exception qui remonte au pilote | le pilote arrête le flux | `MixBus.SafeRender` isole le player fautif, le pont NAudio remplit du silence |
| `Console`, logging, événements .NET | allocation + verrous | `AudioEvent` (struct) dans un ring, republié par le pump |
| `MathF.Pow` par échantillon | coût | courbes évaluées par frame (une fois par frame, pas par canal) |

Points de vigilance vérifiés par les tests (`RtContractTests`) :

- **Zéro allocation** : `Render_path_allocates_zero_bytes_including_a_crossfade` mesure
  `GC.GetAllocatedBytesForCurrentThread()` sur 100 blocs incluant un segue, un fade et une fin d'élément. Delta exigé : 0.
- **Isolation des pannes** : `Exception_thrown_by_a_player_on_the_audio_thread_does_not_stop_the_bus`
  injecte une exception dans un player ; le bus continue, le player passe en `Error`.
- **Fichier corrompu** : à l'ouverture comme en cours de lecture, le player passe en `Error`, émet
  `DecodeError`, et l'autre player n'est pas affecté. L'événement est publié avant le passage en `Error` : qui voit
  l'état `Error` sait que l'erreur est déjà dans le flux d'événements (l'erreur d'un élément déjà remplacé par un `Load` est ignorée).
- **Segue à l'échantillon près** : quel que soit l'ordre des players dans le bus (second passage
  `_lateStarts`), le suivant démarre exactement à la frame de segue. C'est ce qui garantit le gapless.
- **Voix posée** (`OverlayCueTests`, complément ADR-0014 du 2026-10-01) : une `OverlayCue` armée sur un player
  (`ArmOverlay` / `ArmDuck`, publiée par référence comme `ArmNext`) déclenche, d'après la position du player, la descente de
  son enveloppe de baisse, le départ d'un autre player du même bus à la frame exacte (même double passe que le segue) et la
  remontée, ou l'extinction qui termine le player. L'enveloppe de baisse multiplie le gain sans toucher aux fondus ni au
  fader ; `RampGain` la pilote depuis le contrôle. Zéro allocation, y compris en traversant une voix posée. La baisse ne
  s'engage que sur une voix prête (`Ready` / `Playing`) : en chargement, elle attend ; illisible ou pas prête à son départ, la
  voix ne part pas et l'élément reste à son niveau (jamais de baisse pour une voix qui ne passera pas).

## Structures

- `SpscRingBuffer<T>` : un producteur, un consommateur, index 64 bits monotones, capacité puissance
  de deux, têtes isolées sur leur ligne de cache. Sert aux échantillons (décodeur → RT), aux
  commandes (contrôle → RT) et aux événements (RT → pump).
- `Player` : machine d'états `Empty → Loading → Ready → Playing → Ended | Error`. Les transitions
  sont des `Interlocked` ; la transition `Ready → Playing` n'est faite que par le RT, ce qui donne une
  latence de déclenchement bornée par un bloc pilote.
- `MixBus` : un bus = une sortie physique. Somme des players, gain master, pics, statistiques
  (`RenderStats`), et la double passe pour les démarrages par segue.
- `AudioEngine` : fabrique, pump d'événements (`Channel<AudioEvent>` non borné, écrit hors RT),
  ouverture des sorties avec repli exclusif → partagé, `GCLatencyMode.SustainedLowLatency`.

## Ce que le moteur ne fait pas

- Il ne connaît ni fichiers de playlist, ni base : `Radio.Core` lui fournit des `PlayerItem`
  (chemin, cue-in, cue-out, segue, fade, gain) déjà résolus.
- Il ne route pas un player vers deux sorties. Un player appartient au bus qui le cadence. L'écoute
  PFL d'un player ON AIR se fera par un **tap** (copie vers un ring lu par le bus PFL) — point
  d'extension prévu dans `MixBus`, pas encore implémenté (jalon 3).
- Il ne fait pas de traitement (DSP, VST) : ce sera une chaîne insérée après le gain master
  (`IDspStage`, jalon 8), elle-même soumise au contrat RT.

## Horloges

Chaque sortie a sa propre horloge (celle du pilote, ou `NullAudioBackend` : horloge logicielle
`Stopwatch` + `timeBeginPeriod(1)` sur Windows). Sur un serveur sans carte son, la sortie logicielle
**est** l'horloge de l'antenne et alimente les encodeurs via `Tap`.

## Mesures de référence (jalon 1)

Mesurées sur un poste de développement, WASAPI exclusif 10 ms, 48 kHz, ServerGC :
rendu max < 1 ms par bloc, 0 overrun, 0 underrun, 0 collecte gen2 sur la durée du test, latence
`Play()` → première frame rendue ≤ 1 bloc pilote.

## Note de conception : `Load()` invalide immédiatement l'état

`Player.Load()` passe l'état en `Loading` depuis le thread de contrôle avant même de réveiller le décodeur.
Sans cela, un `Play()` émis juste après un `Load()` sur un player encore `Ready` démarrait l'ancien tampon,
puis le décodeur repassait en `Loading` et le player restait bloqué (course Load → Play, reproduite par le
test `Resume_never_starts_a_future_hard_time_early_and_floats_the_following_items_forward`). Un `Load()` sur un
player en lecture coupe donc l'élément en cours sans événement `PlayerStopped` : c'est l'appelant
(l'automation) qui gère le remplacement.
