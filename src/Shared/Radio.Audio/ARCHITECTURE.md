# Radio.Audio — architecture and real-time contract

**English** · [Français](ARCHITECTURE.fr.md)

`Radio.Audio` is the core of the playback engine. It is shared between the studio app
(`Radio.Client.NativeAudio`: WASAPI and Core Audio; `Radio.Client.Audio`: ASIO) and the Linux server without a sound card
(`NullAudioBackend`: software clock). It depends on no UI, no database, no driver.

## The three execution contexts

```
 control thread                decoder thread (1 per player)          audio thread (1 per output)
 (UI, scheduler, API)          may allocate, do I/O                   STRICT RT CONTRACT
 ─────────────────────         ─────────────────────────────          ────────────────────────────
 Player.Load(item) ──signal──► opens FFmpeg / NAudio                  IAudioOutput ──► MixBus.Render
                               seeks to cue-in, resamples                   │
                               fills the audio ring ──────────────────► Player.RenderAdd (reads the ring,
 Player.Play/Stop/Fade ──────────────── command ring ────────────────►   gain, envelope, segue)
                                                                            │
 AudioEngine.Events ◄── pump ◄─────────────── event ring ◄──────────── Post(AudioEvent)
 (Channel<AudioEvent>)  (dedicated thread)
```

No lock is ever shared between the audio thread and another thread. The only
`lock`s of the engine protect the control threads from one another (`Player._controlLock`), never the RT thread.

## The real-time contract

In `IAudioRenderCallback.Render`, `MixBus.Render` and `Player.RenderAdd`:

| Forbidden | Why | What we do instead |
|---|---|---|
| `new`, boxing, closures, LINQ, `string` | an allocation can trigger a GC; a GC blocks the thread | buffers pre-allocated at construction (`_rtScratch`, rings), blittable structs |
| `lock`, `Monitor`, `SemaphoreSlim.Wait`, `Task.Wait` | priority inversion, unbounded blocking | `Volatile`, `Interlocked`, SPSC rings |
| disk, network, database access | unbounded latency | the decoder pre-fills 6 s of audio per player |
| an exception that reaches the driver | the driver stops the stream | `MixBus.SafeRender` isolates the faulty player, the NAudio bridge fills with silence |
| `Console`, logging, .NET events | allocation + locks | `AudioEvent` (struct) in a ring, republished by the pump |
| `MathF.Pow` per sample | cost | curves evaluated per frame (once per frame, not per channel) |

Points of vigilance checked by the tests (`RtContractTests`):

- **Zero allocation**: `Render_path_allocates_zero_bytes_including_a_crossfade` measures
  `GC.GetAllocatedBytesForCurrentThread()` over 100 blocks including a segue, a fade and an end of item. Required delta: 0.
- **Fault isolation**: `Exception_thrown_by_a_player_on_the_audio_thread_does_not_stop_the_bus`
  injects an exception into a player; the bus continues, the player goes to `Error`.
- **Corrupted file**: at opening as well as during playback, the player goes to `Error`, emits
  `DecodeError`, and the other player is not affected. The event is published before the move to `Error`: whoever sees
  the `Error` state knows the error is already in the event stream (the error of an item already replaced by a `Load` is ignored).
- **Sample-accurate segue**: whatever the order of the players in the bus (second pass
  `_lateStarts`), the next one starts exactly at the segue frame. This is what guarantees gapless playback.
- **Voice-over** (`OverlayCueTests`, ADR-0014 addendum of 2026-10-01): an `OverlayCue` armed on a player
  (`ArmOverlay` / `ArmDuck`, published by reference like `ArmNext`) triggers, from the player's position, the drop of
  its ducking envelope, the start of another player on the same bus at the exact frame (same double pass as the segue) and the
  rise back, or the fade-out that ends the player. The ducking envelope multiplies the gain without touching the fades or the
  fader; `RampGain` drives it from the control side. Zero allocation, including when crossing a voice-over. Ducking
  engages only on a ready voice (`Ready` / `Playing`): while loading, it waits; if the voice is unreadable or not ready at its start, the
  voice does not start and the item stays at its level (never any ducking for a voice that will not play).

## Structures

- `SpscRingBuffer<T>`: one producer, one consumer, monotonic 64-bit indexes, power-of-two
  capacity, heads isolated on their own cache line. Used for samples (decoder → RT), for
  commands (control → RT) and for events (RT → pump).
- `Player`: state machine `Empty → Loading → Ready → Playing → Ended | Error`. The transitions
  are `Interlocked`; the `Ready → Playing` transition is made only by the RT thread, which gives a
  trigger latency bounded by one driver block.
- `MixBus`: one bus = one physical output. Sum of the players, master gain, peaks, statistics
  (`RenderStats`), and the double pass for segue starts.
- `AudioEngine`: factory, event pump (unbounded `Channel<AudioEvent>`, written outside RT),
  opening of outputs with exclusive → shared fallback, `GCLatencyMode.SustainedLowLatency`.

## What the engine does not do

- It knows no playlist files and no database: `Radio.Core` gives it `PlayerItem`s
  (path, cue-in, cue-out, segue, fade, gain) already resolved.
- It does not route a player to two outputs. A player belongs to the bus that clocks it. Headphone
  preview (PFL) of an ON AIR player will be done through a **tap** (a copy to a ring read by the PFL bus) — an
  extension point planned in `MixBus`, not yet implemented (milestone 3).
- It does no processing (DSP, VST): this will be a chain inserted after the master gain
  (`IDspStage`, milestone 8), itself subject to the RT contract.

## Clocks

Each output has its own clock (that of the driver, or `NullAudioBackend`: software clock
`Stopwatch` + `timeBeginPeriod(1)` on Windows). On a server without a sound card, the software output
**is** the clock of the air and feeds the encoders through `Tap`.

## Reference measurements (milestone 1)

Measured on a development workstation, WASAPI exclusive 10 ms, 48 kHz, ServerGC:
max render < 1 ms per block, 0 overrun, 0 underrun, 0 gen2 collection over the duration of the test, latency
`Play()` → first rendered frame ≤ 1 driver block.

## Design note: `Load()` invalidates the state immediately

`Player.Load()` sets the state to `Loading` from the control thread even before waking the decoder.
Without this, a `Play()` issued right after a `Load()` on a player still `Ready` started the old buffer,
then the decoder went back to `Loading` and the player stayed stuck (a Load → Play race, reproduced by the
test `Resume_never_starts_a_future_hard_time_early_and_floats_the_following_items_forward`). A `Load()` on a
playing player therefore cuts the current item without a `PlayerStopped` event: it is the caller
(the automation) that handles the replacement.
