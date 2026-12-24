using Avalonia;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Microsoft.Extensions.DependencyInjection;
using Radio.Client.Desktop.Composition;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Platform;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop;

/// <summary>
/// Application Avalonia : charge le systeme de design (et le mouvement si le poste l'accepte), compose les services (<see cref="AppHost"/>)
/// et ouvre la fenetre sur l'ecran de connexion (ou directement sur la demonstration avec « --demo »).
/// </summary>
public partial class App : Application
{
    private ServiceProvider? _services;

    public override void Initialize()
    {
        AvaloniaXamlLoader.Load(this);
        MenuGestures.Install();
        if (!Motion.Reduced) Styles.Add(new Design.MotionStyles());
    }

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime desktop)
        {
            ClientVersion.Use(typeof(App).Assembly);
            var args = desktop.Args ?? Array.Empty<string>();
            // Dossier des reglages : « --settings-dir <dossier> » (essais, smoke AOT), sinon RADIO_SETTINGS_DIR, sinon le profil. L'option pose aussi
            // la variable pour le processus : ce qui la lit directement (console de studio) reste dans le dossier isole.
            if (Radio.Client.Core.ClientFolders.FromArguments(args) is { } settingsDir)
            {
                Radio.Client.Core.ClientFolders.Use(settingsDir);
                Environment.SetEnvironmentVariable(Radio.Client.Core.ClientFolders.SettingsDirVariable, Radio.Client.Core.ClientFolders.SettingsDir);
            }
            _services = AppHost.Build(new AppHostOptions(AppHostOptions.DefaultDataDir));
            // Apparence et accessibilite : « toujours réduire les animations » du poste (sinon le systeme decide).
            if (_services.GetRequiredService<Radio.Client.Core.ClientConfig>().ReduceMotion) Motion.Apply(true);
            // Theme du poste (ADR-0050), avant la premiere fenetre ; illisible ou disparu : le theme d'origine.
            Design.ThemeApplier.ApplyAtStartup(_services.GetRequiredService<Radio.Client.Core.ClientConfig>(), args, _services.GetRequiredService<Action<string>>());
            var clipboard = _services.GetRequiredService<Radio.Client.Presentation.Abstractions.IClipboardService>();
            ConsoleSettingsViewModel.DefaultClipboardWriter = text => _ = clipboard.SetTextAsync(text);
            var root = _services.GetRequiredService<RootViewModel>();
            var mainWindow = new MainWindow { DataContext = root };
            MainWindowPlacement.Attach(mainWindow, _services.GetRequiredService<Radio.Client.Core.ClientConfig>());
            mainWindow.Detached.KeepIn(_services.GetRequiredService<Radio.Client.Core.ClientConfig>());
            desktop.MainWindow = mainWindow;
            if (_services.GetRequiredService<IUiClock>() is AvaloniaUiClock clock) clock.Start();
            // Mise a jour du poste (ADR-0037) : verification en arriere-plan ; « Redémarrer pour mettre à jour » ferme l'application, un paquet telecharge s'applique a la sortie.
            var updates = _services.GetRequiredService<AppUpdateService>();
            updates.ExitRequested += () => Avalonia.Threading.Dispatcher.UIThread.Post(() => desktop.Shutdown());
            desktop.Exit += (_, _) =>
            {
                try { updates.OnExit(); updates.Dispose(); }
                catch (Exception ex) { Composition.AppHost.Log(AppHostOptions.DefaultDataDir, "Mise à jour à la sortie : " + ex.Message); }
            };
            updates.Start();
            if (args.Contains("--demo", StringComparer.OrdinalIgnoreCase)) _ = root.OpenDemoAsync();
            desktop.ShutdownRequested += (_, _) => Shutdown(root);
        }
        base.OnFrameworkInitializationCompleted();
    }

    private void Shutdown(RootViewModel root)
    {
        try { root.Shell?.Session.DisposeAsync().AsTask().Wait(TimeSpan.FromSeconds(3)); } catch (Exception) { }
        try { _services?.Dispose(); } catch (Exception) { }
    }
}
