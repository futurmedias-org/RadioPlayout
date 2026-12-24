using System.Collections.Concurrent;
using System.Collections.ObjectModel;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Threading;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Composition;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Platform;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Session expiree avec l'antenne ouverte, dans le nouveau poste (ADR-0016, docs/ux/poste-avalonia.md) : le serveur refuse le jeton, un bandeau propose « Se reconnecter », l'ecran de connexion s'ouvre dans un volet a cote
/// de l'antenne, mot de passe puis code, et le jeton neuf repart sur le client de l'antenne, sans fermer la session ni toucher a l'audio. Une session valide ne voit jamais ce bandeau.
/// Banc : le vrai chemin du poste (ecran de connexion, <see cref="StationLauncher.OpenLive"/>, coquille, fenetre, audio logiciel) contre un serveur simule ; aucune connexion reelle, aucun profil de l'utilisateur.
/// Captures dans RADIO_SHOTS_DIR_RECONNECT.
/// </summary>
public sealed class ReconnectBannerTests
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_RECONNECT") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "reconnexion");

    private const string GoodCode = "123456";
    private static readonly string[] RecoveryCodes = { "7KQ2-M9XA-4TPF-H3ZC", "A1B2-C3D4-E5F6-G7H8", "J9K8-M7N6-P5Q4-R3S2" };

    /// <summary>Serveur 1.20 simule : jetons au format JWT, connexion, code, enrolement, renouvellement, et juste ce qu'il faut d'antenne pour faire tourner la session.</summary>
    private sealed class FakeServer : HttpMessageHandler
    {
        private int _serial;
        private static string B64(string json) => Convert.ToBase64String(Encoding.UTF8.GetBytes(json)).TrimEnd('=').Replace('+', '-').Replace('/', '_');

        public readonly ConcurrentDictionary<string, bool> Valid = new();
        public readonly ConcurrentQueue<string> Log = new();
        /// <summary>Ce que le serveur attend apres le mot de passe ; null = session ouverte tout de suite.</summary>
        public string? SecondFactor;
        /// <summary>Le prochain appel authentifie est refuse une fois, jeton toujours valide (le renouvellement passe).</summary>
        public volatile bool RefuseOnce;
        public HttpStatusCode? RefreshStatus;
        public Exception? RefreshThrows;
        public string? LastIssued;
        /// <summary>Etat d'antenne rendu par le serveur (studio local : la playlist que le poste reprend).</summary>
        public IReadOnlyList<PlaylistEntryDto> Playlist = Array.Empty<PlaylistEntryDto>();

        public int Count(string endsWith) => Log.Count(l => l.EndsWith(endsWith, StringComparison.Ordinal));

        /// <summary>Tous les jetons deja donnes ne valent plus rien : fin des 12 h, le renouvellement est refuse aussi.</summary>
        public void ExpireTokens() => Valid.Clear();

        private string Issue()
        {
            var now = DateTime.UtcNow;
            string token = B64("{\"alg\":\"HS256\",\"typ\":\"JWT\"}") + "." + B64($"{{\"sub\":\"1\",\"name\":\"julie\",\"iat\":{new DateTimeOffset(now).ToUnixTimeSeconds()},\"exp\":{new DateTimeOffset(now.AddHours(12)).ToUnixTimeSeconds()},\"n\":{Interlocked.Increment(ref _serial)}}}") + ".c2lnbmF0dXJl";
            Valid[token] = true;
            LastIssued = token;
            return token;
        }

        private static UserDto User() => new(1, "julie", "Julie Martin", UserRole.Host, true, Array.Empty<string>(), null);
        private static readonly StationSummaryDto[] Stations = { new(1, "RADIO", "Ma radio", "Europe/Paris", true, 10, true, StationHostingStates.OnAir), new(2, "ROCK", "Radio Rock", "Europe/Paris", true, 10, true, StationHostingStates.OnAir) };
        private LoginResponse Session(string token) => new(token, DateTime.UtcNow.AddHours(12), User(), Stations, ContractVersion.Full, "test");

        private static AirLockDto Held => new(1, LockHolderKind.Client, "poste", "Studio", DateTime.UtcNow.AddMinutes(1), false);

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            string path = request.RequestUri!.AbsolutePath;
            Log.Enqueue(path);
            string? bearer = request.Headers.Authorization?.Parameter;
            string body = request.Content is null ? "" : await request.Content.ReadAsStringAsync(ct);
            switch (path)
            {
                case "/api/health": return Json(HttpStatusCode.OK, new ServerHealthDto("Ok", 60, "RADIO", "OnAir"));
                case "/api/version": return Json(HttpStatusCode.OK, new ServerInfoDto("test", ContractVersion.Full, DateTime.UtcNow, new[] { "RADIO", "ROCK" }));
                case "/api/auth/login":
                    if (JsonSerializer.Deserialize<LoginRequest>(body, ApiClient.Json)!.Password != "secret") return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("identifiants refusés"));
                    return SecondFactor is { } next ? Json(HttpStatusCode.Forbidden, new ApiErrorDto("code requis", null, ContractVersion.Full, next, "jeton-court")) : Json(HttpStatusCode.OK, Session(Issue()));
                case "/api/auth/totp/verify":
                    return JsonSerializer.Deserialize<TotpVerifyRequest>(body, ApiClient.Json)!.Code == GoodCode
                        ? Json(HttpStatusCode.OK, Session(Issue()) with { RecoveryCodesLeft = 7 })
                        : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                case "/api/auth/totp/enroll":
                    return Json(HttpStatusCode.OK, new TotpEnrollmentDto(TotpGuide.Issuer, "julie", "JBSWY3DPEHPK3PXP", "otpauth://totp/x", Enumerable.Repeat(new string('1', 21), 21).ToArray(), 6, 30));
                case "/api/auth/totp/enroll/confirm":
                    return JsonSerializer.Deserialize<TotpEnrollConfirmRequest>(body, ApiClient.Json)!.Code == GoodCode
                        ? Json(HttpStatusCode.OK, new TotpEnrollConfirmResponse(Session(Issue()), RecoveryCodes))
                        : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                case "/api/auth/refresh":
                    if (RefreshThrows is { } thrown) throw thrown;
                    if (RefreshStatus is { } status) return Json(status, new ApiErrorDto("refus simulé"));
                    return bearer is not null && Valid.ContainsKey(bearer) ? Json(HttpStatusCode.OK, Session(Issue())) : Unauthorized();
            }
            if (bearer is null || !Valid.ContainsKey(bearer)) return Unauthorized();
            if (RefuseOnce) { RefuseOnce = false; return Unauthorized(); }
            if (path == "/api/auth/me") return Json(HttpStatusCode.OK, new { user = User(), stations = Stations });
            if (path == "/api/stations") return Json(HttpStatusCode.OK, Stations);
            if (path.EndsWith("/state", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new StationStateDto(1, "RADIO", DateTime.UtcNow, AirLockDto.Free(1), 2, false, Playlist, null, 0, 0, 0, Array.Empty<string>()));
            if (path.EndsWith("/heartbeat", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new HeartbeatResponse(true, DateTime.UtcNow, Held, true, null));
            if (path.EndsWith("/control/request", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new LockResult(true, Held, Guid.NewGuid(), null));
            if (path.EndsWith("/control/release", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, true);
            if (path.EndsWith("/encoders/status", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, Array.Empty<EncoderStatusDto>());
            if (path.EndsWith("/health", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new HealthReportDto(HealthStatus.Ok, DateTime.UtcNow, Array.Empty<HealthCheckDto>(), TimeSpan.FromMinutes(1)));
            if (path.EndsWith("/asrun", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, 0);
            return Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu", path));
        }

        private static HttpResponseMessage Unauthorized() => Json(HttpStatusCode.Unauthorized, new ApiErrorDto("non authentifié", "jeton absent, invalide ou expiré"));

        private static HttpResponseMessage Json(HttpStatusCode code, object body)
            => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json), Encoding.UTF8, "application/json") };
    }

    /// <summary>Un poste relie au serveur simule, ouvert comme par l'ecran de connexion : meme assemblage que la racine de composition, avec une horloge manuelle et l'audio logiciel.</summary>
    private sealed class Rig : IAsyncDisposable
    {
        private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-reconnect-tests", Guid.NewGuid().ToString("N"));
        private readonly AudioHost _audio;
        private readonly ManualUiClock _clock = new();
        private DateTime _now = DateTime.Now;
        private readonly bool _studioLocal;
        private readonly List<ApiClient> _clients = new();

        public FakeServer Server { get; } = new();
        public ClientConfig Config { get; }
        public ConnectViewModel Connect { get; }
        public RootViewModel Root { get; }
        public MainWindow Window { get; }
        public ToastService Toasts { get; }
        public DialogHostViewModel Dialogs { get; } = new();
        public int ShellsOpened { get; private set; }

        public Rig(double width, double height, bool studioLocal = false)
        {
            _studioLocal = studioLocal;
            ClientVersion.Use(typeof(App).Assembly);
            Directory.CreateDirectory(_dir);
            Config = new ClientConfig { StoragePath = Path.Combine(_dir, "client.json"), ClientName = "STUDIO-1", ServerUrl = "https://serveur.exemple:8443" };
            _audio = new AudioHost(Config, _ => { }, softwareOnly: true, dataDir: _dir);
            Toasts = new ToastService(_clock);
            Connect = new ConnectViewModel(Config, u => Client(u));
            var files = new DemoPost.RecordingFilePicker();
            var dialogService = new AvaloniaDialogService(Dialogs, files);
            var launcher = new StationLauncher(Config, _audio, _clock, new AvaloniaUiDispatcher(), dialogService, _dir, _ => { });
            RootViewModel root = null!;
            root = new RootViewModel(Connect, () => throw new InvalidOperationException("pas de démonstration ici"), r =>
            {
                ShellsOpened++;
                var sessionClock = new SessionUiClock(_clock);
                var session = launcher.OpenLive(r, sessionClock);
                session.Own(sessionClock);
                return Task.FromResult(new ShellViewModel(session, sessionClock, Toasts, Dialogs, new DemoPost.RecordingBrowser(), null, new ShellOptions(dialogService, files, new DemoPost.RecordingClipboard(), _dir)
                {
                    Folders = new DemoPost.RecordingFolders(),
                    Config = Config,
                    Devices = new DemoPost.FakeDevices(),
                    SystemReducesMotion = () => true,
                    ApplyMotion = _ => { },
                    Antenna = new AntennaSwitchOptions(Connect.Stations, root.SwitchAsync),
                }));
            })
            { AirReleaseFade = TimeSpan.Zero };
            Root = root;
            Window = new MainWindow { DataContext = root, Width = width, Height = height };
            Window.Show();
            Tick(3);
        }

        private ApiClient Client(Uri u)
        {
            var c = new ApiClient(u, handler: Server);
            _clients.Add(c);
            return c;
        }

        public ShellViewModel Shell => Root.Shell ?? throw new Xunit.Sdk.XunitException("aucune coquille ouverte");
        public MainViewModel Main => Shell.Main;
        public StationSession Session => Shell.Session;

        public void Tick(int frames = 1)
        {
            for (int i = 0; i < frames; i++)
            {
                _now = _now.AddMilliseconds(40);
                _clock.Advance(TimeSpan.FromMilliseconds(40), _now);
                Dispatcher.UIThread.RunJobs();
            }
            AvaloniaHeadlessPlatform.ForceRenderTimerTick();
            Dispatcher.UIThread.RunJobs();
        }

        /// <summary>Attend en temps reel (reponses du serveur simule, moteur audio) en faisant tourner l'interface.</summary>
        public void Until(Func<bool> done, string what, double seconds = 15)
        {
            var end = DateTime.UtcNow.AddSeconds(seconds);
            while (!done())
            {
                if (DateTime.UtcNow > end) throw new TimeoutException($"Rien apres {seconds} s : {what}");
                Tick();
                Thread.Sleep(5);
            }
            Tick(2);
        }

        public void Finish(Task task, string what) { Until(() => task.IsCompleted, what); if (task.IsFaulted) throw task.Exception!; }

        /// <summary>L'ecran de connexion de l'ouverture du poste : compte, mot de passe, station, puis la coquille.</summary>
        public void Open()
        {
            Connect.Username = "julie";
            Connect.Password = "secret";
            Finish(Connect.LoginCommand.ExecuteAsync(null), "connexion");
            Connect.HasError.Should().BeFalse(Connect.Status);
            Connect.SelectedStation = Connect.Stations.Single(s => s.Code == "RADIO");
            Connect.StudioLocal = _studioLocal;
            Connect.ConnectCommand.Execute(null);
            Until(() => Root.Shell is not null, "ouverture de l'antenne");
            Tick(5);
        }

        /// <summary>Le serveur ne reconnait plus le jeton, renouvellement compris, et un appel normal de la session s'en apercoit.</summary>
        public void ExpireSession()
        {
            Server.ExpireTokens();
            var call = _clients.Last().GetAsync<List<StationSummaryDto>>("/api/stations");
            Until(() => call.IsCompleted, "l'appel refuse");
            call.IsFaulted.Should().BeTrue("le jeton est refuse");
            Until(() => Main.IsSessionExpired, "la coquille le sait");
        }

        public ApiClient LiveClient => _clients.Last();

        public T Find<T>(string name) where T : Control
            => Window.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.Name == name) ?? throw new Xunit.Sdk.XunitException($"{name} introuvable");

        public bool Shows(string name) => Window.GetVisualDescendants().OfType<Control>().Any(c => c.Name == name && c.IsEffectivelyVisible && c.Bounds is { Width: > 0, Height: > 0 });

        /// <summary>Clic a la souris du banc (Avalonia.Headless : rien a voir avec le vrai bureau) au milieu d'un controle.</summary>
        public void ClickOn(Control control)
        {
            var center = control.TranslatePoint(new Point(control.Bounds.Width / 2, control.Bounds.Height / 2), Window)!.Value;
            Window.MouseDown(center, MouseButton.Left);
            Tick();
            Window.MouseUp(center, MouseButton.Left);
            Tick(3);
        }

        public string Shot(string name)
        {
            Tick(3);
            Directory.CreateDirectory(ShotsDir);
            string path = Path.Combine(ShotsDir, name + ".png");
            using var frame = Window.CaptureRenderedFrame() ?? throw new InvalidOperationException("aucune image rendue");
            frame.Save(path);
            return path;
        }

        public async ValueTask DisposeAsync()
        {
            Window.GuardUnsavedOnClose = false;
            Window.Close();
            if (Root.Shell is { } shell) await shell.Session.DisposeAsync();
            _audio.Dispose();
            try { Directory.Delete(_dir, recursive: true); } catch (Exception) { }
        }
    }

    private static string Wav(string dir, int seconds)
    {
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, "long.wav");
        const int rate = 48000;
        int frames = rate * seconds;
        using var w = new BinaryWriter(File.Create(path));
        w.Write(Encoding.ASCII.GetBytes("RIFF")); w.Write(36 + frames * 4); w.Write(Encoding.ASCII.GetBytes("WAVEfmt ")); w.Write(16); w.Write((short)1); w.Write((short)2);
        w.Write(rate); w.Write(rate * 4); w.Write((short)4); w.Write((short)16); w.Write(Encoding.ASCII.GetBytes("data")); w.Write(frames * 4);
        for (int i = 0; i < frames; i++)
        {
            short s = (short)(Math.Sin(2 * Math.PI * 440 * i / rate) * 8000);
            w.Write(s); w.Write(s);
        }
        return path;
    }

    // ------------------------------------------------------------------ le parcours

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task An_expired_session_reopens_with_the_password_and_the_code_without_closing_anything(int width, int height)
    {
        await using var rig = new Rig(width, height);
        rig.Open();
        var shell = rig.Shell;
        var session = rig.Session;
        var api = rig.LiveClient;
        string oldToken = rig.Config.SessionToken!;
        bool sessionClosed = false;
        session.Own(new Flag(() => sessionClosed = true));

        // Session valide : aucun bandeau.
        rig.Shows("SessionExpiredBanner").Should().BeFalse();
        shell.ShowSessionExpiredBanner.Should().BeFalse();
        rig.Shot($"01-session-valide-{width}");

        // Le serveur refuse le jeton : le bandeau, et rien d'autre ne bouge.
        rig.Server.SecondFactor = ApiErrorCodes.TotpRequired;
        rig.ExpireSession();
        rig.Shows("SessionExpiredBanner").Should().BeTrue();
        rig.Find<TextBlock>("SessionExpiredTitle").Text.Should().Be("Session expirée : reconnectez-vous pour reprendre la télécommande.");
        rig.Find<TextBlock>("SessionExpiredDetailText").Text.Should().Contain("l'antenne continue sur le serveur");
        var banner = rig.Find<Border>("SessionExpiredBanner");
        banner.Bounds.Height.Should().BeLessThan(50, "un bandeau discret, pas un ecran");
        NothingCutOff(rig, "SessionExpiredTitle", "SessionExpiredDetailText", "ReconnectButton");
        rig.Root.Page.Should().BeSameAs(shell);
        rig.Shot($"02-bandeau-{width}");

        // Le changement d'antenne reste refuse avec l'ancien jeton, et le dit : rien ne se ferme.
        (await rig.Root.SwitchAsync(rig.Connect.Stations.Single(s => s.Code == "ROCK"), studioLocal: false)).Should().Contain("reconnectez-vous");
        rig.Root.Page.Should().BeSameAs(shell);
        sessionClosed.Should().BeFalse();

        // « Se reconnecter » : a la souris du banc, l'ecran s'ouvre dans son volet.
        rig.ClickOn(rig.Find<Button>("ReconnectButton"));
        rig.Shows("ReconnectPanel").Should().BeTrue();
        var connect = shell.Reconnection!;
        connect.IsReconnect.Should().BeTrue();
        connect.Heading.Should().Be("Reconnexion");
        connect.Username.Should().Be("julie");
        rig.Root.Page.Should().BeSameAs(shell, "la page de la fenetre reste la coquille");
        rig.Shows("DemoButton").Should().BeFalse("pas de demonstration sur une antenne ouverte");
        rig.Shows("CancelReconnectButton").Should().BeTrue();
        rig.Find<TextBox>("PasswordBox").IsFocused.Should().BeTrue("le curseur attend le mot de passe");
        rig.Shot($"03-reconnexion-mot-de-passe-{width}");

        // Le volet ne masque ni les decks ni le transport (ADR-0016 : une modale masquerait l'antenne), a toutes les tailles.
        var panel = rig.Find<Border>("ReconnectPanel");
        double panelRight = panel.TranslatePoint(new Point(panel.Bounds.Width, 0), rig.Window)!.Value.X;
        var decks = rig.Find<Control>("DeckColumn");
        decks.TranslatePoint(new Point(0, 0), rig.Window)!.Value.X.Should().BeGreaterThanOrEqualTo(panelRight, "decks et transport restent a droite du volet");

        // Changer d'antenne attend la fin de la reconnexion, et le dit : le clic arrive, rien ne se ferme.
        rig.ClickOn(rig.Find<Button>("UseStudioButton"));
        rig.Dialogs.Current.Should().BeNull();
        rig.Toasts.Items.Should().Contain(t => t.Message == "Antenne inchangée" && t.Detail!.Contains("reconnexion"));
        rig.Root.Page.Should().BeSameAs(shell);
        rig.Find<TextBox>("PasswordBox").Focus();
        rig.Tick(2);

        // Mot de passe au clavier du banc, Entree : le code est demande, sur le client de l'antenne.
        rig.Window.KeyTextInput("secret");
        rig.Tick(2);
        connect.Password.Should().Be("secret");
        rig.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        rig.Until(() => connect.Step == ConnectStep.Code, "le code est demande");
        rig.Find<TextBox>("CodeBox").IsFocused.Should().BeTrue("le curseur attend le code");
        connect.Password.Should().BeEmpty("oublie des cette etape");
        api.IsSessionExpired.Should().BeTrue("pas de session avant le code");
        rig.Shows("SessionExpiredBanner").Should().BeTrue();
        rig.Shot($"04-reconnexion-code-{width}");

        // Mauvais code : ecrit sous le champ, l'ecran reste, l'ancien etat aussi.
        rig.Window.KeyTextInput("000000");
        rig.Tick(2);
        rig.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        rig.Until(() => connect.HasError, "le refus s'ecrit");
        connect.Status.Should().Be(TotpGuide.CodeInvalid);
        rig.Shows("CodeError").Should().BeTrue();
        api.IsSessionExpired.Should().BeTrue();
        rig.Shot($"05-reconnexion-code-refuse-{width}");

        // Bon code : l'ecran se ferme, la session repart, sur la meme coquille et le meme client.
        int pollsBefore = rig.Server.Count("/encoders/status");
        connect.TotpCode = GoodCode;
        rig.Tick(2);
        rig.Finish(connect.SubmitCodeCommand.ExecuteAsync(null), "code accepte");
        rig.Until(() => shell.Reconnection is null, "l'ecran se ferme");
        rig.Until(() => !rig.Main.IsSessionExpired, "la session est rouverte");
        rig.Shows("SessionExpiredBanner").Should().BeFalse();
        rig.Shows("ReconnectPanel").Should().BeFalse();
        api.IsSessionExpired.Should().BeFalse();
        api.Token.Should().Be(rig.Server.LastIssued, "le jeton neuf est sur le client de l'antenne");
        rig.Config.SessionToken.Should().Be(api.Token).And.NotBe(oldToken);
        File.ReadAllText(rig.Config.StoragePath!).Should().NotContain(api.Token!, "jamais en clair dans client.json (contrat 1.23 : seul « Rester connecté » garde la session, protégée)");
        rig.Root.Page.Should().BeSameAs(shell);
        rig.Session.Should().BeSameAs(session);
        sessionClosed.Should().BeFalse("la session n'a jamais ete fermee");
        rig.ShellsOpened.Should().Be(1, "aucune antenne n'a ete rouverte");
        rig.Server.Count("/control/release").Should().Be(0);
        rig.Until(() => rig.Server.Count("/encoders/status") > pollsBefore, "le sondage repart");
        rig.Toasts.Items.Select(t => t.Message).Should().Contain(m => m.Contains("Session rouverte"), "l'operateur le lit");
        rig.Toasts.Items.Select(t => t.Message).Should().Contain(m => m.StartsWith(TotpGuide.RecoveryLeft(7), StringComparison.Ordinal), "le code de secours restant se dit aussi");
        rig.Shot($"06-session-rouverte-{width}");

        // Et le changement d'antenne de 49b4bf6 repart sur le jeton neuf, sans repasser par l'ecran de connexion.
        var move = rig.Shell.Antenna!.OpenAsync(rig.Connect.Stations.Single(s => s.Code == "ROCK"));
        rig.Finish(move, "passage sur l'autre station");
        rig.Until(() => !ReferenceEquals(rig.Root.Shell, shell), "l'autre antenne s'ouvre");
        rig.Session.StationCode.Should().Be("ROCK");
        rig.ShellsOpened.Should().Be(2);
        sessionClosed.Should().BeTrue("seul le changement d'antenne ferme l'ancienne session");
        rig.Shows("SessionExpiredBanner").Should().BeFalse();
    }

    private sealed class Flag(Action onDispose) : IDisposable
    {
        public void Dispose() => onDispose();
    }

    private static void NothingCutOff(Rig rig, params string[] names)
    {
        double right = rig.Window.Bounds.Width;
        foreach (var name in names)
        {
            var control = rig.Find<Control>(name);
            control.TranslatePoint(new Point(control.Bounds.Width, 0), rig.Window)!.Value.X.Should().BeLessThanOrEqualTo(right, $"{name} reste dans la fenetre");
            if (control is TextBlock t) t.TextLayout.WidthIncludingTrailingWhitespace.Should().BeLessThanOrEqualTo(t.Bounds.Width + 1, $"« {t.Text} » tient sur sa ligne");
        }
    }

    [AvaloniaFact]
    public async Task A_reset_account_goes_through_the_instructions_and_the_recovery_codes_with_the_antenna_open()
    {
        await using var rig = new Rig(1280, 720);
        rig.Open();
        var shell = rig.Shell;
        rig.Server.SecondFactor = ApiErrorCodes.TotpEnrollmentRequired;
        rig.ExpireSession();
        rig.Main.ReconnectCommand.Execute(null);
        rig.Tick(4);
        var connect = shell.Reconnection!;
        connect.Password = "secret";
        rig.Finish(connect.LoginCommand.ExecuteAsync(null), "mot de passe");
        rig.Until(() => connect.Step == ConnectStep.Enroll, "les instructions");
        rig.Find<QrCodeView>("EnrollQr").IsEffectivelyVisible.Should().BeTrue();
        rig.Shows("CancelReconnectButton").Should().BeTrue("on peut encore remettre a plus tard");
        rig.Find<Border>("ReconnectPanel").Bounds.Bottom.Should().BeLessThanOrEqualTo(rig.Window.Bounds.Height, "le formulaire defile dans son volet");
        rig.Shot("07-reconnexion-enrolement-1280");

        connect.TotpCode = GoodCode;
        rig.Tick(2);
        rig.Finish(connect.SubmitCodeCommand.ExecuteAsync(null), "premier code");
        rig.Until(() => connect.Step == ConnectStep.RecoveryCodes, "les codes de secours");
        rig.Until(() => !rig.Main.IsSessionExpired, "la session est deja rouverte");

        // Les codes ne se montrent qu'une fois : l'ecran reste, et on n'en sort pas sans les avoir vus, ni par le bouton ni par Echap.
        rig.Shows("SessionExpiredBanner").Should().BeFalse();
        rig.Shows("ReconnectPanel").Should().BeTrue();
        rig.Shows("CancelReconnectButton").Should().BeFalse();
        connect.CancelReconnectCommand.CanExecute(null).Should().BeFalse();
        KeyRouter.Route(shell, Key.Escape, KeyModifiers.None, inTextInput: false).Should().BeTrue();
        shell.Reconnection.Should().BeSameAs(connect);
        rig.Find<SelectableTextBlock>("RecoveryCodes").Text.Should().Contain(RecoveryCodes[0]);
        rig.Shot("08-reconnexion-codes-de-secours-1280");

        // Changer d'antenne ferait perdre ces codes : refuse tant que le volet est ouvert.
        rig.Finish(shell.Antenna!.OpenAsync(rig.Connect.Stations.Single(s => s.Code == "ROCK")), "changement refuse");
        rig.Root.Page.Should().BeSameAs(shell);
        rig.ShellsOpened.Should().Be(1);
        shell.Reconnection.Should().BeSameAs(connect);

        rig.Find<Button>("RecoveryContinue").Command!.Execute(null);
        rig.Tick(4);
        shell.Reconnection.Should().BeNull();
        rig.Config.SessionToken.Should().Be(rig.LiveClient.Token);
        rig.Root.Page.Should().BeSameAs(shell);
    }

    [AvaloniaFact]
    public async Task Later_keeps_the_banner_and_the_screen_can_be_opened_again()
    {
        await using var rig = new Rig(1280, 720);
        rig.Open();
        var shell = rig.Shell;
        rig.Server.SecondFactor = ApiErrorCodes.TotpRequired;
        rig.ExpireSession();

        rig.ClickOn(rig.Find<Button>("ReconnectButton"));
        var first = shell.Reconnection!;
        rig.ClickOn(rig.Find<Button>("CancelReconnectButton"));
        shell.Reconnection.Should().BeNull();
        rig.Shows("SessionExpiredBanner").Should().BeTrue("la session reste expiree");
        rig.Main.IsSessionExpired.Should().BeTrue();

        // Echap en plein code : le jeton court est oublie, et une nouvelle ouverture repart du mot de passe.
        rig.Main.ReconnectCommand.Execute(null);
        rig.Tick(4);
        var second = shell.Reconnection!;
        second.Should().NotBeSameAs(first);
        second.Password = "secret";
        rig.Finish(second.LoginCommand.ExecuteAsync(null), "mot de passe");
        rig.Until(() => second.Step == ConnectStep.Code, "le code");
        KeyRouter.Route(shell, Key.Escape, KeyModifiers.None, inTextInput: true).Should().BeTrue();
        rig.Tick(3);
        shell.Reconnection.Should().BeNull();
        second.Step.Should().Be(ConnectStep.Credentials);

        rig.Main.ReconnectCommand.Execute(null);
        rig.Tick(4);
        shell.Reconnection!.Step.Should().Be(ConnectStep.Credentials);
        shell.Reconnection.Status.Should().StartWith("Session expirée");

        // Reouverture sans mot de passe bon : refus ecrit, rien d'autre.
        shell.Reconnection.Password = "mauvais";
        rig.Finish(shell.Reconnection.LoginCommand.ExecuteAsync(null), "mauvais mot de passe");
        shell.Reconnection.ShowLoginError.Should().BeTrue();
        rig.Main.IsSessionExpired.Should().BeTrue();
        rig.Root.Page.Should().BeSameAs(shell);
    }

    // ------------------------------------------------------------------ l'audio

    [AvaloniaFact]
    public async Task In_studio_local_the_engine_keeps_playing_the_same_title_through_the_whole_reconnection()
    {
        await using var rig = new Rig(1600, 900, studioLocal: true);
        string file = Wav(Path.Combine(Path.GetTempPath(), "radio-reconnect-tests", Guid.NewGuid().ToString("N")), seconds: 40);
        rig.Server.Playlist = new[]
        {
            new PlaylistEntryDto(1, 11, ItemKind.Music, "Titre long", "Artiste", file, 40_000, new CuePointsDto(0, null, null, null, null, null, null, 0), 0, null, 2000, 0, DateTime.UtcNow, null, null, null),
        };
        rig.Open();
        var shell = rig.Shell;
        var session = rig.Session;
        rig.Until(() => session.HoldsAir(), "le poste prend l'antenne");
        rig.Until(() => rig.Main.HasCurrent && rig.Main.CurrentTitle == "Titre long", "le titre part");
        rig.Until(() => rig.Main.Remaining > TimeSpan.Zero, "le reste s'affiche");

        rig.Server.SecondFactor = ApiErrorCodes.TotpRequired;
        rig.ExpireSession();
        rig.Find<TextBlock>("SessionExpiredDetailText").Text.Should().Contain("continue de jouer l'antenne en studio local");
        rig.Shot("09-studio-local-bandeau-1600");
        var atExpiry = rig.Main.Remaining;

        // Pendant toute la reconnexion : le temps restant descend, en temps reel, sur le meme titre.
        rig.Main.ReconnectCommand.Execute(null);
        rig.Tick(4);
        var connect = shell.Reconnection!;
        rig.Shot("10-studio-local-reconnexion-1600");
        connect.Password = "secret";
        rig.Finish(connect.LoginCommand.ExecuteAsync(null), "mot de passe");
        rig.Until(() => connect.Step == ConnectStep.Code, "le code");
        rig.Until(() => rig.Main.Remaining < atExpiry - TimeSpan.FromSeconds(1), "le titre avance pendant la saisie", seconds: 10);
        rig.Main.CurrentTitle.Should().Be("Titre long");
        session.HoldsAir().Should().BeTrue("ce poste tient toujours l'antenne");

        connect.TotpCode = GoodCode;
        rig.Tick(2);
        rig.Finish(connect.SubmitCodeCommand.ExecuteAsync(null), "code");
        rig.Until(() => !rig.Main.IsSessionExpired, "session rouverte");
        var atReconnect = rig.Main.Remaining;

        rig.Until(() => rig.Main.Remaining < atReconnect - TimeSpan.FromSeconds(1), "le titre continue apres", seconds: 10);
        rig.Main.CurrentTitle.Should().Be("Titre long");
        session.HoldsAir().Should().BeTrue();
        rig.Server.Count("/control/release").Should().Be(0, "l'antenne n'a jamais ete rendue");
        rig.Server.Count("/control/request").Should().Be(1, "ni reprise");
        rig.Root.Page.Should().BeSameAs(shell);
        rig.ShellsOpened.Should().Be(1);
        rig.Shot("11-studio-local-rouverte-1600");

        // Rend l'antenne proprement avant la fermeture du banc.
        await session.ReleaseAir!();
    }

    [AvaloniaFact]
    public async Task With_the_screen_open_the_operator_keeps_the_antenna_at_hand()
    {
        await using var rig = new Rig(1280, 720, studioLocal: true);
        string file = Wav(Path.Combine(Path.GetTempPath(), "radio-reconnect-tests", Guid.NewGuid().ToString("N")), seconds: 40);
        rig.Server.Playlist = new[]
        {
            new PlaylistEntryDto(1, 11, ItemKind.Music, "Titre long", "Artiste", file, 40_000, new CuePointsDto(0, null, null, null, null, null, null, 0), 0, null, 2000, 0, DateTime.UtcNow, null, null, null),
        };
        rig.Open();
        var shell = rig.Shell;
        rig.Until(() => shell.Session.HoldsAir() && rig.Main.HasCurrent && rig.Main.Remaining > TimeSpan.Zero, "le titre part");
        // Le moteur joue vraiment (le temps restant descend) : un STOP envoye avant le depart du player n'aurait rien a couper.
        var started = rig.Main.Remaining;
        rig.Until(() => rig.Main.Remaining < started - TimeSpan.FromMilliseconds(500), "le titre avance");
        rig.ExpireSession();
        rig.Main.ReconnectCommand.Execute(null);
        rig.Tick(4);
        rig.Find<TextBox>("PasswordBox").IsFocused.Should().BeTrue();

        // Dans le formulaire, Espace reste au formulaire, y compris le focus sur un bouton du volet : jamais PLAY NEXT depuis l'ecran de connexion.
        KeyRouter.Route(shell, Key.Space, KeyModifiers.None, inTextInput: true).Should().BeFalse();
        var later = rig.Find<Button>("CancelReconnectButton");
        var space = new KeyEventArgs { Key = Key.Space, KeyModifiers = KeyModifiers.None, RoutedEvent = InputElement.KeyDownEvent };
        KeyRouter.Handle(shell, space, later).Should().BeFalse("le focus dans le volet compte comme un champ");
        space.Handled.Should().BeFalse();
        rig.Main.CurrentTitle.Should().Be("Titre long");

        // Les touches de fonction passent, comme dans tout champ du poste : STOP repond, volet ouvert, et le volet reste.
        KeyRouter.Route(shell, Key.F12, KeyModifiers.None, inTextInput: true).Should().BeTrue("STOP reste au clavier");
        rig.Until(() => !rig.Main.HasCurrent, "le titre s'arrete");
        rig.Shot("12-studio-local-stop-1280");
        shell.Reconnection.Should().NotBeNull();

        await shell.Session.ReleaseAir!();
    }

    // ------------------------------------------------------------------ une session valide ne voit jamais le bandeau

    [AvaloniaFact]
    public async Task A_demo_never_offers_to_reconnect_even_if_the_flag_is_raised()
    {
        await using var post = new DemoPost(1280, 720);
        post.Session.Reconnect.Should().BeNull();
        post.Shell.ShowSessionExpiredBanner.Should().BeFalse();
        post.Find<Border>("SessionExpiredBanner")!.IsEffectivelyVisible.Should().BeFalse();
        post.Main.IsSessionExpired = true;
        post.Tick(2);
        post.Shell.ShowSessionExpiredBanner.Should().BeFalse();
        post.Find<Border>("SessionExpiredBanner")!.IsEffectivelyVisible.Should().BeFalse();
        post.Main.ReconnectCommand.CanExecute(null).Should().BeFalse();
        post.Main.IsSessionExpired = false;
    }

    [AvaloniaFact]
    public async Task A_refusal_that_renewal_fixes_a_network_cut_or_a_server_error_never_show_the_banner()
    {
        await using var rig = new Rig(1280, 720);
        rig.Open();
        var shell = rig.Shell;
        var api = rig.LiveClient;
        void Quiet(string what)
        {
            rig.Tick(5);
            api.IsSessionExpired.Should().BeFalse(what);
            rig.Main.IsSessionExpired.Should().BeFalse(what);
            shell.ShowSessionExpiredBanner.Should().BeFalse(what);
            rig.Shows("SessionExpiredBanner").Should().BeFalse(what);
            rig.Main.ReconnectCommand.CanExecute(null).Should().BeFalse(what);
        }
        Quiet("session qui vient de s'ouvrir");

        // Un 401 isole : le renouvellement passe, l'appel est rejoue, personne ne doit le voir.
        rig.Server.RefuseOnce = true;
        var call = api.GetAsync<List<StationSummaryDto>>("/api/stations");
        rig.Until(() => call.IsCompleted, "l'appel rejoue");
        call.IsCompletedSuccessfully.Should().BeTrue();
        Quiet("401 repare par le renouvellement");

        // 401 et reseau coupe au renouvellement : on ne conclut pas sur une panne.
        rig.Server.RefuseOnce = true;
        rig.Server.RefreshThrows = new HttpRequestException("réseau coupé");
        call = api.GetAsync<List<StationSummaryDto>>("/api/stations");
        rig.Until(() => call.IsCompleted, "l'appel en echec");
        Quiet("reseau coupe au renouvellement");
        rig.Server.RefreshThrows = null;

        // Serveur en erreur (503) au renouvellement : pas plus.
        rig.Server.RefreshStatus = HttpStatusCode.ServiceUnavailable;
        var renew = api.RefreshAsync();
        rig.Until(() => renew.IsCompleted, "renouvellement en erreur");
        Quiet("serveur en erreur au renouvellement");
        rig.Server.RefreshStatus = null;
    }
}
