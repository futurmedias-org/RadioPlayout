# Studio app settings

**English** · [Français](parametres.fr.md)

Paramètres ("Settings", Ctrl+,) set up **this studio app**: everything is saved on the computer, and nothing changes for the others. A single **Enregistrer** ("Save", Ctrl+S) covers all the
pages; a dot flags what is waiting. The station's settings (broadcast outputs, Stereo Tool, accounts) are in the server's web administration, which opens from **Administration du serveur…**
("Server administration…").

## The pages

| Page | Settings |
|---|---|
| **Connexion au serveur** (Server connection) | Address, name of this studio app (under which it announces itself to the log file and on the air), mode offered at sign-in, certificate fingerprint and **Oublier l'empreinte** ("Forget the fingerprint"). **Ordre des stations** (station order) of the account on this studio app: see [Switching station](ecran-antenne.md#switching-station). |
| **Mises à jour** (Updates) | Studio app version, update address (empty = the server's), "Vérifier maintenant" ("Check now"). |
| **Sorties audio** (Audio outputs) | One device, one driver and one latency per output: air, headphone preview (PFL), cart wall. **Tester** ("Test") sends a beep to the chosen output. |
| **Micro et voice tracking** (Microphone and voice tracking) | Microphone input and channel, level on the air, voice processing (low-cut, gate, compressor, limiter), folder for voice recordings. |
| **Raccourcis** (Shortcuts) | One row per air command, key captured on press, conflicts flagged, "Tout remettre par défaut" ("Reset all to default"); import and export to equip another studio app. See [Keyboard shortcuts](raccourcis.md). |
| **Console de studio** (Studio console) | The DHD RM2200D console and its rules. See [The DHD console](console-dhd.md). |
| **Apparence et accessibilité** (Appearance and accessibility) | Custom theme, reduced animations, legibility. |
| **Fichiers et diagnostic** (Files and diagnostics) | Local cache, path mapping if the library is also mounted on this studio app, logs, studio app folder. |

## A custom theme

In **Apparence et accessibilité**, describe the colours you want, for example "bleu nuit avec des accents orange" ("midnight blue with orange accents"). The studio app builds the palette itself,
with no server, and applies it as a preview to the whole screen; **Garder** ("Keep") saves it under a name, **Annuler** ("Cancel") goes back to the previous state.

- It understands named colours: bleu (blue), nuit (night), marine (navy), cyan, turquoise, émeraude (emerald), sapin (fir), vert (green), jaune (yellow), doré (gold), orange, rouge (red),
  bordeaux (burgundy), rose (pink), mauve, violet (purple), gris (grey), noir (black). The first gives the backgrounds, the one after "accent" gives the accent.
- The studio app stays dark and legible: a palette that lacks contrast is corrected, and red stays reserved for ON AIR and errors.
- The original theme comes back from a button, through the command palette (Ctrl+K), or by launching the studio app with `--theme-origine`.

## Applying an audio setting

- The headphone preview and cart wall outputs change **live** (the output is closed and reopened).
- **The air output never changes while the studio app holds the air.**
- What cannot be applied live is announced as "au prochain lancement" ("at next launch").

## Where the settings are

In `%LocalAppData%\RadioPlayout\` on Windows, `~/.local/share/RadioPlayout` on macOS, or the folder given by `--settings-dir` or `RADIO_SETTINGS_DIR`. The installer and updates never touch it.

Decisions: [ADR-0018](../../adr/0018-configuration-poste-v2.md), [ADR-0045](../../adr/0045-audio-natif-miniaudio.md),
[ADR-0050](../../adr/0050-theme-sur-mesure.md).
