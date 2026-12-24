using Avalonia;
using Avalonia.Media;

namespace Radio.Client.Desktop;

/// <summary>Point d'entree du nouveau poste (Avalonia). « --demo » ouvre directement l'antenne de demonstration.</summary>
public static class Program
{
    [STAThread]
    public static void Main(string[] args)
    {
        // Velopack d'abord (ADR-0037) : pendant l'installation, la mise a jour et la desinstallation, le processus fait ce qu'on lui demande et sort ici, sans rien ouvrir.
        Velopack.VelopackApp.Build()
            .SetLogger(Platform.Updates.VelopackUpdateChannel.Logger(m => Composition.AppHost.Log(Radio.Client.Core.ClientFolders.FromArguments(args) ?? Radio.Client.Core.ClientFolders.SettingsDir, m)))
            .Run();
        if (Platform.Updates.UpdateProbe.TryRun(args, out int probeExit))
        {
            Environment.ExitCode = probeExit;
            return;
        }
        // Interface en francais quelle que soit la langue de Windows (virgule decimale, dates).
        var fr = System.Globalization.CultureInfo.GetCultureInfo("fr-FR");
        System.Globalization.CultureInfo.DefaultThreadCurrentCulture = fr;
        System.Globalization.CultureInfo.DefaultThreadCurrentUICulture = fr;
        System.Globalization.CultureInfo.CurrentCulture = fr;
        System.Globalization.CultureInfo.CurrentUICulture = fr;
        // Gestes ecrits selon le systeme (« Ctrl+S » sous Windows, « ⌘S » sous macOS, ou ⌘ fait office de Ctrl : KeyRouter), avant toute vue.
        Radio.Client.Presentation.Shortcuts.ShortcutCatalog.Platform = Platform.PlatformChrome.ShortcutPlatform;
        BuildAvaloniaApp().StartWithClassicDesktopLifetime(args);
    }

    /// <summary>Configuration Avalonia (aussi lue par le concepteur XAML et, sans plateforme, par les tests headless).</summary>
    public static AppBuilder BuildAvaloniaApp()
        => AppBuilder.Configure<App>()
            .UsePlatformDetect()
            .With(Fonts())
            .LogToTrace();

    /// <summary>Police par defaut : Inter embarquee (aucune police systeme requise, rendu identique sur tous les postes et en test).</summary>
    public static FontManagerOptions Fonts() => new() { DefaultFamilyName = "avares://Radio.Client.Desktop/Design/Fonts#Inter" };
}
