# ADR-0005 — The software output is a production output, not a test stub

**English** · [Français](0005-sortie-logicielle-horloge-serveur.fr.md)

**Status**: accepted (2026-09-20)

**Context**: the nominal server (a VPS) has no sound card, yet it must pace the air and feed the encoders. The client must also be able to run "without
any physical sound card".

**Decision**: `NullAudioBackend` paces the bus with a `Stopwatch` clock (hybrid wait: sleep + spin, `timeBeginPeriod(1)` on Windows), delivers each
block through `Tap` (the future `Radio.Server.Encoders`), and is treated like any other backend: same tests, same statistics, same fallback. An
ALSA/PipeWire output will come in addition, not instead.

**Consequence**: the drift of the software clock against real time must stay zero on average (catch-up bounded to 4 periods so as not to burst after a
debugger pause). It will be measured in the server endurance test of milestone 8.
