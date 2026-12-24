using System.Collections.Specialized;
using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Radio.Client.Core;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Ou ouvrir la fenetre d'un ecran qu'on vient de detacher : en plein ecran sur un ecran autre que celui de la fenetre principale, le moins occupe par les
/// autres fenetres detachees. Un seul ecran branche : une fenetre normale, centree, a deplacer a la main.
/// </summary>
public static class DetachedWindowPlacement
{
    public const double DefaultWidth = 1400;
    public const double DefaultHeight = 860;
    // Le plus petit espace que les ecrans connaissent dans la coquille (1280 × 720, moins le rail et les bandes), plus la barre de titre.
    public const double MinWidth = 1196;
    public const double MinHeight = 690;

    /// <param name="mainArea">Zone utile de l'ecran de la fenetre principale.</param>
    /// <param name="screens">Zones utiles des ecrans branches, le principal en premier.</param>
    /// <param name="busy">Zones utiles des ecrans ou se trouvent deja des fenetres detachees (une entree par fenetre).</param>
    public static (WindowOpening Opening, bool OnOtherScreen) Decide(PixelRect? mainArea, IReadOnlyList<(PixelRect Area, double Scaling)> screens, IReadOnlyList<PixelRect> busy)
    {
        var others = screens.Where(s => s.Area != mainArea).ToList();
        if (others.Count == 0)
        {
            var (w, h) = screens.Count > 0 ? Fit(screens[0]) : (DefaultWidth, DefaultHeight);
            return (new WindowOpening(false, null, w, h), false);
        }
        var target = others.OrderBy(s => busy.Count(b => b == s.Area)).First();
        var (width, height) = Fit(target);
        // Centree sur cet ecran : c'est sur lui que le systeme la met en plein ecran, et la qu'elle revient en quittant le plein ecran.
        var position = new PixelPoint(
            target.Area.X + (int)(target.Area.Width - width * target.Scaling) / 2,
            target.Area.Y + (int)(target.Area.Height - height * target.Scaling) / 2);
        return (new WindowOpening(true, position, width, height), true);
    }

    private static (double Width, double Height) Fit((PixelRect Area, double Scaling) screen) => (
        Math.Max(MinWidth, Math.Min(DefaultWidth, screen.Area.Width / screen.Scaling)),
        Math.Max(MinHeight, Math.Min(DefaultHeight, screen.Area.Height / screen.Scaling)));
}

/// <summary>
/// Les fenetres des ecrans detaches : elles suivent <see cref="ShellViewModel.DetachedScreens"/>, passent devant sur demande de la navigation et se ferment
/// avec la fenetre principale. Sans proprietaire : sur un seul ecran, la fenetre principale peut repasser devant.
/// </summary>
public sealed class DetachedWindows
{
    private readonly Window _main;
    private readonly Dictionary<ScreenViewModel, (DetachedScreenWindow Window, WindowPlaceTracker Place)> _open = new();
    private readonly Dictionary<ScreenViewModel, WindowPlacementConfig> _restoring = new();
    private ClientConfig? _config;
    private RootViewModel? _root;
    private ShellViewModel? _shell;

    public DetachedWindows(Window main)
    {
        _main = main;
        main.Closed += (_, _) => Use(null);
    }

    public IReadOnlyCollection<DetachedScreenWindow> Windows => _open.Values.Select(e => e.Window).ToList();

    /// <summary>Le fichier du poste ou garder les ecrans detaches d'une session a l'autre ; sans lui, rien n'est garde.</summary>
    public void KeepIn(ClientConfig config)
    {
        _config = config;
        Restore();
    }

    public void Bind(RootViewModel? root)
    {
        if (_root is not null) _root.PropertyChanged -= OnRootChanged;
        _root = root;
        if (_root is not null) _root.PropertyChanged += OnRootChanged;
        Use(root?.Shell);
    }

    private void OnRootChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(RootViewModel.Shell)) Use(_root?.Shell);
    }

    private void Use(ShellViewModel? shell)
    {
        if (ReferenceEquals(shell, _shell)) return;
        if (_shell is not null)
        {
            _shell.DetachedScreens.CollectionChanged -= OnDetachedChanged;
            _shell.ScreenFocusRequested -= OnFocusRequested;
            Save();
            // Sortis de la liste d'abord : la coquille n'a plus a etre prevenue de ces fermetures.
            var closing = _open.Values.ToList();
            _open.Clear();
            foreach (var entry in closing) entry.Window.Close();
        }
        _shell = shell;
        if (_shell is null) return;
        _shell.DetachedScreens.CollectionChanged += OnDetachedChanged;
        _shell.ScreenFocusRequested += OnFocusRequested;
        Restore();
    }

    private void OnDetachedChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (e.OldItems is not null)
            foreach (ScreenViewModel screen in e.OldItems)
                if (_open.Remove(screen, out var entry))
                {
                    // « Ramener » depuis la fenetre : le clavier repart dans la fenetre principale, qui va montrer l'ecran.
                    if (entry.Window.IsActive) _main.Activate();
                    entry.Window.Close();
                }
        if (e.NewItems is not null)
            foreach (ScreenViewModel screen in e.NewItems) Open(screen);
    }

    private void Open(ScreenViewModel screen)
    {
        if (_shell is null || _open.ContainsKey(screen)) return;
        var window = new DetachedScreenWindow { DataContext = new DetachedScreenViewModel(_shell, screen) };
        bool restored = _restoring.Remove(screen, out var saved);
        WindowOpening opening;
        bool alone = false;
        if (restored) opening = new WindowOpening(saved!.Maximized, new PixelPoint(saved.X, saved.Y), saved.Width, saved.Height);
        else
        {
            (opening, bool onOtherScreen) = DetachedWindowPlacement.Decide(AreaOf(_main), MainWindowPlacement.WorkingAreas(_main), _open.Values.Select(e => AreaOf(e.Window)).OfType<PixelRect>().ToList());
            alone = !onOtherScreen;
        }
        // Rouverte au demarrage : le clavier reste a la fenetre principale.
        window.ShowActivated = !restored;
        var place = new WindowPlaceTracker(window, opening);
        window.Closed += (_, _) =>
        {
            if (_open.Remove(screen)) _shell?.DetachedWindowClosed(screen);
        };
        _open[screen] = (window, place);
        window.Show();
        if (alone) _shell.Toasts.Show("Un seul écran branché", Severity.Info, "La fenêtre s'ouvre ici : glissez-la où vous voulez.");
    }

    private static PixelRect? AreaOf(Window window) => (window.Screens.ScreenFromWindow(window) ?? window.Screens.Primary)?.WorkingArea;

    /// <summary>Navigation : la fenetre de l'ecran passe devant ; un ecran de la fenetre principale, demande depuis une fenetre detachee, y ramene le clavier.</summary>
    private void OnFocusRequested(ScreenViewModel screen)
    {
        if (_open.TryGetValue(screen, out var entry))
        {
            if (entry.Window.WindowState == WindowState.Minimized) entry.Window.WindowState = WindowState.Normal;
            entry.Window.Activate();
        }
        else if (_open.Values.Any(e => e.Window.IsActive)) _main.Activate();
    }

    /// <summary>Les ecrans detaches de la derniere session reviennent dans leur fenetre, si l'ecran qui les affichait est encore branche ; sinon ils restent sur le rail.</summary>
    private void Restore()
    {
        if (_config is null || _shell is null) return;
        List<DetachedScreenConfig> kept;
        try { kept = ClientConfig.Load(_config.StoragePath).DetachedScreens; }
        catch (Exception) { return; }
        var areas = MainWindowPlacement.WorkingAreas(_main);
        foreach (var entry in kept)
        {
            if (!_shell.CanDetach(entry.Key) || entry.Place is not { Width: >= DetachedWindowPlacement.MinWidth, Height: >= DetachedWindowPlacement.MinHeight }) continue;
            if (!MainWindowPlacement.IsOnScreen(entry.Place, areas)) continue;
            var screen = _shell.Navigation.Concat(_shell.UtilityNavigation).First(n => n.Key == entry.Key).Screen!;
            _restoring[screen] = entry.Place;
            _shell.Detach(entry.Key);
            _restoring.Remove(screen);
        }
    }

    private void Save()
    {
        if (_config is null) return;
        try
        {
            // Relu, comme la place de la fenetre principale : les Parametres enregistrent une copie de la configuration.
            var current = ClientConfig.Load(_config.StoragePath);
            current.DetachedScreens = _open.Select(p => new DetachedScreenConfig { Key = p.Key.Key, Place = p.Value.Place.Capture() }).ToList();
            current.Save();
        }
        catch (Exception) { }
    }
}
