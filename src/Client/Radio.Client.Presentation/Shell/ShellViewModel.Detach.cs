using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.Input;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Ecrans detaches (docs/ux/poste-avalonia.md, « Détacher un écran ») : un ecran du rail s'affiche dans sa propre fenetre, sur le second ecran, pendant que la
/// fenetre principale en montre un autre. Le ViewModel ne change pas de main : l'ecran garde sa selection, sa pre-ecoute et ce qu'il chargeait.
/// </summary>
public sealed partial class ShellViewModel
{
    /// <summary>Ecrans affiches chacun dans sa fenetre (la vue ouvre et ferme ces fenetres en suivant cette liste).</summary>
    public ObservableCollection<ScreenViewModel> DetachedScreens { get; } = new();

    /// <summary>Une navigation a abouti sur cet ecran : sa fenetre, ou la fenetre principale, doit passer devant.</summary>
    public event Action<ScreenViewModel>? ScreenFocusRequested;

    /// <summary>L'ecran courant peut se detacher (pas les editeurs : ils s'ouvrent sur un element et reviennent d'ou ils viennent).</summary>
    public bool CanDetachCurrent => CurrentScreen is not null && Navigation.Concat(UtilityNavigation).Any(n => n.CanDetach && ReferenceEquals(n.Screen, CurrentScreen));

    /// <summary>Cet ecran du rail existe, peut se detacher et ne l'est pas encore.</summary>
    public bool CanDetach(string? key) => key is not null && _nav.TryGetValue(key, out var item) && item is { CanDetach: true, IsDetached: false };

    /// <summary>Bouton de la barre de titre et palette : l'ecran courant part dans sa fenetre.</summary>
    [RelayCommand]
    public void DetachCurrent()
    {
        if (CurrentScreen is null) return;
        if (CanDetachCurrent) Detach(CurrentScreen.Key);
        else Toasts.Show("Les éditeurs restent dans la fenêtre principale", Severity.Info);
    }

    /// <summary>
    /// Detache un ecran du rail. L'ecran courant reste visible sans etre ni desactive ni reactive, et la fenetre principale passe a l'Antenne (ou a la
    /// Mediatheque si c'est l'Antenne qui part) ; un autre ecran, jusque-la cache, s'active.
    /// </summary>
    public bool Detach(string? key)
    {
        if (!CanDetach(key)) return false;
        var item = _nav[key!];
        var screen = item.Screen!;
        if (ReferenceEquals(CurrentScreen, screen))
        {
            if (NextForMainWindow() is not { } next) return false;
            ShowInMainWindow(next, deactivateCurrent: false);
        }
        else
        {
            screen.IsActive = true;
            screen.OnActivated();
        }
        item.IsDetached = true;
        DetachedScreens.Add(screen);
        return true;
    }

    /// <summary>« Ramener » : l'ecran quitte sa fenetre et s'affiche dans la fenetre principale, sans etre desactive.</summary>
    [RelayCommand]
    public void BringBack(ScreenViewModel? screen)
    {
        if (screen is null || NavOf(screen) is not { IsDetached: true } item) return;
        item.IsDetached = false;
        DetachedScreens.Remove(screen);
        ShowInMainWindow(item, activate: false);
    }

    /// <summary>
    /// La fenetre detachee a ete fermee : l'ecran redevient une entree du rail. La fenetre principale ne bouge pas (fermer le second ecran ne remplace
    /// jamais l'Antenne sous les yeux de l'exploitant).
    /// </summary>
    public void DetachedWindowClosed(ScreenViewModel screen)
    {
        if (NavOf(screen) is not { IsDetached: true } item) return;
        item.IsDetached = false;
        DetachedScreens.Remove(screen);
        screen.IsActive = false;
        screen.OnDeactivated();
    }

    /// <summary>Clic droit sur le rail : detacher l'ecran, ou le ramener s'il l'est.</summary>
    [RelayCommand]
    public void ToggleDetach(string? key)
    {
        if (key is null || !_nav.TryGetValue(key, out var item)) return;
        if (item.IsDetached) BringBack(item.Screen);
        else Detach(key);
    }

    private NavigationItem? NavOf(ScreenViewModel screen) => Navigation.Concat(UtilityNavigation).FirstOrDefault(n => ReferenceEquals(n.Screen, screen));

    /// <summary>Ce que montre la fenetre principale quand son ecran part : l'Antenne d'abord, puis la Mediatheque, puis la premiere entree libre du rail.</summary>
    private NavigationItem? NextForMainWindow()
    {
        bool Free(NavigationItem n) => n is { CanDetach: true, IsDetached: false, IsEnabled: true } && !ReferenceEquals(n.Screen, CurrentScreen);
        foreach (string key in new[] { "antenne", "mediatheque" })
            if (_nav.TryGetValue(key, out var preferred) && Free(preferred)) return preferred;
        return Navigation.Concat(UtilityNavigation).FirstOrDefault(Free);
    }

    /// <summary>Change l'ecran de la fenetre principale ; <paramref name="activate"/> = faux pour un ecran deja visible (il revient de sa fenetre).</summary>
    private void ShowInMainWindow(NavigationItem item, bool deactivateCurrent = true, bool activate = true)
    {
        if (deactivateCurrent && CurrentScreen is { } old) { old.IsActive = false; old.OnDeactivated(); }
        foreach (var n in Navigation.Concat(UtilityNavigation)) n.IsSelected = ReferenceEquals(n, item);
        CurrentScreen = item.Screen;
        if (activate)
        {
            item.Screen!.IsActive = true;
            item.Screen.OnActivated();
        }
    }
}
