# radio-ui

**English** · [Français](ARCHITECTURE.fr.md)

The Rust studio app interface must be identical to that of the C# client. So it does not rewrite it: it reads the same `.axaml` files and reproduces the part
of Avalonia 11.3.22 that they use.

## Why this is possible

- The screens use a regular subset of Avalonia: about sixty types, nine markup extensions, simple selectors.
- Avalonia draws with Skia and shapes text with HarfBuzz. `skia-safe` and `harfrust` give the same pixels, provided they use the same settings
  ([`src/text`](src/text)) and the same Skia.
- The Fluent theme is itself in XAML, under the MIT licence. Its templates, copied unchanged into [`theme/fluent`](theme/fluent), load like the screens.

## The stages

| Module | Role | Status |
|---|---|---|
| `xaml` | AXAML file → object tree, without interpretation | done |
| `value` | typed values, conversions from XAML text | done |
| `registry` | types, properties, default values of Avalonia and of the studio app, read from [`types/`](types) | done |
| `tree` | elements, properties and their priorities, classes, pseudo-classes, logical and visual trees | done |
| `style` | resources, selectors, styles, `ControlTheme`, templates | done |
| `loader` | XAML objects → elements, styles, resources; bindings kept in the tree | done |
| `text` | fonts, line wrapping, breaking, alignment, runs of different styles | done; no underline or highlight, which the studio app does not use |
| `layout` | measure and placement, with Avalonia's rounding; virtualised lists | done |
| `render` | drawing with Skia, and what must be redone | done |
| `controls`, `views` | what an Avalonia control or the code of a view computes: templates, containers, size classes, studio app converters | done |
| `model` | what the ViewModels in Rust expose to the views: properties, lists, actions, clocks | done |
| `tree/bindings` | bindings, in both directions | done |
| `reactive` | who read what: redo only what depends on a change | done |
| `input` | mouse, keyboard, focus, tabbing, shortcuts, access keys, drag and drop, clipboard, timers | done |
| `behaviour` | what each control does with these events: buttons, lists, menus, fields, calendar, popups, title bar | done |
| `data_grid` | the library grid, a separate Avalonia package | done for what the studio app uses of it |
| `instruments` | controls that the studio app draws itself: waveforms, marker editor, mix and voice tracks, dials, level meters, QR code | done |
| `window`, `files` | system windows (`winit`), clipboard, file pickers | done; tried on Linux (X11), only compiled for Windows and macOS |

The tree belongs to a single thread. An element is designated by an identifier in an arena: no reference counting, no cycles.

## Redo only what changes

A value is computed when it is asked for. During the computation, [`reactive`](src/reactive.rs) notes what it reads: a property of an element, a class, a position, an
`Observable` of a ViewModel. When one of these reads changes, the computation is marked, and those that depend on it are "to check": if the result is the same, nothing goes
further. The measure, the placement, the composition and the drawing of each element are four computations of this kind. So no property has to say whether it affects the
layout (`AffectsMeasure`, `AffectsRender`): this is deduced from what the control reads.

`Tree::layout` redoes the marked measures and placements, like Avalonia's `LayoutManager`. `Tree::redraw` redraws only the touched rectangles, on an image kept from one time to the
next; `Tree::draw` redraws everything.

A control drawn as one block (a waveform, a track) is compared stroke by stroke: each stroke leaves a mark ([`render/marks.rs`](src/render/marks.rs)), and only the marks
that change are redrawn. A playhead thus costs only its column of pixels.

Cost of a change on the air, **Antenne** ("On air") screen at 1920 × 1080, on one core (`cargo bench -p radio-ui --bench frame_cost`):

| What changes | Before (redo everything) | Now | Pixels redrawn |
|---|---|---|---|
| level meter | 16 ms | 0.09 ms | 245 |
| big counter | 16 ms | 0.21 ms | 30,806 |
| waveform playhead | 16 ms | 0.27 ms | 1,661 |
| marker editor playhead, full screen | — | 0.45 ms | 71,723 |
| a value with no effect on screen | 16 ms | 1 to 6 µs | 0 |

The studio app clock ticks at 25 Hz (40 ms). `tests/incremental.rs` changes values at random and checks that a partial update gives the layout and the pixels of a
full update.

## Writing a ViewModel

[`tests/view_models.rs`](tests/view_models.rs) contains a complete example, and the view that goes with it. The move from C# to Rust:

| C# (CommunityToolkit.Mvvm) | Rust (`radio_ui::model`) |
|---|---|
| `[ObservableProperty] private string _title;` | `title: Observable<String>`; `title.get()`, `title.set(...)`, `title.with(\|t\| ...)` |
| `partial void OnTitleChanged(string value)` | `this.title.changed(&Rc::downgrade(&this), Self::on_title_changed)` in `new` |
| `public string Remaining => ...` and `[NotifyPropertyChangedFor]` | a method, declared `fn remaining` in `bindable!`; nothing to announce, it follows what it reads |
| `OnPropertyChanged(nameof(X))` for an ordinary state | `Trigger`: `track()` in the read, `raise()` after the write |
| `ObservableCollection<T>` | `ObservableList<T>`: `push`, `insert`, `remove`, `move_item`, `set`, `replace_all` |
| `[RelayCommand(CanExecute = nameof(CanPlay))]` | `Command::new(this, Self::play).when(this, Self::can_play)` |
| `[RelayCommand] async Task SaveAsync()` | `Command::future(this, Self::save)`; busy until the task has finished |
| `NotifyCanExecuteChanged()` | unneeded if `can_play` reads only `Observable`s; the method exists for the rest |
| `vm.PropertyChanged += ...` | `vm.title.subscribe(...)`: the subscription ends when you drop what it returns |
| `if (e.PropertyName is "A" or "B")` | `watch(\|\| (vm.a.get(), vm.b.get()), \|valeurs\| ...)`, once per turn of the thread |
| `Dispatcher.UIThread.Post` | `Dispatcher::post`; from another thread, `Dispatcher::remote()` gives something to post with |
| `DispatcherTimer` | `Dispatcher::every(durée, ...)`, stopped when you drop the `Timer` it returns |
| `await Task.Delay` | `delay(durée).await` |
| base class | a field, and `..base` in `bindable!` |
| `record` | `bindable!(record Type { ... })` with `#[derive(PartialEq)]` |
| `enum` | `bindable_enum!`, then `Ui::set_enum` for `x:Static` |

```rust
struct DeckViewModel {
    title: Observable<String>,
    is_on_air: Observable<bool>,
    play: Command,
}

bindable!(DeckViewModel: IDeck { title, is_on_air, play, fn remaining_text });

impl DeckViewModel {
    fn new() -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            title: Observable::default(),
            is_on_air: Observable::new(false),
            play: Command::new(this, Self::play_now).when(this, Self::can_play),
        })
    }

    fn can_play(&self) -> bool {
        !self.title.with(String::is_empty) && !self.is_on_air.get()
    }
}
```

- A ViewModel lives on the interface thread, in an `Rc`. Another thread holds none: it posts what it has learned.
- The Rust names answer the C# names that the views cite: `is_on_air` for `IsOnAir`. The type names of the templates (`DataType="vm:IDeck"`) are those of `bindable!`.
- An equal value notifies nobody, like `SetProperty`.
- `changed` and `subscribe` answer right away, in the order of registration; a view updates only at the next `Tree::layout`.
- A list keeps the containers of the items that remain. An `Rc` is recognised by its identity, a `record` by its content.
- A binding writes to its ViewModel only if its property does so by itself in Avalonia (`TextBox.Text`, `IsChecked`, `SelectedItem`...) or if `Mode` says so.
- The application gives [`Ui`](src/ui.rs) its enumerations (`set_enum`), its other static members (`set_member`) and its converters (`set_converter`). Those of the C# client
  and the view of each ViewModel (`ViewLocator`) are already in [`src/views/converters.rs`](src/views/converters.rs).
- In a test, `Dispatcher::advance(durée)` makes time pass without waiting.
- A binding that cites an unknown member stops nothing, as in Avalonia, but it is noted: `ui.take_binding_failures()` returns the element, the type and the member. To check
  in the test of each screen: `assert!(ui.take_binding_failures().is_empty())`. An absent object is not a fault.

## Events and view code

`tests/input` shows each control at work. For the code of a view (`.axaml.cs`):

| C# | Rust |
|---|---|
| `Click="OnAdd"` in `CartsPage.axaml` | `ui.set_handler("CartsPage.OnAdd", \|tree, id, event\| ...)` |
| constructor, after `InitializeComponent` | `ui.set_code("CartsPage", \|tree, id\| ...)` |
| `OnDataContextChanged`, `OnAttachedToVisualTree` | `ui.set_ready_code(...)`, just before the first measure |
| `control.PointerPressed += ...` | `tree.on(id, EventKind::PointerPressed, ...)`; `add_handler` for the `Tunnel` phase and events already handled |
| `OnPropertyChanged`, `TextChanged`, `SelectionChanged` | `tree.on_change(id, propriété, ...)`, on the next turn |
| `DispatcherTimer`, `Dispatcher.UIThread.Post` of a view | `tree.after`, `tree.every`, `tree.post` |
| `DragDrop.DoDragDrop` | `tree.start_drag(données, effets, fin)` |
| `WindowTitleBar.Attach(bar)` | `radio_ui::attach_title_bar(tree, bar)` |

- Positions in a text are in bytes, not in UTF-16 units.
- A date goes through the bindings as ISO text (`2026-12-25`). The current day is the studio app's, or the `DateTime.Today` member.
- Hover changes with the mouse and after a draw: an element that passes under a still mouse is hovered at the `tick` that follows the frame.
- Theme and application transitions advance with `tick`; `Ui::set_reduced_motion` turns off the application's.
- Drags stay inside the application. Files coming from the system enter through `drag_entered`, `drag_over` and `dropped`.

## The window

```rust
window::run(move |windows| {
    let id = windows.open(tree, WindowOptions { position, icon, on_closing, on_placed, ..WindowOptions::default() });
})?;
```

A window shows a tree. The root, a `Window`, gives the title, size, bounds and state; `tree.set_window_state` maximises it, and the property follows the operator
if they do it themselves. `Windows` can be copied into a ViewModel: each request (open, activate, close, `run` on a tree) is carried out at the end of the turn. `on_closing` can
refuse a closing; `place`, `screens` and `on_placed` give the means to keep and restore the position of a window.

- `winit` gives the windows and the events of the three systems. The image is drawn in memory, by the same code and with the same pixels as the tests, then `softbuffer`
  copies what has changed: 5 µs for a level meter, 1.7 ms for a whole 1920 × 1080 screen. No graphics driver is involved.
- Popup windows (menus, lists, tooltips) are placed in the image of their window. They do not go beyond it, whereas an Avalonia window goes to the edge of the screen:
  near the bottom of a window that is not maximised, a list opens upwards sooner than in the C# client.
- On Windows, the frame is the one Avalonia draws (`TitleBar`, `CaptionButtons`); on macOS, the system buttons sit on the content; on Linux, the system keeps
  its frame, as with Avalonia. `WindowFrame::Drawn` forces the first, to try it everywhere.
- On Windows, the system holds the loop while the title bar is held: a thread wakes it at the time of each timer, and the counters advance.
- The system does not announce the mouse during a file drag. Its position is asked of Windows; elsewhere, it is the last known one.
- `skia-safe` 0.37.0 has no precompiled Skia for Apple-silicon Macs: it must be compiled there, or the Intel version shipped.

`cargo test -p radio-ui --test window` opens a real window if there is an X screen (`xvfb-run -a` provides one), plays gestures in it through the server, and compares the screen with what
the tree draws: not one pixel differs, at 100% and at 150%. Without the `window` feature, the library needs no window system.

`types/avalonia.txt` and `types/application.txt` come from `reference-ui --types`, which reads them in the assemblies: redo them when Avalonia or a studio app control
changes.

## The Skia version

`skia-safe` stays at 0.37.0, which contains Skia m88, like the SkiaSharp 2.88.9 of the C# client. A recent Skia computes rounded edges differently (up to 28 levels
of difference) and rounds translucent colours instead of truncating them. With the same version, everything is identical.

That leaves FreeType. On Linux, `skia-safe` takes the system one; SkiaSharp contains 2.10.4. A few outlines of JetBrains Mono differ by a fraction of a pixel. With
a FreeType 2.10.4 loaded through `LD_LIBRARY_PATH`, the tests find not one differing pixel; with the system one, the files affected have a tolerance, written next to
its cause in `tests/golden.rs`. The studio app does not ship 2.10.4, which has known vulnerabilities. Windows and macOS draw the glyphs themselves, for both clients.

## The proof

[`tools/reference-ui`](../../tools/reference-ui) loads an AXAML file with the real C# application and produces two files:

- `nom.layout`: each visual element, with its position and size. A hidden element has only its name there: Avalonia leaves it the room it had before;
- `nom.png`: the image, once the transitions are over and the window is fully redrawn.

A test loads the same AXAML with `radio-ui` and compares the two. When a difference appears, fix the layout before the image: it is almost always the layout.

- `tests/golden`: small files, one per subject.
- `tests/screens`: all the views of the studio app, without a ViewModel, in a normal window, a large one, and on a screen enlarged to 150%.
- `tests/session`: the studio app window with the demo session of the C# client (`DemoPost`). The tool also writes what the views read from the ViewModels, and the test
  gives these same data to the same bindings, lists, templates and converters.
- `tests/input`: gestures (`nom.input`) played on a small view (`nom.axaml`) by the real Avalonia then by `radio-ui`. At each `shot`, the layout, the
  pseudo-classes, the text cursors and the image of each window are compared. The commands are described at the top of
  [`Input.cs`](../../tools/reference-ui/Input.cs). The `Tag` of a view adds code to it: a drag scene, a grid, an instrument.
- `tests/controls.rs`, `tests/data_grid.rs`, `tests/instruments.rs`: the tests of the C# client that concern only controls.

```bash
cd rust
dotnet build tools/reference-ui -c Release
ui=$PWD/tools/reference-ui/bin/Release/net8.0/reference-ui.dll
dotnet $ui crates/radio-ui/tests/golden crates/radio-ui/tests/golden/*.axaml
dotnet $ui --screens crates/radio-ui/tests/screens/1280x720@150 1280 720 150
dotnet $ui --session crates/radio-ui/tests/session 1280 720 antenne cartoucheur piges parametres aide
dotnet $ui --input crates/radio-ui/tests/input crates/radio-ui/tests/input/*.axaml
RADIO_UI_REDUCE=1 cargo test -p radio-ui --test session   # ne garde que les membres lus
RADIO_UI_GOLDEN=Shell cargo test -p radio-ui --test screens -- --nocapture
```

The image obtained is kept in `target/tmp/golden`. The texts that the C# code gives to the views (`x:Static`) are read from its sources by the test; the application
will give them through `Ui::set_member`.
