using Avalonia;

namespace Radio.Client.Desktop.Platform;

/// <summary>
/// Conventions de fenetre par systeme : sous Windows, les boutons systeme a droite de la barre de titre ; sous macOS, les feux tricolores
/// a gauche et le modificateur de commande ⌘ (les touches d'antenne — Espace, F10, F12, carts — ne changent pas).
/// </summary>
public static class PlatformChrome
{
    public static bool IsMacOS => OperatingSystem.IsMacOS();

    /// <summary>Marges de la barre de titre dessinee par l'application : place des boutons systeme (Windows) ou des feux (macOS).</summary>
    public static Thickness TitleBarInset => IsMacOS ? new Thickness(78, 0, 12, 0) : new Thickness(0, 0, 138, 0);

    /// <summary>Le logo du rail reste au-dessus du rail sous Windows ; sous macOS il laisse la place aux feux.</summary>
    public static bool ShowTitleLogo => !IsMacOS;

    /// <summary>Conventions d'ecriture des gestes de ce systeme, posees au lancement dans le catalogue (ShortcutCatalog.Platform).</summary>
    public static Radio.Client.Presentation.Shortcuts.ShortcutPlatform ShortcutPlatform
        => IsMacOS ? Radio.Client.Presentation.Shortcuts.ShortcutPlatform.MacOS : Radio.Client.Presentation.Shortcuts.ShortcutPlatform.Windows;

    /// <summary>Nom ecrit du modificateur de commande (« Ctrl », « ⌘ »), selon les conventions posees dans le catalogue.</summary>
    public static string CommandKeyName => Radio.Client.Presentation.Shortcuts.ShortcutCatalog.CommandKeyName;

    /// <summary>
    /// Parametres › Sorties audio montre le choix du pilote sous Windows (WASAPI partagé, WASAPI exclusif, ASIO) et sous macOS (Core Audio,
    /// seul propose) ; ailleurs (aucun moteur natif), seulement le peripherique et la latence.
    /// </summary>
    public static bool HasAudioDrivers => OperatingSystem.IsWindows() || OperatingSystem.IsMacOS();
}
