# ADR-0018 — Studio app configuration v2: one device per bus, Settings window, remappable shortcuts

**English** · [Français](0018-configuration-poste-v2.fr.md)

> [!NOTE]
> Decision written for the first studio app, since replaced by the Avalonia studio app (`src/Client/Radio.Client.Desktop`). The ergonomic choices still
> hold; the files, controls and classes cited here may have been renamed or have disappeared.

**Status**: accepted (2026-09-21)

**Decisions**:
- **A versioned `client.json` file** (`configVersion: 2`), migrated on read: the old single device (v1) becomes the one for PFL and the cart wall, and
  the air stays on the default device. The v1 fields are never rewritten. Everything editable in the Settings window has a **validation rule** in French
  (`ClientConfig.Validate`); nothing is written as long as a rule fails.
- **One device per bus** (ANTENNE ("air"), PFL / headphones, CARTWALL) with API (shared WASAPI, exclusive, ASIO) and latency, plus the microphone. An
  ASIO driver imposes its API. The engine sample rate stays fixed at launch (that of the air, otherwise of the PFL): hot reconfiguration closes and
  reopens the bus output (`AudioEngine.CloseOutput` added); if the new device refuses (different rate, exclusive mode busy), the old output is
  reopened and the setting is announced as "au prochain lancement" ("at next launch"). **The air output never changes while the studio app holds the
  air** (explicit refusal, section locked).
- **A TESTER ("Test") button per bus**: a 0.6 s beep (generated WAV, 1 kHz, −6 dB) played on the bus with the displayed settings, never on the air when
  it is held. It is the only honest way to check the wiring without guessing.
- **Remappable shortcuts** through a catalogue (`ShortcutCatalog`: stable key, label, default gesture); only the overrides are written to the file;
  gestures are checked by the shortcut reader, duplicates refused; JSON export / import to duplicate a studio app. The cart wall keys (F1–F12,
  Shift+F1–F12) stay fixed: they are written on the slots.
- **Voice tracking**: gate, compressor, limiter and low cut exposed (a subset of `VoiceProcessorSettings`), applied at the next take (the recording
  chain is recreated), configurable takes folder.
- **Window** reachable before login (PARAMÈTRES ("Settings") button on the login screen) and from the air (Ctrl+,; `--settings` at launch for
  screenshots); ENREGISTRER ("Save") = validate, apply, write, close; APPLIQUER ("Apply") keeps the window open.

**Alternatives rejected**: a mandatory restart for any audio change (unacceptable in the studio for the headphones or the cart wall); a full hot
recreation of the engine (would cut the air in local studio mode and lose the preloaded players); shortcuts in XAML `KeyBinding` only (impossible to
change without recompiling); default tabs (outside the theme).
