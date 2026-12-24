using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Media.Imaging;
using Avalonia.Threading;
using Radio.Audio.Decoding;
using Radio.Client.Core;
using Radio.Client.Desktop.Platform;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;

[assembly: Avalonia.Headless.AvaloniaTestApplication(typeof(Radio.Client.Desktop.Tests.TestApp))]

namespace Radio.Client.Desktop.Tests;

/// <summary>Application headless des tests : l'application du poste (systeme de design compris), rendu Skia reel (captures fideles).</summary>
public static class TestApp
{
    public static AppBuilder BuildAvaloniaApp()
    {
        Environment.SetEnvironmentVariable("RADIO_REDUCED_MOTION", "1");
        return AppBuilder.Configure<App>()
            .UseSkia()
            .UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false })
            .With(Program.Fonts());
    }
}

/// <summary>
/// Un poste de demonstration complet pour les tests : horloge manuelle, audio logiciel, dossier temporaire, coquille et fenetre principale
/// (clavier global compris). Meme graphe que la racine de composition, sans materiel ni serveur.
/// </summary>
public sealed class DemoPost : IAsyncDisposable
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "avalonia");

    private readonly string _dir;
    private readonly bool _keepDir;
    private readonly StationAudio _audio;
    private DateTime _now;

    public DemoPost(double width = 1600, double height = 900, Radio.Contracts.UserRole? role = null, string? dataDir = null, Radio.Contracts.AccountAccess? access = null)
    {
        Radio.Client.Presentation.Services.ClientVersion.Use(typeof(App).Assembly);
        // Un dossier donne survit a la fermeture : le meme dossier deux fois, c'est le poste qui redemarre.
        _keepDir = dataDir is not null;
        _dir = dataDir ?? Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_dir);
        Clock = new ManualUiClock();
        Dialogs = new DialogHostViewModel();
        Files = new RecordingFilePicker();
        var dialogService = new AvaloniaDialogService(Dialogs, Files);
        string? ffmpeg = FfmpegDecoderFactory.Locate();
        IAudioDecoderFactory decoders = ffmpeg is not null ? new FfmpegDecoderFactory(ffmpeg)
            : OperatingSystem.IsWindows() ? new Radio.Client.Audio.Decoding.NAudioDecoderFactory() : new FfmpegDecoderFactory("ffmpeg");
        _audio = StationAudio.CreateSoftware(decoders);
        Session = DemoStationFactory.Create(Clock, dialogService, _audio, _dir, DemoMedia.Synthesize(Path.Combine(_dir, "demo-media")), role: role, access: access);
        if (Session.Media is DemoMediaStore demoMedia) demoMedia.UploadStepDelay = TimeSpan.Zero;
        var load = Session.Cartwall.LoadAsync();
        for (int i = 0; i < 50 && !load.IsCompleted; i++) Dispatcher.UIThread.RunJobs();
        Toasts = new ToastService(Clock);
        DialogService = dialogService;
        Clipboard = new RecordingClipboard();
        Folders = new RecordingFolders();
        // Configuration du poste et console de studio dans le dossier temporaire du test (jamais le profil) ; console reliee a un double.
        var config = new ClientConfig { StoragePath = Path.Combine(_dir, "client.json"), ClientName = "STUDIO-1" };
        Config = config;
        Console = new ConsoleService(new Radio.Automation.Remote.ConsoleMapping { StoragePath = Path.Combine(_dir, "console.json") },
            o =>
            {
                var link = new FakeConsoleLink(o, Path.Combine(_dir, "console"));
                Links.Add(link);
                return link;
            }, a => a(), _ => { });
        Shell = new ShellViewModel(Session, Clock, Toasts, Dialogs, new RecordingBrowser(), null, new ShellOptions(dialogService, Files, Clipboard, _dir)
        {
            Folders = Folders,
            Config = config,
            Console = Console,
            Devices = new FakeDevices(),
            SystemReducesMotion = () => true,
            ApplyMotion = reduce => MotionApplied.Add(reduce),
            ApplyTheme = palette =>
            {
                Radio.Client.Desktop.Design.ThemeApplier.Apply(palette);
                if (Window is { } window) Radio.Client.Desktop.Design.ThemeApplier.Redraw(window);
            },
        });
        Root = new RootViewModel(new ConnectViewModel(config), () => Task.FromResult(Shell), _ => Task.FromResult(Shell));
        Root.Page = Shell;
        Window = new MainWindow { DataContext = Root, Width = width, Height = height };
        _now = DateTime.Now;
        Window.Show();
        Tick(3);
    }

    public ManualUiClock Clock { get; }
    public DialogHostViewModel Dialogs { get; }
    public StationSession Session { get; }
    public MainViewModel Main => Session.Main;
    public ToastService Toasts { get; }
    public ShellViewModel Shell { get; }
    public RootViewModel Root { get; }
    public MainWindow Window { get; }

    /// <summary>Fait avancer l'horloge de l'interface (25 Hz) et vide la file du dispatcher.</summary>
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

    /// <summary>Captures du lot 2 (mediatheque, editeurs) : dossier a part.</summary>
    public static readonly string Lot2ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_LOT2")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "avalonia-lot2");

    public string Shot2(string name) => Shot(name, Lot2ShotsDir);

    /// <summary>Captures du lot 3 (Programmation) : dossier a part.</summary>
    public static readonly string Lot3ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_LOT3")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "avalonia-lot3");

    public string Shot3(string name) => Shot(name, Lot3ShotsDir);

    /// <summary>Captures du lot 4 (Piges, Paramètres, Aide, Console, défauts des horloges) : dossier a part.</summary>
    public static readonly string Lot4ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_LOT4")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "avalonia-lot4");

    public string Shot4(string name) => Shot(name, Lot4ShotsDir);

    /// <summary>Captures en conventions macOS (gestes ecrits « ⌘S », « ⇧⌘G ») : dossier a part.</summary>
    public static readonly string MacShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_MAC")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "mac-labels");

    public string ShotMac(string name) => Shot(name, MacShotsDir);

    /// <summary>Captures des voix preparees a l'avance (Programmation › VOICE TRACK, LOG, horloges, ecran Voice track en suite) : dossier a part.</summary>
    public static readonly string VoiceTracksShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_VT")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "voice-tracks-poste");

    public string ShotVt(string name) => Shot(name, VoiceTracksShotsDir);

    /// <summary>Captures de l'hebergement des stations (contrat 1.15 : connexion avec l'etat des antennes, ecran Antenne d'une station arretee).</summary>
    public static readonly string HostingShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_HOSTING")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "hebergement");

    public string ShotHosting(string name) => Shot(name, HostingShotsDir);

    /// <summary>Capture PNG de la fenetre (rendu Skia) dans le dossier des captures ; rend le chemin.</summary>
    public string Shot(string name, string? dir = null)
    {
        Tick(2);
        dir ??= ShotsDir;
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, name + ".png");
        using WriteableBitmap? frame = Window.CaptureRenderedFrame();
        if (frame is null) throw new InvalidOperationException("aucune image rendue");
        frame.Save(path);
        return path;
    }

    public T? Find<T>(string name) where T : Control => Window.FindControl<T>(name) ?? FindDeep<T>(Window, name);

    private static T? FindDeep<T>(Visual root, string name) where T : Control
    {
        foreach (var v in Avalonia.VisualTree.VisualExtensions.GetVisualDescendants(root))
            if (v is T t && t.Name == name) return t;
        return null;
    }

    public async ValueTask DisposeAsync()
    {
        Window.GuardUnsavedOnClose = false;
        Window.Close();
        Console.Dispose();
        await Session.DisposeAsync();
        _audio.Dispose();
        if (!_keepDir) try { Directory.Delete(_dir, recursive: true); } catch (Exception) { }
    }

    public IDialogService DialogService { get; }
    public RecordingFilePicker Files { get; }
    public RecordingClipboard Clipboard { get; }
    public RecordingFolders Folders { get; }
    public ClientConfig Config { get; }
    public ConsoleService Console { get; }
    public List<FakeConsoleLink> Links { get; } = new();
    public List<bool> MotionApplied { get; } = new();
    public string DataDir => _dir;

    /// <summary>Ouverture de dossiers des tests : note les demandes, n'ouvre rien a l'ecran.</summary>
    public sealed class RecordingFolders : Radio.Client.Presentation.Abstractions.IFolderLauncher
    {
        public List<string> Opened { get; } = new();
        public bool OpenFolder(string path) { Opened.Add(path); return Directory.Exists(path); }
    }

    /// <summary>Peripheriques audio fictifs (neutres) : deux sorties, un micro.</summary>
    public sealed class FakeDevices : Radio.Client.Core.Settings.IAudioDeviceCatalog
    {
        public IReadOnlyList<Radio.Audio.AudioDeviceInfo> Outputs() => new[]
        {
            new Radio.Audio.AudioDeviceInfo("out-1", "Sortie studio 1-2", Radio.Audio.AudioApi.WasapiShared, true),
            new Radio.Audio.AudioDeviceInfo("out-2", "Casque régie", Radio.Audio.AudioApi.WasapiShared, false),
        };
        public IReadOnlyList<Radio.Audio.Recording.AudioInputDeviceInfo> Inputs() => new[]
        {
            new Radio.Audio.Recording.AudioInputDeviceInfo("in-1", "Micro studio", Radio.Audio.AudioApi.WasapiShared, true, 2, 48000),
        };
    }

    /// <summary>Liaison de console fictive : « connectée » des Start, trames emises a la demande.</summary>
    public sealed class FakeConsoleLink : Radio.Automation.Remote.IConsoleLink
    {
        public FakeConsoleLink(Radio.Automation.Remote.DhdRm2200dOptions options, string captureDir)
        {
            Options = options;
            CaptureDirectory = captureDir;
            Status = Radio.Automation.Remote.ConsoleLinkStatus.Idle(options.Host, options.Port);
        }
        public Radio.Automation.Remote.DhdRm2200dOptions Options { get; }
        public string Name => "dhd";
        public Radio.Automation.Remote.ConsoleFraming Framing => Options.Framing;
        public Radio.Automation.Remote.ConsoleLinkStatus Status { get; private set; }
        public bool CaptureEnabled { get; set; }
        public string CaptureDirectory { get; }
        public IReadOnlyList<Radio.Automation.Remote.ConsoleDiscovery> Discovered => Array.Empty<Radio.Automation.Remote.ConsoleDiscovery>();
        public event Action<Radio.Automation.Remote.ConsoleLinkStatus>? StatusChanged;
        public event Action<Radio.Automation.Remote.ConsoleFrame>? FrameReceived;
        public void Start()
        {
            Status = Status with { State = Radio.Automation.Remote.ConsoleLinkState.Connected, ConnectedSinceUtc = DateTime.UtcNow };
            StatusChanged?.Invoke(Status);
        }
        public void Stop() { }
        public void Dispose() { }
        public void Emit(byte[] bytes) => FrameReceived?.Invoke(new Radio.Automation.Remote.ConsoleFrame(DateTime.UtcNow, bytes, Framing));
    }

    /// <summary>Selecteur de fichiers des tests : rend les fichiers prepares, note les demandes.</summary>
    public sealed class RecordingFilePicker : Radio.Client.Presentation.Abstractions.IFilePickerService
    {
        public List<string>? FilesToPick { get; set; }
        public string? FolderToPick { get; set; }
        public int Asked { get; private set; }
        public Task<string?> PickFileAsync(string title, IReadOnlyList<string> patterns, string? initialDirectory = null) { Asked++; return Task.FromResult(FilesToPick?.FirstOrDefault()); }
        public Task<IReadOnlyList<string>?> PickFilesAsync(string title, IReadOnlyList<string> patterns) { Asked++; return Task.FromResult<IReadOnlyList<string>?>(FilesToPick); }
        /// <summary>Fichier rendu par le selecteur d'enregistrement (null = l'operateur annule) ; le nom propose est note.</summary>
        public string? FileToSave { get; set; }
        public string? SuggestedName { get; private set; }
        public Task<string?> SaveFileAsync(string title, string suggestedName, IReadOnlyList<string> patterns) { Asked++; SuggestedName = suggestedName; return Task.FromResult(FileToSave); }
        public Task<string?> PickFolderAsync(string title, string? initialDirectory = null) { Asked++; return Task.FromResult(FolderToPick); }
    }

    public sealed class RecordingClipboard : Radio.Client.Presentation.Abstractions.IClipboardService
    {
        public string? Text { get; private set; }
        public Task SetTextAsync(string text) { Text = text; return Task.CompletedTask; }
    }

    /// <summary>Repond au prochain dialogue de la coquille (dans la boucle imbriquee d'une confirmation synchrone) : vrai = le verbe.</summary>
    public void AnswerNextDialog(bool confirm)
    {
        void Handler(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
        {
            if (e.PropertyName != nameof(DialogHostViewModel.Current) || Dialogs.Current is not { } d) return;
            Dialogs.PropertyChanged -= Handler;
            Dispatcher.UIThread.Post(() => (confirm ? d.ConfirmCommand : d.CancelCommand).Execute(null));
        }
        Dialogs.PropertyChanged += Handler;
    }

    /// <summary>Attend une tache en faisant tourner le dispatcher (chargements asynchrones des ecrans).</summary>
    public void Wait(Task task, int maxFrames = 200)
    {
        for (int i = 0; i < maxFrames && !task.IsCompleted; i++) Tick();
        if (task.IsFaulted) throw task.Exception!;
    }

    public sealed class RecordingBrowser : Radio.Client.Presentation.Abstractions.IBrowserLauncher
    {
        public List<Uri> Opened { get; } = new();
        public bool Open(Uri uri) { Opened.Add(uri); return true; }
    }
}
