using System.Globalization;
using System.Text;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Markup.Xaml;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Desktop;

namespace Radio.ReferenceUi;

/// <summary>
/// Joue les gestes d'un fichier « nom.input » sur « nom.axaml », et ecrit a chaque « shot » la mise en page, l'etat et l'image de la fenetre et des fenetres surgies.
/// Une commande par ligne ; <c>#</c> commence une remarque :
/// <c>move x y</c>, <c>down [bouton]</c>, <c>up [bouton]</c>, <c>click x y [bouton]</c>, <c>wheel dx dy</c>, <c>key Ctrl+A</c>, <c>keydown X</c>, <c>keyup X</c>,
/// <c>text ...</c>, <c>compose ...</c> (texte que la methode de saisie prepare ; rien l'abandonne), <c>wait ms</c>, <c>on n</c> (0 la fenetre, 1 la premiere fenetre surgie), <c>hold Ctrl+Shift</c>, <c>set Element.Propriete valeur</c>
/// (voir <see cref="InstrumentScene"/>), <c>shot nom</c>, <c>state nom</c> (sans image).
/// </summary>
internal static class InputPlayer
{
    /// <summary>Fenetres surgies, dans l'ordre de leur ouverture.</summary>
    private static readonly List<PopupRoot> Popups = new();

    public static void Play(string file, string folder)
    {
        Directory.CreateDirectory(folder);
        Control.LoadedEvent.AddClassHandler<PopupRoot>((popup, _) => { if (!Popups.Contains(popup)) Popups.Add(popup); });
        Control.UnloadedEvent.AddClassHandler<PopupRoot>((popup, _) => Popups.Remove(popup));
        // Sans ecran, l'horloge des transitions avance trop peu entre deux images : une bulle d'aide resterait a moitie transparente.
        Control.LoadedEvent.AddClassHandler<ToolTip>((tip, _) => tip.Transitions = null);
        var root = AvaloniaRuntimeXamlLoader.Parse<Control>(File.ReadAllText(file), typeof(App).Assembly);
        var window = root as Window ?? new Window { Content = root, SizeToContent = SizeToContent.Manual, Width = 400, Height = 300 };
        DragScene.Attach(root);
        GridScene.Attach(root);
        var instruments = new InstrumentScene(root);
        // Une scene qui etend sa fenetre montre la barre de titre d'Avalonia, comme sur Windows.
        PopupWindows.TitleBarHeight = window.ExtendClientAreaToDecorationsHint ? window.ExtendClientAreaTitleBarHeightHint : 0;
        window.Show();
        if (PopupWindows.TitleBarHeight > 0) PopupWindows.Extend(window);
        if (root.FindControl<Control>("DragZone") is { } bar) Radio.Client.Desktop.Views.Shell.WindowTitleBar.Attach(bar);
        Program.Wait(100);
        new Player(window, Path.Combine(folder, Path.GetFileNameWithoutExtension(file)), instruments).Run(File.ReadAllLines(Path.ChangeExtension(file, ".input")));
        window.Close();
        Program.Wait(20);
    }

    public sealed class Player
    {
        private readonly TopLevel _window;
        private readonly string _prefix;
        private readonly InstrumentScene? _instruments;
        private TopLevel _target;
        /// <summary>Fenetre sous la souris.</summary>
        private TopLevel? _under;
        private Point _pointer;
        private RawInputModifiers _held;
        private RawInputModifiers _buttons;

        public Player(TopLevel window, string prefix, InstrumentScene? instruments = null)
        {
            (_window, _prefix, _instruments) = (window, prefix, instruments);
            _target = window;
        }

        public void Run(IEnumerable<string> lines)
        {
            foreach (string line in lines.Select(l => l.Trim()).Where(l => l.Length > 0 && !l.StartsWith('#')))
            {
                Play(line);
                Dispatcher.UIThread.RunJobs();
                AvaloniaHeadlessPlatform.ForceRenderTimerTick();
                Dispatcher.UIThread.RunJobs();
            }
        }

        private void Play(string line)
        {
            string[] words = line.Split(' ', StringSplitOptions.RemoveEmptyEntries);
            var mouse = words.Length > 1 && Enum.TryParse(words[^1], true, out MouseButton named) && !char.IsAsciiDigit(words[^1][0]) ? named : MouseButton.Left;
            switch (words[0])
            {
                case "move": MoveTo(words); break;
                case "down": Down(mouse); break;
                case "up": Up(mouse); break;
                case "click": MoveTo(words); Dispatcher.UIThread.RunJobs(); Down(mouse); Dispatcher.UIThread.RunJobs(); Up(mouse); break;
                case "wheel": _target.MouseWheel(_pointer, new Vector(Number(words[1]), Number(words[2])), _held | _buttons); break;
                case "key": Key(words[1], true); Dispatcher.UIThread.RunJobs(); Key(words[1], false); break;
                case "keydown": Key(words[1], true); break;
                case "keyup": Key(words[1], false); break;
                case "text": _window.KeyTextInput(line[5..]); break;
                case "compose": Compose(line.Length > 8 ? line[8..] : null); break;
                case "hold": _held = words.Length > 1 ? KeyGesture.Parse(words[1] + "+A").KeyModifiers.ToRaw() : RawInputModifiers.None; break;
                case "on": _target = words[1] == "0" ? _window : Popups[int.Parse(words[1]) - 1]; break;
                case "wait": Program.Wait(int.Parse(words[1])); break;
                case "set": _instruments!.Set(line[4..]); break;
                case "shot": Shot(words[1], true); break;
                case "state": Shot(words[1], false); break;
                default: throw new InvalidOperationException("Commande inconnue : " + line);
            }
        }

        private void Compose(string? text)
        {
            var box = (TextBox)_window.FocusManager!.GetFocusedElement()!;
            box.GetVisualDescendants().OfType<Avalonia.Controls.Presenters.TextPresenter>().First().SetCurrentValue(Avalonia.Controls.Presenters.TextPresenter.PreeditTextProperty, text);
        }

        /// <summary>Champs de texte d'une fenetre : curseur, selection (en unites UTF-16) et texte.</summary>
        private static void DescribeTexts(TopLevel window, StringBuilder text)
        {
            foreach (var box in window.GetVisualDescendants().OfType<TextBox>())
                text.Append(CultureInfo.InvariantCulture, $"texte {box.CaretIndex} {box.SelectionStart} {box.SelectionEnd} {box.Text?.Replace("\r", "\\r").Replace("\n", "\\n")}\n");
            foreach (var block in window.GetVisualDescendants().OfType<SelectableTextBlock>())
                text.Append(CultureInfo.InvariantCulture, $"texte - {block.SelectionStart} {block.SelectionEnd} {block.Text}\n");
        }

        private void MoveTo(string[] words)
        {
            _pointer = new Point(Number(words[1]), Number(words[2]));
            // Le systeme previent la fenetre que la souris quitte pour une autre.
            if (_under is not null && _under != _target) PopupWindows.Leave(_under, _held | _buttons);
            _under = _target;
            _target.MouseMove(_pointer, _held | _buttons);
        }

        private void Down(MouseButton button)
        {
            _buttons |= Flag(button);
            _target.MouseDown(_pointer, button, _held | _buttons);
        }

        private void Up(MouseButton button)
        {
            _buttons &= ~Flag(button);
            _target.MouseUp(_pointer, button, _held | _buttons);
        }

        private void Key(string text, bool down)
        {
            var gesture = KeyGesture.Parse(text);
            var modifiers = gesture.KeyModifiers.ToRaw() | _held;
            if (down) _window.KeyPress(gesture.Key, modifiers, PhysicalKey.None, null);
            else _window.KeyRelease(gesture.Key, modifiers, PhysicalKey.None, null);
        }

        private void Shot(string name, bool withImage)
        {
            Program.Wait(360);
            _instruments?.Refresh();
            var text = new StringBuilder();
            Program.Refresh(_window);
            if (withImage) _window.CaptureRenderedFrame()!.Save($"{_prefix}-{name}.png");
            Program.Describe(_window, 0, text, true);
            DescribeTexts(_window, text);
            int rank = 0;
            foreach (var popup in Popups)
            {
                rank++;
                var place = popup.PointToScreen(default);
                text.Append(CultureInfo.InvariantCulture, $"popup {place.X} {place.Y}\n");
                Program.Refresh(popup);
                if (withImage) popup.CaptureRenderedFrame()!.Save($"{_prefix}-{name}.{rank}.png");
                Program.Describe(popup, 0, text, true);
                DescribeTexts(popup, text);
            }
            File.WriteAllText($"{_prefix}-{name}.layout", text.ToString());
        }

        private static double Number(string text) => double.Parse(text, CultureInfo.InvariantCulture);

        private static RawInputModifiers Flag(MouseButton button) => button switch
        {
            MouseButton.Left => RawInputModifiers.LeftMouseButton,
            MouseButton.Right => RawInputModifiers.RightMouseButton,
            MouseButton.Middle => RawInputModifiers.MiddleMouseButton,
            _ => RawInputModifiers.None,
        };
    }

    private static RawInputModifiers ToRaw(this KeyModifiers modifiers) => (RawInputModifiers)modifiers;
}
