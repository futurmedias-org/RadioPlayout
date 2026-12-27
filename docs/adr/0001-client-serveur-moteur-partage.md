# ADR-0001 — Windows client / Linux server, one shared audio engine

**English** · [Français](0001-client-serveur-moteur-partage.fr.md)

**Status**: accepted (2026-09-20)

**Context**: the product is a headless Linux server that holds the air on its own, and a desktop studio app that can take the air locally. Both read
files, mix and crossfade.

**Decision**: a single `Radio.Audio` project (net8.0, no Windows API) carries the players, buses, rings, events and the RT contract. The drivers sit
behind `IAudioBackend`: `Radio.Client.Audio` (WASAPI / ASIO through NAudio) and `Radio.Server.Audio` (ALSA / PipeWire, or `NullAudioBackend` as a
clock when there is no sound card). The requested split into `Radio.Server.Audio` / `Radio.Client.Audio` is kept, but these are driver layers on top
of the core, not two engines.

**Alternatives rejected**:
- Two separate engines: twice the segue and fade bugs, diverging behaviour when the air is handed over between server and client, and no way to
  guarantee that the switchover crossfade is identical.
- A native engine (C/C++): better RT control, but a double toolchain and P/Invoke on the critical path; the "zero allocation" test shows that .NET is
  enough with some discipline.
