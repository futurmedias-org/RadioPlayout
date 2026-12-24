using Microsoft.Extensions.DependencyInjection;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Platform;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Composition;

/// <summary>Options de lancement : dossier des donnees, audio reel ou horloge logicielle, horloge d'interface (tests : manuelle).</summary>
public sealed record AppHostOptions(string DataDir, bool SoftwareAudio = false, IUiClock? Clock = null, ClientConfig? Config = null)
{
    /// <summary>Dossier des reglages du poste : « --settings-dir », sinon RADIO_SETTINGS_DIR, sinon %LocalAppData%\RadioPlayout (ClientFolders).</summary>
    public static string DefaultDataDir => ClientFolders.SettingsDir;
}

/// <summary>
/// Racine de composition du nouveau poste (Microsoft.Extensions.DependencyInjection) : services de plateforme, audio, dialogues, bandeaux,
/// ecran de connexion et ouverture d'antenne. Aucune logique ici : on assemble. Les tests headless construisent le meme graphe avec une
/// horloge manuelle et l'audio logiciel.
/// </summary>
public static class AppHost
{
    public static ServiceProvider Build(AppHostOptions options)
    {
        Directory.CreateDirectory(options.DataDir);
        var services = new ServiceCollection();
        // client.json du dossier du poste (jamais le profil quand le dossier est redirige : tests, essais, smoke AOT).
        var config = options.Config ?? ClientConfig.Load(Path.Combine(options.DataDir, "client.json"));
        services.AddSingleton(config);
        services.AddSingleton(options);
        services.AddSingleton<Action<string>>(_ => message => Log(options.DataDir, message));

        // plateforme
        if (options.Clock is { } clock) services.AddSingleton(clock);
        else services.AddSingleton<IUiClock, AvaloniaUiClock>();
        services.AddSingleton<IUiDispatcher, AvaloniaUiDispatcher>();
        services.AddSingleton<IClipboardService, AvaloniaClipboardService>();
        services.AddSingleton<IBrowserLauncher, ShellBrowserLauncher>();
        services.AddSingleton<IUiTimerFactory, DispatcherTimerFactory>();
        services.AddSingleton<IFilePickerService, AvaloniaFilePickerService>();
        services.AddSingleton<IFolderLauncher, AvaloniaFolderLauncher>();

        // coquille : dialogues dans la fenetre, bandeaux
        services.AddSingleton<DialogHostViewModel>();
        services.AddSingleton<IDialogService, AvaloniaDialogService>();
        services.AddSingleton(sp => new ToastService(sp.GetRequiredService<IUiClock>()));
        services.AddSingleton<IToastService>(sp => sp.GetRequiredService<ToastService>());

        // audio et antenne
        services.AddSingleton(sp => new AudioHost(config, sp.GetRequiredService<Action<string>>(), options.SoftwareAudio, options.DataDir));
        // Console de studio (DHD, ADR-0038) : configuration et captures dans le dossier du poste ; la liaison s'ouvre si une console est reglee.
        services.AddSingleton(sp =>
        {
            var log = sp.GetRequiredService<Action<string>>();
            var console = new ConsoleService(Radio.Automation.Remote.ConsoleMapping.Load(Path.Combine(options.DataDir, "console.json")),
                o =>
                {
                    o.CaptureDirectory ??= Path.Combine(options.DataDir, "console");
                    return new Radio.Automation.Remote.DhdRm2200dDevice(o);
                },
                sp.GetRequiredService<IUiDispatcher>().Post, log);
            try { console.Start(); }
            catch (Exception ex) { log("Console : " + ex.Message); }
            return console;
        });
        services.AddSingleton(sp => new StationLauncher(config, sp.GetRequiredService<AudioHost>(), sp.GetRequiredService<IUiClock>(), sp.GetRequiredService<IUiDispatcher>(),
            sp.GetRequiredService<IDialogService>(), options.DataDir, sp.GetRequiredService<Action<string>>()));
        services.AddSingleton(sp =>
        {
            var certificates = new ServerCertificatePolicy(config);
            certificates.Notice += sp.GetRequiredService<Action<string>>();
            return certificates;
        });
        // Mise a jour du poste (ADR-0037) : le flux de son serveur, meme confiance que l'API ; les vues Avalonia ne lisent le service que sur le fil d'interface.
        services.AddSingleton(sp =>
        {
            var ui = sp.GetRequiredService<IUiDispatcher>();
            var certificates = sp.GetRequiredService<ServerCertificatePolicy>();
            return new AppUpdateService(new Platform.Updates.VelopackUpdateChannel(() => certificates.CreateHandler()), () => config.EffectiveUpdateUrl, sp.GetRequiredService<Action<string>>(),
                notifyOn: action => { if (ui.CheckAccess()) action(); else ui.Post(action); });
        });
        services.AddSingleton(sp => new ConnectViewModel(config, u => new ApiClient(u, certificates: sp.GetRequiredService<ServerCertificatePolicy>()), sp.GetRequiredService<ServerCertificatePolicy>())
        {
            Updates = sp.GetRequiredService<AppUpdateService>(),
        });
        services.AddSingleton(sp =>
        {
            var launcher = sp.GetRequiredService<StationLauncher>();
            var audio = sp.GetRequiredService<AudioHost>();
            var updates = sp.GetRequiredService<AppUpdateService>();
            var uiClock = sp.GetRequiredService<IUiClock>();
            var connect = sp.GetRequiredService<ConnectViewModel>();
            RootViewModel root = null!;
            ShellViewModel Shell(StationSession s, IUiClock clock, AntennaSwitchOptions? antenna)
            {
                // Antenne ouverte : plus jamais de redemarrage propose ; une version telechargee se signale par la puce « MISE À JOUR PRÊTE » et s'applique a la sortie.
                updates.SetAntennaOpen(true);
                void SyncChip() => s.Main.ReadyUpdateVersion = updates.IsDownloaded ? updates.AvailableVersion : null;
                void OnUpdate(object? _, System.ComponentModel.PropertyChangedEventArgs e) { if (e.PropertyName is nameof(AppUpdateService.Stage) or nameof(AppUpdateService.AvailableVersion)) SyncChip(); }
                updates.PropertyChanged += OnUpdate;
                s.Own(new Unsubscribe(() => updates.PropertyChanged -= OnUpdate));
                SyncChip();
                return new(s, clock, sp.GetRequiredService<ToastService>(), sp.GetRequiredService<DialogHostViewModel>(),
                    sp.GetRequiredService<IBrowserLauncher>(), config.Shortcuts,
                    new ShellOptions(sp.GetRequiredService<IDialogService>(), sp.GetRequiredService<IFilePickerService>(), sp.GetRequiredService<IClipboardService>(), options.DataDir)
                    {
                        Folders = sp.GetRequiredService<IFolderLauncher>(),
                        Config = config,
                        Devices = audio,
                        AudioOutputs = audio,
                        Console = sp.GetRequiredService<ConsoleService>(),
                        SystemReducesMotion = Controls.Motion.Detect,
                        ApplyMotion = reduce => Controls.Motion.Apply(reduce),
                        ApplyTheme = Design.ThemeApplier.Apply,
                        Log = sp.GetRequiredService<Action<string>>(),
                        Updates = updates,
                        Antenna = antenna,
                    });
            }
            root = new RootViewModel(connect,
                () => Task.FromResult(Shell(launcher.OpenDemo(), uiClock, null)),
                r =>
                {
                    // Une horloge par antenne : fermer la session coupe d'un coup tous les ecrans qui s'y sont abonnes (changement de station ou de mode).
                    var sessionClock = new SessionUiClock(uiClock);
                    StationSession session;
                    try { session = launcher.OpenLive(r, sessionClock); }
                    catch (Exception) { sessionClock.Dispose(); throw; }
                    session.Own(sessionClock);
                    // La barre de titre relit l'etat des stations du compte avec le client de cette session (libere avec elle).
                    return Task.FromResult(Shell(session, sessionClock, new AntennaSwitchOptions(connect.Stations, root.SwitchAsync, root.LogoutAsync, ct => r.Api.StationsAsync(ct))));
                });
            return root;
        });
        return services.BuildServiceProvider();
    }

    private sealed class Unsubscribe(Action undo) : IDisposable
    {
        public void Dispose() => undo();
    }

    /// <summary>Journal des incidents d'interface (ui-errors.log du dossier du poste).</summary>
    public static void Log(string dataDir, string message)
    {
        System.Diagnostics.Debug.WriteLine(message);
        try { File.AppendAllText(Path.Combine(dataDir, "ui-errors.log"), $"{DateTime.Now:O} [avalonia] {message}{Environment.NewLine}"); }
        catch (Exception) { }
    }
}
