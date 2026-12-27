# The audio engine

**English** · [Français](moteur-audio.fr.md)

`Radio.Audio` is the playback core shared by the server and the studio app: players, buses, rings, events, decoding, analysis. It depends on no interface, no
database and no driver, and it follows a strict real-time contract checked by the tests.

## Three execution contexts

```
 control thread                decoder thread (1 per player)          audio thread (1 per output)
 (UI, automation, API)         may allocate, do I/O                   STRICT REAL-TIME CONTRACT
 ─────────────────────         ─────────────────────────────          ────────────────────────────
 Player.Load(item) ──signal──► opens FFmpeg                           output ──► MixBus.Render
                               seeks to the start, aligns the rate          │
                               fills the audio ring ──────────────────► Player.RenderAdd (ring,
 Player.Play/Stop/Fade ──────────────── command ring ────────────────►   gain, envelope, segue)
                                                                            │
 AudioEngine.Events ◄── pump ◄─────────────── event ring ◄──────────── Post(AudioEvent)
 (Channel<AudioEvent>)  (dedicated thread)
```

No lock is ever shared with the audio thread. Every boundary to or from it is a lock-free **SPSC ring** (one producer, one consumer); a "pump" thread
republishes the events into a `Channel<AudioEvent>` outside real time.

## The real-time contract

| Forbidden in rendering | What we do instead |
|---|---|
| allocation, boxing, LINQ, strings | pre-allocated buffers, structs |
| locks, waits | `Volatile`, `Interlocked`, SPSC rings |
| disk, network, database | the decoder pre-fills 6 s of audio per player |
| an exception that reaches the driver | the bus isolates the faulty player (it goes to error), the rest carries on |
| logging | an event (struct) in a ring, republished by the pump |

Checked by `RtContractTests`: **zero bytes allocated** over 100 blocks including a segue, a fade, an end of item and a voice-over; fault isolation; a file
corrupted at open or during playback; a segue accurate to the sample whatever the order of the players in the bus.

## The structures

- **Player**: `Empty → Loading → Ready → Playing → Ended | Error`. The `Ready → Playing` transition is only made by the audio thread: the start
  latency is bounded by one driver block.
- **Sample-accurate segue**: the start of the next item is triggered inside the rendering of the current player, with the exact offset in the block;
  the bus makes a second pass for the players already rendered. This is what guarantees a segue with no gap.
- **MixBus**: one bus = one physical output (air, headphone preview, cart wall, player B). Sum of the players, master gain, peaks, statistics,
  and up to four **taps** (encoders, air-check recordings, levels) that copy each block into a ring without ever blocking.
- **Ducking envelope** and **OverlayCue** (voice-over): a voice starts to the sample in the middle of an item and ducks it, through the same
  mechanism as the segue.
- **DSP chain** after the master (`IDspStage`): gain, limiter; a failing stage is bypassed, never a cut. Multiband processing
  stays external (Stereo Tool).

## Outputs and clocks

| Output | Where | Clock |
|---|---|---|
| WASAPI and Core Audio (miniaudio, `native/radioaudio`), ASIO on Windows (NAudio) | studio app | the driver's; format negotiated once (float32, then int32 / 24 / 16); fallback exclusive → shared if the device is busy |
| `NullAudioBackend` | server without a sound card, tests | **software production clock** (Stopwatch, hybrid wait); it paces the air and feeds the encoders through the taps |

These libraries only open the device and its callback thread; they do not decode in production.

## Decoding, encoding, analysis

- **FFmpeg as a subprocess** to decode (one process per item, PCM on standard output), encode the streams and air-check recordings, and assemble
  the upcoming hooks. A codec that crashes does not touch the air process. Cost: 30 to 60 ms at the start of an item, absorbed
  by preloading.
- **Analysis** at scan time: EBU R128 loudness (gating, LRA, true peak ×4, ReplayGain 2.0 at −18 LUFS), start / end at −50 dBFS, outro and
  segue by a 9 dB drop, hook (the 10 most energetic seconds), waveform (one byte per 20 ms on a square-root scale).
- **Voice**: capture → 80 Hz low cut → gate → light compressor → limiter → 24-bit WAV, written on a dedicated thread.

## Reference measurements

WASAPI exclusive 10 ms, 48 kHz, one hour: **0 overrun, 0 underrun**, maximum render 0.9 ms per block, cart wall 19.8 ms at p99 down to the
converter. `tools/endurance.sh` replays the endurance test.

Decisions: [ADR-0001](../../adr/0001-client-serveur-moteur-partage.md) to [ADR-0005](../../adr/0005-sortie-logicielle-horloge-serveur.md),
[ADR-0013](../../adr/0013-encodeurs-dsp-metadonnees.md), [ADR-0014](../../adr/0014-voice-tracking.md), [ADR-0045](../../adr/0045-audio-natif-miniaudio.md).
