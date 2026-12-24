using Avalonia;
using Avalonia.Headless;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Composition;
using Radio.Client.Desktop.Platform;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Un poste relie a un radio-server d'essai, sans materiel : la vraie racine de composition du chemin serveur (<see cref="StationLauncher.OpenLive"/>), la coquille et
/// la fenetre, audio logiciel, horloge manuelle, dossier du poste donne par le test (le meme dossier deux fois = le poste redemarre). Jamais un serveur d'antenne :
/// tests ignores sans RADIO_LIVE_SERVER (voir <see cref="LiveServer"/>).
/// </summary>
public sealed class LivePost : IAsyncDisposable
{
    private readonly AudioHost _audio;
    private readonly ApiClient _api;
    private DateTime _now = DateTime.Now;

    private LivePost(ApiClient api, Radio.Contracts.StationSummaryDto station, string dataDir, double width, double height)
    {
        _api = api;
        DataDir = dataDir;
        ClientVersion.Use(typeof(App).Assembly);
        Directory.CreateDirectory(dataDir);
        Clock = new ManualUiClock();
        Dialogs = new DialogHostViewModel();
        var files = new DemoPost.RecordingFilePicker();
        var dialogService = new AvaloniaDialogService(Dialogs, files);
        var config = new ClientConfig { StoragePath = Path.Combine(dataDir, "client.json"), ClientName = "ESSAI" };
        _audio = new AudioHost(config, _ => { }, softwareOnly: true, dataDir: dataDir);
        Toasts = new ToastService(Clock);
        var launcher = new StationLauncher(config, _audio, Clock, new AvaloniaUiDispatcher(), dialogService, dataDir, _ => { });
        Session = launcher.OpenLive(new ConnectionResult(api, station, config, StudioLocal: false));
        Shell = new ShellViewModel(Session, Clock, Toasts, Dialogs, new DemoPost.RecordingBrowser(), null, new ShellOptions(dialogService, files, new DemoPost.RecordingClipboard(), dataDir)
        {
            Folders = new DemoPost.RecordingFolders(),
            Config = config,
            Devices = new DemoPost.FakeDevices(),
            SystemReducesMotion = () => true,
            ApplyMotion = _ => { },
        });
        var root = new RootViewModel(new ConnectViewModel(config), () => Task.FromResult(Shell), _ => Task.FromResult(Shell)) { Page = Shell };
        Window = new MainWindow { DataContext = root, Width = width, Height = height };
        Window.Show();
    }

    /// <summary>Connexion comme l'ecran de connexion : compte, station, puis la session du poste ; attend que le cartwall soit lu.</summary>
    public static async Task<LivePost> OpenAsync(string user, string password, string dataDir, double width = 1600, double height = 900)
    {
        var api = new ApiClient(new Uri(LiveServer.Url!), TimeSpan.FromSeconds(30));
        var login = await api.LoginAsync(user, password, "essai-cartwall");
        var station = login.Stations.First(s => s.Code == LiveServer.Station);
        var post = new LivePost(api, station, dataDir, width, height);
        post.WaitUntil(() => post.Main.Cartwall.Pages.Count > 0, "le cartwall de la station arrive");
        post.Tick(5);
        return post;
    }

    public string DataDir { get; }
    public ManualUiClock Clock { get; }
    public DialogHostViewModel Dialogs { get; }
    public ToastService Toasts { get; }
    public StationSession Session { get; }
    public MainViewModel Main => Session.Main;
    public ShellViewModel Shell { get; }
    public MainWindow Window { get; }

    public void Tick(int frames = 1)
    {
        for (int i = 0; i < frames; i++)
        {
            _now = _now.AddMilliseconds(40);
            Clock.Advance(TimeSpan.FromMilliseconds(40), _now);
            Dispatcher.UIThread.RunJobs();
        }
        AvaloniaHeadlessPlatform.ForceRenderTimerTick();
        Dispatcher.UIThread.RunJobs();
    }

    /// <summary>Attend une condition en temps reel (reponses du serveur) en faisant tourner l'interface.</summary>
    public void WaitUntil(Func<bool> condition, string what, double seconds = 20)
    {
        var end = DateTime.UtcNow.AddSeconds(seconds);
        while (!condition())
        {
            if (DateTime.UtcNow > end) throw new TimeoutException("Rien apres " + seconds + " s : " + what);
            Tick();
            Thread.Sleep(10);
        }
    }

    public string Shot(string name, string dir)
    {
        Tick(3);
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, name + ".png");
        using WriteableBitmap? frame = Window.CaptureRenderedFrame();
        if (frame is null) throw new InvalidOperationException("aucune image rendue");
        frame.Save(path);
        return path;
    }

    public async ValueTask DisposeAsync()
    {
        Window.GuardUnsavedOnClose = false;
        Window.Close();
        await Session.DisposeAsync();
        _audio.Dispose();
        _api.Dispose();
    }
}

/// <summary>
/// Le radio-server d'essai des tests relies : ignores (ils rendent tout de suite) sans RADIO_LIVE_SERVER. Base SQLite jetable, comptes animateur et observateur :
/// <code>
/// $env:RADIO_LIVE_SERVER = "http://127.0.0.1:18180"; $env:RADIO_LIVE_STATION = "DEV"
/// $env:RADIO_LIVE_HOST = "…"; $env:RADIO_LIVE_HOST_PASSWORD = "…"; $env:RADIO_LIVE_OBSERVER = "…"; $env:RADIO_LIVE_OBSERVER_PASSWORD = "…"
/// </code>
/// Mode d'emploi du serveur : docs/ux/poste-avalonia.md, « Vérification contre un vrai serveur ».
/// </summary>
public static class LiveServer
{
    public static string? Url => Environment.GetEnvironmentVariable("RADIO_LIVE_SERVER") is { Length: > 0 } v ? v : null;
    public static string Station => Env("RADIO_LIVE_STATION", "DEV");
    public static string Host => Env("RADIO_LIVE_HOST");
    public static string HostPassword => Env("RADIO_LIVE_HOST_PASSWORD");
    public static string Observer => Env("RADIO_LIVE_OBSERVER");
    public static string ObserverPassword => Env("RADIO_LIVE_OBSERVER_PASSWORD");

    private static string Env(string name, string? fallback = null)
        => Environment.GetEnvironmentVariable(name) is { Length: > 0 } v ? v : fallback ?? throw new InvalidOperationException(name + " manquant");
}
