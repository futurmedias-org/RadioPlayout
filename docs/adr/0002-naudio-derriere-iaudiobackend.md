# ADR-0002 — NAudio for WASAPI/ASIO, isolated behind `IAudioBackend`

**English** · [Français](0002-naudio-derriere-iaudiobackend.fr.md)

**Status**: accepted (2026-09-20)

**Decision**: NAudio 2.2.1 (MIT) only provides device opening and the callback thread. The engine hands it float32; format negotiation (float32,
int32, int24, int16 in exclusive mode) and conversion are done in `RenderWaveProvider`, with no DMO and no NAudio resampler on the RT path. The driver
thread is raised to MMCSS "Pro Audio" on the first callback.

**Alternatives rejected**:
- BASS (un4seen): an excellent decoder, but the licence is paid for commercial use (~€125 per product, add-ons extra), and it brings no gain on
  WASAPI/ASIO since the mixing is in-house. Can be reconsidered through `IAudioBackend` if NAudio showed a driver weakness.
- Direct WASAPI calls (manual COM): more control, but a lot more code to maintain for no gain today. Remains the way out if NAudio's
  exclusive→shared fallback became a problem.

**Consequence**: NAudio does not decode in production (ADR-0003); it stays as the Windows fallback decoder (`NAudioDecoderFactory`).
