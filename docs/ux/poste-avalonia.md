# The Avalonia studio app: how the code is organised

**English** · [Français](poste-avalonia.fr.md)

Guide to changing the studio app interface. The screen rules are in the [interface principles](PRINCIPES.md), the tokens in the
[design system](design-system.md).

## Two projects

- `src/Client/Radio.Client.Presentation`: ViewModels, screen services, demo stores, shell (navigation, palette, banners), shortcut
  catalogue. No interface framework: everything is tested there without a window.
- `src/Client/Radio.Client.Desktop`: the Avalonia application.

| Folder of `Radio.Client.Desktop` | Content |
|---|---|
| `Composition/` | `AppHost` (injection), `AudioHost` (engine and drivers), `StationLauncher` (demo or server) |
| `Platform/` | system services: interface clock, clipboard, files, dialogs, audio driver choice, update |
| `Design/`, `Controls/` | design system and controls |
| `Views/` | one folder per domain: `Shell`, `Connect`, `Antenne`, `Library`, `Editors`, `Programming`, `Airchecks`, `Settings`, `Help` |

## Principles

- **Strict MVVM.** A view has only visual code. Every decision is in a ViewModel, which exposes a state (`StateTone`, `Severity`) and knows neither a colour
  nor a control.
- **Compiled bindings everywhere**, with `x:DataType` on every view and every template.
- **No reflection.** Both projects are `IsAotCompatible`: services registered by hand in `AppHost`, views registered in `ViewLocator`, JSON generated at
  compile time.
- **A single clock.** The counters follow `IUiClock`; no timer per control.
- **Dialogs inside the window**, through `ConfirmAsync`: the air stays visible and continues. Never a dialog on the air path.
- **No secret in the studio app.** Everything that matters is checked by the server.

## Adding a screen

1. **ViewModel** in Presentation, derived from `ScreenViewModel`. `OnActivated` loads on the first visit.
2. **View** in `Desktop/Views/<Domain>/`, with only the tokens and classes of the design system.
3. **Registry**: one line in `ViewLocator.Views`.
4. **Navigation**: an `AddNav` entry in `ShellViewModel`, and its actions in the palette (`BuildPalette`).
5. **Keys**: register them in `ShortcutCatalog`. The help displays them by itself, and the tests refuse a contradiction.
6. **JSON**: any new type exchanged with the server is added to `ClientApiJson` (`Radio.Client.Core/ClientJson.cs`).
7. **Tests** in `tests/Radio.Client.Desktop.Tests`. `Every_navigation_screen_has_a_registered_view` fails if the view is missing.

## Keyboard

`Views/Shell/KeyRouter.cs` receives every key before the controls and gives it to the first one that takes it: dialog, reconnection pane, palette (Ctrl+K), help
(Ctrl+F1), current screen, input field, then the air shortcuts. On a screen that gives the keys another meaning (library, editors), only
the common keys get through: FADE, STOP, modes and navigation. Space never starts PLAY NEXT there.

No gesture is hard-coded in a view: `{c:Key Ctrl+S}` for a key or a tooltip, `{c:Gesture Ctrl+P}` for a menu. They are written according to the system
("Ctrl+S" on Windows, "⌘S" on macOS).

## Detaching a screen

A screen of the rail can go into its own window, on the second display. It is the same ViewModel with a new view: selection and headphone preview continue.
`ShellViewModel.DetachedScreens` is the source of truth, `DetachedWindows` opens and closes the windows by following it. The editors (Cue, Mix, Voice track) stay in the
main window.

## Reconnecting without cutting the air

When the session expires, a banner offers **Se reconnecter** ("Reconnect") and the login screen opens in a pane, without a veil: the air continues and stays visible.
See [ADR-0016](../adr/0016-api-rest-websocket-securite.md).

## Checking against a real server

A few tests play against a `radio-server` started separately. They do nothing without `RADIO_LIVE_SERVER`. **Never against an on-air server**: they take
the air and modify the station.

1. Start a server on a throwaway SQLite database, with a station and test accounts ([Development](../developpement.md#run-the-server-with-sqlite)).
2. Give its address and accounts: `RADIO_LIVE_SERVER`, `RADIO_LIVE_STATION`, `RADIO_LIVE_HOST`, `RADIO_LIVE_HOST_PASSWORD`, `RADIO_LIVE_OBSERVER`,
   `RADIO_LIVE_OBSERVER_PASSWORD`. Some tests ask for others: the comment at the top of their class cites them.
3. Run `dotnet test tests/Radio.Client.Desktop.Tests` or `tests/Radio.Client.Tests`.
