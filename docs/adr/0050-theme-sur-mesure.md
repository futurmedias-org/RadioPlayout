# ADR-0050 — Custom studio app theme: one manifest, a palette composed on the studio app, a safeguard

**English** · [Français](0050-theme-sur-mesure.fr.md)

**Date**: 2026-11-05 · **Status**: Accepted, revised on 2026-12-24 (the palette is composed on the studio app, without a server) · **Origin**: from the studio app, any
user describes in a few words the theme they want ("midnight blue with orange accents"); the studio app applies it as a preview, and keeps it under a name
in its settings.

## Context
- The Avalonia studio app takes its colours from `Design/Tokens.axaml` and `Design/FluentOverrides.axaml`. The views hold them massively through `StaticResource Brush.*`.
- A palette composed from a sentence, or read back from a settings file, is untrusted data, and an on-air studio app cannot become unreadable.
- A theme concerns only the studio app: it must not depend on the network, the server or a permission.

## Decisions

### A single file: the manifest
`Radio.Contracts/ThemeManifest.cs` describes **all** the elements of the theme: key, role in a few words, original value, group, nature. Three natures:

| Nature | What |
|---|---|
| `Proposed` | What a theme chooses: the 8 backgrounds and hairlines, 4 texts, the accent (`Cue`, `Cue.Fill`), `Info`, the focus, the selection, the hover. **Only these are saved.** |
| `Derived` | Computed (`Same`, `Mix`, `Alpha`): backgrounds tinted with the accent, variants of the primary button, waveforms, lists, scroll bars and Fluent accents. |
| `Fixed` | Never changed: ON AIR, PRÊT, WARNING, ERROR, modes, item kinds, level meters, markers, playhead, veil. |

A studio app test (`ThemeManifestTests`) compares the manifest with the two AXAML files, key by key, in order, value by value, and checks at run time that every
key really is a `SolidColorBrush` of the application resources: the manifest cannot drift. Adding a brush without declaring it there makes this test fail.

### The palette is composed on the studio app
`ThemeComposer` (`src/Client/Radio.Client.Core/ClientThemes.cs`) reads the colours named in the description: bleu (blue), nuit (night), marine (navy), cyan, turquoise, émeraude (emerald),
sapin (fir), vert (green), jaune (yellow), doré (golden), orange, rouge (red), bordeaux (burgundy), rose (pink), mauve, violet (purple), gris (grey), noir (black). The first gives the backgrounds, the one after "accent" gives the accent.
No colour recognised: nothing changes, and the studio app writes the list of those it understands. The result is immediate, reproducible, and works offline,
in demo mode as when connected to a server, whatever the account.

### The safeguard
`Radio.Contracts/ThemeGuard.cs` judges every palette, whether just composed or read back from the settings (the file may have been changed by hand):
- proposed keys only (an unknown or fixed key is ignored); colour `#RRGGBB` or `#AARRGGBB`, made opaque; more than a quarter of the values missing or invalid: **refusal**,
  otherwise the original value for the missing ones, and it is said;
- contrasts of `ThemeManifest.ContrastRules`, all met by the original theme (test): AA 4.5:1 for the text and the air colours on their backgrounds, white on the solid of
  the accent; 3:1 for the focus; 2:1 for disabled text, outside AA's scope but which must stay distinct;
- correction first, and it is written in the preview: the backgrounds darken **all by the same factor** so that the layers keep their gap, an unreadable text
  lightens, then its background darkens. Replayed on its result, the correction changes nothing more.
- `Repair` corrects (a proposal); `Validate` corrects nothing (a saved theme: unreadable = original theme).

### Meaning of the air colours: fixed, and red reserved
ON AIR, ERROR, PRÊT, WARNING, the modes and the item kinds are **fixed**, at the exact value of the original theme. A theme that contained them
would see them ignored. Rather than a controlled hue, more flexible but which would also have put all the derivatives written in hard (edges, backgrounds of air buttons) out of tune, it is the backgrounds that adapt.
In addition, **red is reserved** for ON AIR and errors: the accent, the selection and the focus leave the hue band 325°–20° (moved just beside it, and it is said), and a background in
this band loses its saturation. The rest is not forbidden: "orange accents" must stay possible, and a state is always also read by its label (ADR-0024).

### The studio app stays a dark theme
A direct consequence: ON AIR (#FF4A4A) at 4.5:1 asks for backgrounds of luminance 0.02 at most. A request for a light theme gives its dark version, and the studio app says so. This is also what keeps readable the
colours left hard-coded, all designed for a dark background, and the keys of the Fluent theme in dark variant that the studio app does not remap. The light theme remains another project.

### Application: change the colour of the brushes in place
`ThemeApplier` (studio app) changes `SolidColorBrush.Color` on the instances already present in the application resources: `StaticResource` gives the same instance, the whole screen follows live,
without reloading or rewriting a view. **Checked by real headless Skia renders** (`ThemeApplyTests`): an already open screen, all the screens, editors with waveforms; no original background
remains on screen, and the original theme renders the same colours. Fluent's accents (`SystemAccentColor*`), which are colours read by `DynamicResource`, are replaced in the application
resources. Hand-drawn controls are redrawn, because they sometimes derive an opacity at render time.

Six brushes are added to the 72 of `Tokens.axaml` to get the accent out of the styles: `Cue.Line`, `Cue.Fill.Border`, `Cue.Fill.Hover`, `Cue.Fill.HoverBorder`, `Cue.Fill.Pressed`, `Info.Line` (same original values). The
copies of `Color.*` as brushes in the library become aliases of the `Brush.*` (test: no more `{StaticResource Color.` outside `Tokens.axaml`).

### On the studio app
- **Paramètres** › **Apparence** ("Settings" › "Appearance"): description, **preview applied to the whole studio app**, then **Garder** ("Keep"; a name, two themes of the same name are told apart) or **Annuler**
  ("Cancel"; the exact state from before). Theme list: take up again, delete (confirmation). Nothing is kept without agreement. A kept theme is saved right away, outside the draft of the settings.
- `ClientConfig.ThemePresets` (the proposed values only: the rest is recomputed, so a new token follows by itself) and `ActiveThemeId`. Source-generated serialisation.
- Active theme applied at startup, **before the first window**. Gone or unreadable: original theme, and **Paramètres** › **Apparence** says why.
- **The return to the original theme always stays reachable**: a button in hard-coded colours, on purpose; a command of the palette (Ctrl+K), from any screen; launch option `--theme-origine`.

## Consequences
- Adding a brush to the studio app = adding it to the manifest, or the test fails; choosing its nature forces you to ask whether it should follow the theme.
- What remains hard-coded does not follow the theme: mostly derivatives of fixed colours (edges and backgrounds of the air buttons and banners, state pills), consistent since these colours do not change; `#CCFFFFFF` on the primary
  buttons, readable because the safeguard keeps the accent's solid dark enough for white; the veil `#E00A0C0F` of the file drop, dark on all themes; the Fluent keys not remapped, in dark variant.
- The server keeps nothing: a theme lives on one studio app, another studio app does not see it. Sharing it between studio apps would be another project.

## Ruled out
- **Letting a theme choose all the brushes**: far more ways to go wrong, and air colours that would change meaning.
- **Composing the palette on the server** (first version of this decision, removed from the contract in 1.39): a network dependency and one more permission for a
  setting that concerns only the studio app.
- **Rewriting the views with `DynamicResource`**: 600 references to change, with no gain, since changing the colour in place is enough.
