# ADR-0038 — DHD RM2200D console integration: one-way listening, triggers learned by example, rules on the studio app side

**English** · [Français](0038-integration-console-dhd-rm2200d.fr.md)

**Date**: 2026-09-24 · **Status**: Accepted · **Origin**: request from the operator ("we need to start a DHD RM2200D integration"): the studio
console is a DHD RM2200D (DSP chassis + fader modules, 2010 generation); the air must start when the fader opens,
as with mAirList.

## Context
- **The RM2200D is not an ECP console.** DHD's ECP protocol (Series 52 / RM4200D, TCP 2008, 16-byte blocks
  `[len 0..8][0][28-bit command identifier, 4 bytes, most significant first][8 data bytes][0][0]`, Motorola order, "logic set" command
  `0x110E0000`, logic identifiers 0–65535) is documented at <https://developer.dhd.audio/docs/API/ECP/communication/> but does not apply
  to this generation.
- **What is public about the RM2200D** (<https://dhd.audio/dhd-downloads/archive/rm2200d/doc/1_opserv/html_eng/ch05s08.html>): the chassis is
  controlled from the Windows software `RM2200D.exe` over **TCP on port 2200** ("do not change"), with a **UDP broadcast discovery on
  port 2201** (broadcast address = subnet ending in .255); the RS232 serial link is the alternative of the configuration software. The
  software's "Protocol" window "monitors the commands transmitted on the CAN bus" and can "send commands directly on the CAN bus": the
  TCP stream therefore carries the CAN bus messages between the PC and the chassis; its logs are written under `Rm2200d\Logfiles`. On the console side, the
  logic sources "Fader Starts" (input assigned and fader open), "Cue Status", "On-Air Logic 1/2", the GPI inputs and the keys of the
  Master module exist, and GPOs can be driven from them (fallback path through a GPIO box if needed).
- **What others do**: mAirList supports the RM2200D over TCP 2200 **in one direction only** (console → software: fader start and cart /
  GP keys), the IP address being read from `RM2200D.exe`; no feedback to the console, no GPIO or RS232
  (<https://community.mairlist.com/t/dhd-rm2200d-support-added/11735>). BroadcastThings Connect exposes for this console `fader/<1..16>/source`
  (integer, read / write), `fader/<n>/on` and `fader/<n>/cue` (booleans read / write), `fader/<n>/button/<b>`, `fader/<n>/led/<l>`,
  `fader/<n>/status/{inputstate,timer,faderstart,loadsetup}` (booleans, read-only), `main/button/<b>` and `main/lcd/1|2` (read-only)
  (<https://btconnect.docs.broadcastthings.com/protocols/dhd/rm2200d/>). The stream therefore carries state changes per fader (fader start, ON,
  CUE, keys, LED) and the keys of the Master module; **the exact byte layout is not public**: it will be worked out on the operator's console
  by a capture.
- The product already has an action engine with triggers (`ActionEngine`, ADR-0012), a serial remote control device (`SerialGpioDevice`
  behind `IRemoteControlDevice`, ADR-0016) and on-air window commands that work in remote control mode as in local studio mode.

## Decision
- **A shared driver `DhdRm2200dDevice`** (`Radio.Automation.Remote`, implements `IRemoteControlDevice` and `IConsoleLink`): TCP client to
  `<ip>:2200`, **one-way like mAirList** (nothing is ever written to the console), reconnection with exponential backoff 1 s → 30 s, state
  (disconnected / connecting / connected, bytes, frames, last frame in hexadecimal, last error, next attempt), clean shutdown. Two ways of splitting
  the stream: **`Blocks16`** by default (16-byte blocks in the manner of DHD's CAN tunnel, a block is plausible when byte 1 and bytes 14–15
  are zero; realignment one byte at a time on two consecutive plausible blocks, a marker-less block on its own is delivered after 100 ms of silence) and
  **`Raw`** (each read is a frame, signatures are searched in a sliding window). Timestamped **raw capture** in
  `%LocalAppData%\RadioPlayout\console\capture-<date>.log` (TCP reads, connections, realignments, UDP broadcasts; one file per day, continued beyond
  20 MB), which can be switched on from the interface: this is the file the operator sends to decode the protocol. **Passive listening on UDP 2201** to list
  the addresses that announce themselves (best effort: the port may be held by `RM2200D.exe`; the address typed by hand remains the normal path). As a
  remote control device, each frame is also a `Gpio` trigger `dhd:frame:<hex>`: `radio-server run --console dhd:<ip>[:port]`
  plugs the console into the existing links; `--console-mapping console.json` loads rules learned on a studio app and emits `dhd:<rule>:up|down`.
- **Learning by example** (`ConsoleLearning.cs`, pure and tested) rather than a priori decoding of a non-public protocol:
  a `ConsoleSignature` = bytes + mask; a `LearnSession` takes the background noise during 2 s of inactivity (identical frames, families of frames with
  variable payload: meters, heartbeats; completed by the frames of the last minute that repeat), then keeps the **new** frames seen
  during the gesture; a toggle is learned in two steps (opening then closing, the candidates of the first becoming noise for the second).
  **Fader numbering**: the frames of faders 1 and 2 must differ by only one byte; the same step proposes faders 3 to 16 (rules added
  disabled, the operator enables and orients). **Recognition on the air** (`ConsoleMatcher`): exact match on the masked bytes (or
  pattern in the raw stream), **edges** (a transition reported once, initial state unknown), **50 ms debounce** per trigger.
- **Rules on the studio app side** (`ConsoleMapping`, `%LocalAppData%\RadioPlayout\console.json`, importable / exportable as is; `ConsoleService` in the
  client): the console is in the studio where the studio app runs, and the on-air window commands already work in remote control mode as in local studio
  mode. A rule = learned trigger + action: Deck A / B PLAY (**Follow** mode: STOP or FADE on closing, or **Pulse**), Deck A / B PFL,
  cart wall slot (Pulse = one press, Follow = starts / stops), PLAY NEXT, FADE, STOP, AUTO / ASSIST / LIVE mode, or **server trigger**
  (`POST /stations/S/triggers/Rest/<key>`, `:off` added on release: named action lists are plugged in through the server's links). Guards:
  nothing runs as long as no air is open on the studio app; command refusals (studio app without the lead, deck blocked by A / B exclusivity)
  are written; each execution goes to `ui-errors.log`, the **CONSOLE** chip of the status band follows the link (amber when lost).
- **Interface**: Paramètres › **CONSOLE**, visible to all roles; the presenter sees and tests, the music scheduler modifies. Immediate connection
  (like TESTER for audio), "Rechercher sur le réseau", capture, rules table (label, trigger ✓ / –, action, active), details of the chosen
  rule, "Apprendre…" in three written steps ("1. Ne touchez à rien pendant 2 secondes… ", "2. … ouvrez le fader 1", "3. … refermez le
  fader 1"), "Tester", "Dupliquer pour les faders 3–16", JSON import / export. Vocabulary: frame, trigger, fader, key, follow / pulse.

## Decoded protocol (addendum of 2026-09-24, capture `tests/Radio.Tests/Fixtures/console-capture-20260924.log`)

- **Wire format**: byte stream; each message = `FD` (start) + `LEN` (payload length **after** unescaping) + `LEN` bytes of
  payload. **Escaping**: a payload byte 0xF8..0xFF is transmitted `F8 n` with n = its low nibble (`F8 0D` → `FD`, `F8 0C` → `FC`,
  `F8 08` → `F8`); 0xF0..0xF7 pass as is; `FD` never appears in a payload, so every `FD` is the start of a message and
  realignment is trivial. A TCP read generally carries one whole message, but the reader (`ConsoleFrameReader`, **`Dhd`** splitting, the default) handles the
  concatenation of several messages in one read and the splitting of a message between two reads, pending escape included; a
  length of zero or greater than 64 is noise, a message cut by a new `FD` is dropped, never a partial message delivered. The delivered
  frame is `FD LEN unescaped-payload`, as read here. The "16-byte blocks" were a wrong hypothesis: the splitting remains
  (`Blocks16`, "old") for existing settings and a version 1 `console.json` switches to `Dhd` on reading (version 2 of the file).
- **Messages** (`ConsoleMessage.Parse`, first byte of the payload):
  - `0x50`, LEN 14 — **meters**: `50 00` then three groups `80 LLL RRR` (0x80 then two 12-bit values: left = high 12 bits of the three following
    bytes, right = low 12 bits), ~25 messages per second continuously; rest 0xBA6 (2982), up to ~0xD2A seen with signal; **scale
    unknown** (the raw value is displayed, `ConsoleMeters.Percent` gives a proportion bounded between 0xBA6 and 0xE00). Example:
    `FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6` → (BDD,BDD) (BA6,BA6) (BA6,BA6); with escaping on the wire:
    `FD 0E 50 00 80 D1 F8 0D 1F …` → payload `50 00 80 D1 FD 1F …` → (D1F,D1F).
  - `0x47`, LEN 4 — **key**: `47 ID_hi ID_lo STATE` (01 pressed, 00 released). ON key of fader strip n (1..16):
    id = 5 + 296·((n−1) div 4) + 10·((n−1) mod 4) — four modules of four strips, ten identifiers per strip, 296 per module:
    n=1→0x0005, 2→0x000F, 3→0x0019, 4→0x0023, 5→0x012D, 6→0x0137, 7→0x0141, 8→0x014B, 9→0x0255, 10→0x025F, 11→0x0269, 12→0x0273, 13→0x037D,
    14→0x0387, 15→0x0391, 16→0x039B. Inverse (`ConsoleKey.StripOf`): if there exist g, i ∈ 0..3 such that k = id − 296g − 10i ∈ 0..9, the key is the
    k-th of strip 4g+i+1 (k = 5: ON; the other k are other keys of the strip, **not identified**); otherwise it is a key of the
    central section ("Touche 0x…."). Example: `FD 04 47 00 0F 01` = ON of fader 2 pressed, `… 00` released.
  - `0xC9`, LEN 6 — **strip state**: `C9 N S_hi S_lo F_hi F_lo`, N = fader 1..16; S on 16 bits: bit **0x2000** = channel ON (ON key
    lit), bit **0x4000** = fader open, signal on the air (always seen with 0x2000: 0x6000 = ON and open = on the air, 0x2000 = ON but
    fader closed, 0x0000 = OFF even with the fader physically open); the low 12 bits of S are a constant configuration per fader (0x028 faders 1–5,
    0x068 fader 6, 0x000 fader 7, 0x060 fader 8, 0x020 faders 9, 10 and 16, 0x008 fader 11, 0x048 fader 12, 0x1A0 fader 13, 0x0A8 fader 14, 0x02A
    fader 15); F = 0x000C (0x000F for fader 16), constant. Sent at each change: ~10–30 ms after the ON press, and when the fader crosses
    the opening threshold while the channel is ON (0x2000 ↔ 0x6000 without a key). Examples: `FD 06 C9 02 60 28 00 0C` = fader 2 on the air;
    `FD 06 C9 02 20 28 00 0C` = fader 2 ON, closed; `FD 06 C9 02 00 28 00 0C` = fader 2 OFF; `FD 06 C9 10 60 20 00 0F` = fader 16 on the air.
  - `0xC8`, LEN 6 — **fader value**: `C8 N V_hi V_lo X_hi X_lo`, seen `C8 02 03 44 00 12` repeated ~25 times per second in a second
    session (fader 2, value 0x344, X = 0x12), never in the first; **meaning unknown** (level of the selected fader? PFL?). Decoded as "Fader 2: value
    0x344 (message C8)", informative only: no trigger, displayed on value change per fader.
  - Any other type: "Message 0x?? (n bytes): hex", kept raw.
  - **UDP 2201 beacon** every 5 s: `DEADBEEF 00000326 24010898 C0A80A02 FFFFFF00 00000000 00000000 C0A80A02` — the console's IP address at
    bytes 12..15 (repeated at the end) and its mask at bytes 16..19 (`DhdBeacon`); "Rechercher sur le réseau" writes "s'annonce comme 192.0.2.10".
- **Capture of 24/09** (first session, 10,835 TCP reads, one per message): 229 keys (all ON keys, the 16 faders), 134 strip states,
  10,472 meters, 0 unknown messages, 0 bytes discarded; fully replayed by `ConsoleFramingTests` (file added to the test project), with
  the misaligned 16-byte blocks of the second session (glued back together, only 0x50 and C8 messages come out of it, 4 bytes discarded).
- **Decision**: a rule now carries a **typed trigger** (`ConsoleTriggerKind`): **Fader on the air** (bit 0x4000 of the chosen fader: rising
  edge = active, falling edge = released; **default of new rules**), **Fader ON key** (bit 0x2000), **Key** (by identifier).
  Learning by example remains (**Learned frame**, and for a key that has not been identified): a version 1 file keeps its learned
  rules. The `ConsoleMatcher` decodes each frame and tracks the state per trigger: unknown state → an "on the air" message triggers activation,
  a "closed" message triggers release (a harmless STOP, the choice of this ADR), then only changes count — the same message never
  triggers twice; the 50 ms debounce remains; a pulse rule does not receive a release. In the details, the
  **"Écouter"** button fills in the fader number from the first strip state (or key of a strip) received, **"Écouter la touche"** the identifier
  from the next key pressed (meters and C8 ignored, 20 s at most, "Connectez la console d'abord" without a link). "Dupliquer pour les
  faders 3–16" simply clones a typed rule for each fader without a rule (no more byte inference). The **plain-language monitor** of Paramètres › Console
  writes the last twelve decoded events (without the meters, whose line refreshes at most four times per second), the last frame with
  its description, and "Copier les dernières trames" gives the last 300 decoded events (time, hexadecimal, description) plus the number of
  meters omitted — the service keeps a ring of events separate from the ring of 500 frames. On the server side, `DhdRm2200dDevice` raises typed
  triggers `dhd:fader:<n>:open|close` (on-air bit), `dhd:fader:<n>:on|off` (ON bit), `dhd:key:<id hex 4>:down|up` and `dhd:onkey:<n>:down|up`
  (state tracking per fader, forgotten at each connection), in addition to `dhd:frame:<hex>`; nothing for the meters or C8. Client 0.2.6.

## Rejected
- **ECP**: this is not that console (RM4200D / Series 52); port 2008 and the `0x110E0000` command have no reason to exist on the RM2200D.
- **GPIO as the first path** (console GPO → serial box → `--gpio`): wiring, a box and one GPO per fader to configure on the console;
  remains the fallback if the TCP stream did not carry the fader starts.
- **Reverse engineering `RM2200D.exe`**: long, legally fragile and unnecessary as long as a capture of the stream is enough to learn the frames.
- **Decode first, deliver afterwards**: without the console at hand, nothing would have come out; learning by example works today and the
  full decoding will come from the capture.

## Consequences and limits
- ~~As long as no capture of the real console exists: the `Blocks16` splitting is a hypothesis, the learned frames are opaque, the
  numbering of faders 3–16 is a deduction~~ — **resolved on 2026-09-24** ("Decoded protocol" section): `Dhd` splitting, faders and ON keys
  named, no more inference. **Still unknown**: the meaning of the C8 message (informative only), the scale of the meters (raw value), the keys of the
  strips other than ON and those of the central section (identifiers to listen for, or learned frame), and the console ← studio app direction (LED, CUE), which
  still does not exist. The format of the capture lines is stable (raw TCP reads, escapes included): it is the ground truth.
- **Addendum 2026-09-24 (visible capture)**: the operator's first capture was "not saved" and "Ouvrir le dossier" had no effect. The file
  only existed at the first frame, the box ticked without an open link wrote nothing, and the folder was passed as an argument to `explorer.exe`.
  Now ticking the box creates the file instantly (line `INFO capture activee`), the section writes where the capture goes (current file, "starts
  at connection", folder), "Ouvrir le dossier" opens the folder itself through the shell with a written state, and **"Copier les dernières trames"**
  puts the last 200 frames (local time + hexadecimal) on the clipboard to paste them straight into the conversation. Client 0.2.5.
- A fader already open when the studio app starts triggers nothing; its closing is an edge (unknown state → closed) and stops the deck if the rule says so.
- The tests cover the splitting (alignment, realignment, raw), the link on a local `TcpListener` (frames, counters, capture, reconnection, shutdown,
  UDP), learning (noise, toggle, priming, numbering), recognition (edges, debounce), the service (Pulse / Tally, PFL, cart wall,
  guards, hot application), the Paramètres section (guided learning, import / export, read-only) and its rendering at 1280 × 720 and 1024 × 640
  in each skin.

## Addendum of 2026-10-01 — Paramètres › Console: rules first (2026-10 rework, batch E)
- The operator comes to set **rules**, not to read frames: the link fits in one line ("Liaison · Connectée depuis 15:21:45 · DHD
  RM2200D 192.0.2.10:2200 · … ", Connecter, Déconnecter, which always act immediately) and "Réglages et diagnostic ▸" unfolds the
  driver, address, port, splitting, UDP 2201 search, capture, "Copier les dernières trames" and the plain-language monitor. The pane
  is unfolded by default as long as neither driver nor address is entered (`ConsoleSettingsViewModel.ShowLinkDetails`).
- Rules list for reading (cells wrapped rather than cut) and **details of the chosen rule in a pane on the right** (below the list in
  Compact): it is no longer below the fold. No more green in the section (Connecter, Ajouter une règle, Apprendre… are
  secondary): the window's green is Enregistrer. Importer / Exporter move into the section header.
- Deleting a rule: `Confirm("Supprimer la règle « … » ?", …, "Supprimer la règle", Destructive)`. "… puis Enregistrer" messages
  in sentence case. Behaviour, protocol and the `console.json` file unchanged.
