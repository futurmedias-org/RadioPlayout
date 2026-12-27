# Le moteur audio

[English](moteur-audio.md) · **Français**

`Radio.Audio` est le cœur de lecture partagé par le serveur et le poste : players, bus, rings, événements, décodage, analyse. Il ne dépend
d'aucune interface, d'aucune base, d'aucun pilote, et respecte un contrat temps réel strict vérifié par les tests.

## Trois contextes d'exécution

```
 thread de contrôle            thread décodeur (1 par player)         thread audio (1 par sortie)
 (UI, automation, API)         peut allouer, faire des E/S            CONTRAT TEMPS RÉEL STRICT
 ─────────────────────         ─────────────────────────────          ────────────────────────────
 Player.Load(item) ──signal──► ouvre FFmpeg                           sortie ──► MixBus.Render
                               se place au début, aligne la fréquence       │
                               remplit le ring audio ─────────────────► Player.RenderAdd (ring,
 Player.Play/Stop/Fade ──────────────── ring de commandes ───────────►   gain, enveloppe, enchaînement)
                                                                            │
 AudioEngine.Events ◄── pump ◄─────────────── ring d'événements ◄───── Post(AudioEvent)
 (Channel<AudioEvent>)  (thread dédié)
```

Aucun verrou n'est jamais partagé avec le thread audio. Toutes les frontières vers ou depuis lui sont des **rings SPSC** sans verrou (un
producteur, un consommateur) ; un thread « pump » republie les événements dans un `Channel<AudioEvent>` hors temps réel.

## Le contrat temps réel

| Interdit dans le rendu | Ce qu'on fait à la place |
|---|---|
| allocation, boxing, LINQ, chaînes | tampons pré-alloués, structs |
| verrous, attentes | `Volatile`, `Interlocked`, rings SPSC |
| disque, réseau, base | le décodeur pré-remplit 6 s d'audio par player |
| exception qui remonte au pilote | le bus isole le player fautif (il passe en erreur), le reste continue |
| journalisation | un événement (struct) dans un ring, republié par le pump |

Vérifié par `RtContractTests` : **zéro octet alloué** sur 100 blocs incluant un enchaînement, un fondu, une fin d'élément et une voix posée ;
isolation des pannes ; fichier corrompu à l'ouverture ou en cours de lecture ; enchaînement à l'échantillon près quel que soit l'ordre des
players dans le bus.

## Les structures

- **Player** : `Empty → Loading → Ready → Playing → Ended | Error`. Le passage `Ready → Playing` n'est fait que par le thread audio : la
  latence de déclenchement est bornée par un bloc pilote.
- **Enchaînement à l'échantillon** : le départ du suivant est déclenché dans le rendu du player courant, avec l'offset exact dans le bloc ;
  le bus fait une seconde passe pour les players déjà rendus. C'est ce qui garantit un enchaînement sans trou.
- **MixBus** : un bus = une sortie physique (antenne, pré-écoute, cartwall, player B). Somme des players, gain master, pics, statistiques,
  jusqu'à quatre **prises** (encodeurs, piges, niveaux) qui copient chaque bloc dans un anneau sans jamais bloquer.
- **Enveloppe de baisse** et **OverlayCue** (voix posée) : une voix part à l'échantillon près au milieu d'un élément et le baisse, par le même
  mécanisme que l'enchaînement.
- **Chaîne DSP** post-master (`IDspStage`) : gain, limiteur ; un étage en panne est contourné, jamais de coupure. Le traitement multibande
  reste externe (Stereo Tool).

## Les sorties et horloges

| Sortie | Où | Horloge |
|---|---|---|
| WASAPI et Core Audio (miniaudio, `native/radioaudio`), ASIO sous Windows (NAudio) | poste | celle du pilote ; format négocié une fois (float32, puis int32 / 24 / 16) ; repli exclusif → partagé si le périphérique est occupé |
| `NullAudioBackend` | serveur sans carte son, tests | **horloge logicielle de production** (Stopwatch, attente hybride) ; elle cadence l'antenne et alimente les encodeurs par les prises |

Ces bibliothèques n'ouvrent que le périphérique et son thread de rappel ; elles ne décodent pas en production.

## Décodage, encodage, analyse

- **FFmpeg en sous-processus** pour décoder (un processus par élément, PCM sur la sortie standard), encoder les flux et les piges, monter
  les extraits à venir. Un codec qui plante ne touche pas le processus d'antenne. Coût : 30 à 60 ms au démarrage d'un élément, absorbés
  par le préchargement.
- **Analyse** au scan : sonie EBU R128 (gating, LRA, true peak ×4, ReplayGain 2.0 à −18 LUFS), début / fin à −50 dBFS, outro et
  enchaînement par chute de 9 dB, extrait (10 s les plus énergiques), forme d'onde (un octet par 20 ms en échelle racine carrée).
- **Voix** : capture → coupe-bas 80 Hz → gate → compresseur léger → limiteur → WAV 24 bits, écriture sur un thread dédié.

## Mesures de référence

WASAPI exclusif 10 ms, 48 kHz, une heure : **0 overrun, 0 underrun**, rendu max 0,9 ms par bloc, cartwall 19,8 ms au p99 jusqu'au
convertisseur. `tools/endurance.sh` rejoue l'essai d'endurance.

Décisions : [ADR-0001](../../adr/0001-client-serveur-moteur-partage.fr.md) à [ADR-0005](../../adr/0005-sortie-logicielle-horloge-serveur.fr.md),
[ADR-0013](../../adr/0013-encodeurs-dsp-metadonnees.fr.md), [ADR-0014](../../adr/0014-voice-tracking.fr.md), [ADR-0045](../../adr/0045-audio-natif-miniaudio.fr.md).
