using Avalonia;
using Avalonia.Controls;
using Avalonia.Threading;
using Radio.Client.Core;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>Ou et comment ouvrir la fenetre : plein ecran ou non, position (null = centree par le systeme), taille hors plein ecran.</summary>
public sealed record WindowOpening(bool Maximized, PixelPoint? Position, double Width, double Height);

/// <summary>
/// Place de la fenetre principale. Premiere ouverture : plein ecran disponible, la fenetre profite de tout l'ecran. Ensuite : la place laissee a
/// la derniere fermeture, tant que sa barre de titre tombe sur un ecran branche (ecran debranche : retour au plein ecran disponible).
/// </summary>
public static class MainWindowPlacement
{
    public const double DefaultWidth = 1600;
    public const double DefaultHeight = 900;
    public const double MinWidth = 1280;
    public const double MinHeight = 720;

    /// <summary>Decision pure : <paramref name="workingAreas"/> = zones utiles des ecrans branches, le principal en premier.</summary>
    public static WindowOpening Decide(WindowPlacementConfig? saved, IReadOnlyList<(PixelRect Area, double Scaling)> workingAreas)
    {
        if (saved is { Width: >= MinWidth, Height: >= MinHeight } && IsOnScreen(saved, workingAreas))
            return new WindowOpening(saved.Maximized, new PixelPoint(saved.X, saved.Y), saved.Width, saved.Height);
        var (width, height) = (DefaultWidth, DefaultHeight);
        if (workingAreas.Count > 0)
        {
            var (area, scaling) = workingAreas[0];
            width = Math.Max(MinWidth, Math.Min(width, area.Width / scaling));
            height = Math.Max(MinHeight, Math.Min(height, area.Height / scaling));
        }
        return new WindowOpening(true, null, width, height);
    }

    /// <summary>La barre de titre (milieu du haut de la fenetre) tombe sur un ecran : la fenetre reste attrapable a la souris.</summary>
    public static bool IsOnScreen(WindowPlacementConfig saved, IReadOnlyList<(PixelRect Area, double Scaling)> workingAreas)
    {
        foreach (var (area, scaling) in workingAreas)
            if (area.Contains(new PixelPoint(saved.X + (int)(saved.Width * scaling / 2), saved.Y + (int)(12 * scaling)))) return true;
        return false;
    }

    /// <summary>Zones utiles des ecrans branches, le principal en premier.</summary>
    public static List<(PixelRect Area, double Scaling)> WorkingAreas(Window window) =>
        window.Screens.All.OrderByDescending(s => s.IsPrimary).Select(s => (s.WorkingArea, s.Scaling)).ToList();

    /// <summary>Applique la place gardee avant l'affichage et garde la nouvelle a la fermeture, dans le fichier du poste relu a ce moment-la.</summary>
    public static void Attach(Window window, ClientConfig config)
    {
        var tracker = new WindowPlaceTracker(window, Decide(config.MainWindow, WorkingAreas(window)));
        WindowPlacementConfig? place = null;
        window.Closing += (_, _) => place = tracker.Capture();
        window.Closed += (_, _) =>
        {
            try
            {
                // Relu : les Parametres enregistrent une copie de la configuration, celle du demarrage peut avoir vieilli.
                var current = ClientConfig.Load(config.StoragePath);
                current.MainWindow = place;
                // Volume bouge juste avant de fermer : son enregistrement differe n'a pas encore eu lieu.
                current.ListenVolume = config.ListenVolume.Clone();
                current.Save();
            }
            catch (Exception) { }
        };
    }
}

/// <summary>Ouvre une fenetre a une place donnee (avant son affichage) puis suit sa taille et sa position hors plein ecran, ce qu'elle retrouve en quittant le plein ecran.</summary>
public sealed class WindowPlaceTracker
{
    private readonly Window _window;
    private readonly WindowPlacementConfig _normal;
    private bool _positioned;

    public WindowPlaceTracker(Window window, WindowOpening opening)
    {
        _window = window;
        window.Width = opening.Width;
        window.Height = opening.Height;
        if (opening.Position is { } position)
        {
            window.WindowStartupLocation = WindowStartupLocation.Manual;
            window.Position = position;
        }
        if (opening.Maximized) window.WindowState = WindowState.Maximized;
        _normal = new WindowPlacementConfig { X = opening.Position?.X ?? 0, Y = opening.Position?.Y ?? 0, Width = opening.Width, Height = opening.Height };
        _positioned = opening.Position is not null;
        window.PositionChanged += (_, _) => Remember();
        window.Resized += (_, _) => Remember();
    }

    // Lues apres le changement d'etat : le systeme annonce la nouvelle taille avant de dire que la fenetre est passee en plein ecran.
    private void Remember() => Dispatcher.UIThread.Post(() =>
    {
        if (_window.WindowState != WindowState.Normal || !_window.IsVisible) return;
        _normal.X = _window.Position.X;
        _normal.Y = _window.Position.Y;
        _normal.Width = _window.ClientSize.Width;
        _normal.Height = _window.ClientSize.Height;
        _positioned = true;
    }, DispatcherPriority.Background);

    /// <summary>La place a garder, lue tant que la fenetre est ouverte.</summary>
    public WindowPlacementConfig Capture()
    {
        _normal.Maximized = _window.WindowState == WindowState.Maximized;
        // Jamais sortie du plein ecran depuis la premiere ouverture : centree, sur l'ecran qui l'affiche.
        if (!_positioned && (_window.Screens.ScreenFromWindow(_window) ?? _window.Screens.Primary) is { } screen)
        {
            _normal.X = screen.WorkingArea.X + (int)(screen.WorkingArea.Width - _normal.Width * screen.Scaling) / 2;
            _normal.Y = screen.WorkingArea.Y + (int)(screen.WorkingArea.Height - _normal.Height * screen.Scaling) / 2;
        }
        return _normal;
    }
}
