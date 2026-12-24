using System.Collections.Concurrent;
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
/// Sessions du poste (contrat 1.23, ADR-0016 complement du 2026-11-07) : « Rester connecté » (jeton de renouvellement protege par le systeme, reprise au demarrage sans mot de passe, code s'il
/// est du), « Se déconnecter » (fin de session sur le serveur, antenne rendue d'abord en studio local), code du telephone redemande sur l'antenne ouverte (volet a cote de l'antenne, rien ne
/// s'arrete). Banc : le vrai chemin du poste (ecran de connexion, <see cref="StationLauncher.OpenLive"/>, coquille, fenetre, audio logiciel) contre un serveur simule, dans un dossier
/// temporaire ; jamais le profil de l'utilisateur. Captures dans RADIO_SHOTS_DIR_SESSIONS.
/// </summary>
public sealed class SessionStayTests
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_SESSIONS") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "sessions");
    private const string GoodCode = "123456";
    private const string Renewal = "rs1.s1.c2VjcmV0LWRlLXRlc3Q";

    /// <summary>Serveur simule : 1.23 par defaut (sessions), ou plus ancien ; jetons au format JWT ; juste ce qu'il faut d'antenne pour faire tourner une session.</summary>
    private sealed class FakeServer : HttpMessageHandler
    {
        private int _serial;
        private static string B64(string json) => Convert.ToBase64String(Encoding.UTF8.GetBytes(json)).TrimEnd('=').Replace('+', '-').Replace('/', '_');

        public string Contract = ContractVersion.Full;
        public readonly ConcurrentQueue<string> Log = new();
        public readonly ConcurrentQueue<(string? Bearer, string Body)> Logouts = new();
        public readonly ConcurrentQueue<string?> Resumes = new();
        public string? SecondFactor = ApiErrorCodes.TotpRequired;
        /// <summary>A la reprise, le code est du.</summary>
        public bool ResumeNeedsCode;
        /// <summary>La session a ete terminee sur le serveur.</summary>
        public bool Ended;
        /// <summary>Le code est du sur la session ouverte : les lectures de la station sont refusees avec totp_session_required (pour le banc : un geste refuse).</summary>
        public volatile bool CodeDue;
        /// <summary>Echeance annoncee du code ; null : rien n'est redemande.</summary>
        public DateTime? Due = DateTime.UtcNow.AddHours(2);
        public bool RememberRefused;
        /// <summary>Echeance donnee apres un code accepte ; null : dans 2 heures.</summary>
        public DateTime? DueAfterCode;
        public string? LastIssued;
        /// <summary>Serveur injoignable (poste demarre avant le reseau ou le VPN) : chaque requete echoue comme une connexion refusee.</summary>
        public volatile bool Unreachable;

        public int Count(string endsWith) => Log.Count(l => l.EndsWith(endsWith, StringComparison.Ordinal));
        private bool HasSessions => Contract == ContractVersion.Full;

        private string Issue()
        {
            var now = DateTime.UtcNow;
            string token = B64("{\"alg\":\"HS256\",\"typ\":\"JWT\"}") + "." + B64($"{{\"sub\":\"1\",\"name\":\"julie\",\"iat\":{new DateTimeOffset(now).ToUnixTimeSeconds()},\"exp\":{new DateTimeOffset(now.AddHours(12)).ToUnixTimeSeconds()},\"n\":{Interlocked.Increment(ref _serial)}}}") + ".c2lnbmF0dXJl";
            LastIssued = token;
            return token;
        }

        private static UserDto User() => new(1, "julie", "Julie Martin", UserRole.Host, true, Array.Empty<string>(), null);
        private static readonly StationSummaryDto[] Stations = { new(1, "RADIO", "Ma radio", "Europe/Paris", true, 10, true, StationHostingStates.OnAir) };

        private LoginResponse Session(bool remember) => new(Issue(), DateTime.UtcNow.AddHours(12), User(), Stations, Contract, "test", null,
            HasSessions && remember && !RememberRefused ? Renewal : null, HasSessions ? Due : null, HasSessions && Due is not null ? 120 : null);

        private static AirLockDto Held => new(1, LockHolderKind.Client, "poste", "Studio", DateTime.UtcNow.AddMinutes(1), false);

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            if (Unreachable) throw new HttpRequestException("Aucune connexion n'a pu être établie (serveur simulé injoignable)");
            string path = request.RequestUri!.AbsolutePath;
            Log.Enqueue(path);
            string? bearer = request.Headers.Authorization?.Parameter;
            string body = request.Content is null ? "" : await request.Content.ReadAsStringAsync(ct);
            switch (path)
            {
                case "/api/health": return Json(HttpStatusCode.OK, new ServerHealthDto("Ok", 60, "RADIO", "OnAir"));
                case "/api/version": return Json(HttpStatusCode.OK, new ServerInfoDto("test", Contract, DateTime.UtcNow, new[] { "RADIO" }));
                case "/api/auth/login":
                {
                    var req = JsonSerializer.Deserialize<LoginRequest>(body, ApiClient.Json)!;
                    if (req.Password != "secret") return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("identifiants refusés"));
                    return SecondFactor is { } next ? Json(HttpStatusCode.Forbidden, new ApiErrorDto("code requis", null, Contract, next, "jeton-court")) : Json(HttpStatusCode.OK, Session(req.Remember == true));
                }
                case "/api/auth/totp/verify":
                {
                    var req = JsonSerializer.Deserialize<TotpVerifyRequest>(body, ApiClient.Json)!;
                    return req.Code == GoodCode ? Json(HttpStatusCode.OK, Session(req.Remember == true)) : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                }
                case "/api/auth/resume" when HasSessions:
                {
                    var req = JsonSerializer.Deserialize<SessionResumeRequest>(body, ApiClient.Json)!;
                    Resumes.Enqueue(req.Code);
                    if (Ended || req.RenewalToken != Renewal) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("session terminée", "session terminée : reconnectez-vous", null, ApiErrorCodes.SessionEnded));
                    if (ResumeNeedsCode && req.Code is null) return Json(HttpStatusCode.Forbidden, new ApiErrorDto("code requis", TotpGuide.ReverifyRefused, Contract, ApiErrorCodes.TotpSessionRequired));
                    if (ResumeNeedsCode && req.Code != GoodCode) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                    ResumeNeedsCode = false;
                    return Json(HttpStatusCode.OK, Session(remember: false));
                }
                case "/api/auth/logout" when HasSessions:
                    Logouts.Enqueue((bearer, body));
                    Ended = true;
                    return new HttpResponseMessage(HttpStatusCode.NoContent);
                case "/api/auth/totp/session" when HasSessions:
                {
                    if (bearer is null) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("non authentifié"));
                    var req = JsonSerializer.Deserialize<TotpSessionRequest>(body, ApiClient.Json)!;
                    if (req.Code != GoodCode) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("code refusé", null, null, ApiErrorCodes.TotpInvalid));
                    CodeDue = false;
                    Due = DueAfterCode ?? DateTime.UtcNow.AddHours(2);
                    return Json(HttpStatusCode.OK, Session(remember: false));
                }
                case "/api/auth/refresh": return Json(HttpStatusCode.OK, Session(remember: false));
            }
            if (bearer is null) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("non authentifié", "jeton absent, invalide ou expiré"));
            if (path == "/api/auth/me") return Json(HttpStatusCode.OK, new { user = User(), stations = Stations });
            if (path == "/api/stations") return CodeDue ? Json(HttpStatusCode.Forbidden, new ApiErrorDto("code requis", TotpGuide.ReverifyRefused, null, ApiErrorCodes.TotpSessionRequired)) : Json(HttpStatusCode.OK, Stations);
            if (path.EndsWith("/state", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new StationStateDto(1, "RADIO", DateTime.UtcNow, AirLockDto.Free(1), 2, false, Array.Empty<PlaylistEntryDto>(), null, 0, 0, 0, Array.Empty<string>()));
            if (path.EndsWith("/heartbeat", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new HeartbeatResponse(true, DateTime.UtcNow, Held, true, null));
            if (path.EndsWith("/control/request", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new LockResult(true, Held, Guid.NewGuid(), null));
            if (path.EndsWith("/control/release", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, true);
            if (path.EndsWith("/encoders/status", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, Array.Empty<EncoderStatusDto>());
            if (path.EndsWith("/health", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, new HealthReportDto(HealthStatus.Ok, DateTime.UtcNow, Array.Empty<HealthCheckDto>(), TimeSpan.FromMinutes(1)));
            if (path.EndsWith("/asrun", StringComparison.Ordinal)) return Json(HttpStatusCode.OK, 0);
            return Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu", path));
        }

        private static HttpResponseMessage Json(HttpStatusCode code, object body)
            => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, body.GetType(), ApiClient.Json), Encoding.UTF8, "application/json") };
    }

    /// <summary>Un poste relie au serveur simule (meme assemblage que la racine de composition), dans un dossier donne : le meme dossier deux fois, c'est le poste qui redemarre.</summary>
    private sealed class Rig : IAsyncDisposable
    {
        private readonly AudioHost _audio;
        private readonly ManualUiClock _clock = new();
        private DateTime _now = DateTime.Now;
        private readonly bool _studioLocal;
        private readonly List<ApiClient> _clients = new();

        public string Dir { get; }
        public FakeServer Server { get; }
        public ClientConfig Config { get; }
        public ConnectViewModel Connect { get; }
        public RootViewModel Root { get; }
        public MainWindow Window { get; }
        public ToastService Toasts { get; }
        public DialogHostViewModel Dialogs { get; } = new();
        /// <summary>Heure UTC vue par la coquille (echeance du code) : le banc l'avance a la main.</summary>
        public DateTime UtcNow { get; set; } = DateTime.UtcNow;

        public Rig(double width, double height, string? dir = null, FakeServer? server = null, bool studioLocal = false)
        {
            _studioLocal = studioLocal;
            Dir = dir ?? Path.Combine(Path.GetTempPath(), "radio-session-tests", Guid.NewGuid().ToString("N"));
            Server = server ?? new FakeServer();
            ClientVersion.Use(typeof(App).Assembly);
            Directory.CreateDirectory(Dir);
            Config = ClientConfig.Load(Path.Combine(Dir, "client.json"));
            Config.ClientName = "STUDIO-1";
            if (!Config.HasServer) Config.ServerUrl = "https://serveur.exemple:8443";
            _audio = new AudioHost(Config, _ => { }, softwareOnly: true, dataDir: Dir);
            Toasts = new ToastService(_clock);
            Connect = new ConnectViewModel(Config, u => Client(u));
            var files = new DemoPost.RecordingFilePicker();
            var dialogService = new AvaloniaDialogService(Dialogs, files);
            var launcher = new StationLauncher(Config, _audio, _clock, new AvaloniaUiDispatcher(), dialogService, Dir, _ => { });
            RootViewModel root = null!;
            root = new RootViewModel(Connect, () => throw new InvalidOperationException("pas de démonstration ici"), r =>
            {
                var sessionClock = new SessionUiClock(_clock);
                var session = launcher.OpenLive(r, sessionClock);
                session.Own(sessionClock);
                return Task.FromResult(new ShellViewModel(session, sessionClock, Toasts, Dialogs, new DemoPost.RecordingBrowser(), null, new ShellOptions(dialogService, files, new DemoPost.RecordingClipboard(), Dir)
                {
                    Folders = new DemoPost.RecordingFolders(),
                    Config = Config,
                    Devices = new DemoPost.FakeDevices(),
                    SystemReducesMotion = () => true,
                    ApplyMotion = _ => { },
                    UtcNow = () => UtcNow,
                    Antenna = new AntennaSwitchOptions(Connect.Stations, root.SwitchAsync, root.LogoutAsync),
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

        public ApiClient LiveClient => _clients.Last();
        public ShellViewModel Shell => Root.Shell ?? throw new Xunit.Sdk.XunitException("aucune coquille ouverte");
        public string VaultPath => Path.Combine(Dir, SessionVault.FileName);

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

        /// <summary>
        /// Le poste vient de s'ouvrir : la reprise « Rester connecté » est celle que l'ecran de connexion lance de lui-meme a son premier affichage, comme au vrai lancement (le
        /// banc l'appelait a la main, et rien ne l'appelait dans le poste). Le banc n'appelle jamais TryResumeAsync : il attend que l'ecran en soit a <paramref name="done"/>, sans travail en cours.
        /// </summary>
        public void Started(Func<bool> done, string what) => Until(() => done() && !Connect.IsBusy, what);

        /// <summary>Ecran de connexion : compte, mot de passe, case, code.</summary>
        public void SignIn(bool staySignedIn)
        {
            Connect.Username = "julie";
            Connect.Password = "secret";
            Connect.StaySignedIn = staySignedIn;
            Finish(Connect.LoginCommand.ExecuteAsync(null), "connexion");
            if (Connect.Step == ConnectStep.Code)
            {
                Connect.TotpCode = GoodCode;
                Finish(Connect.SubmitCodeCommand.ExecuteAsync(null), "code");
            }
            Connect.IsAuthenticated.Should().BeTrue(Connect.Status);
        }

        /// <summary>Puis l'antenne : la coquille s'ouvre.</summary>
        public void OpenAir()
        {
            Connect.SelectedStation = Connect.Stations.Single(s => s.Code == "RADIO");
            Connect.StudioLocal = _studioLocal;
            Connect.ConnectCommand.Execute(null);
            Until(() => Root.Shell is not null, "ouverture de l'antenne");
            Tick(5);
        }

        public T Find<T>(string name) where T : Control
            => Window.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.Name == name) ?? throw new Xunit.Sdk.XunitException($"{name} introuvable");

        public bool Shows(string name) => Window.GetVisualDescendants().OfType<Control>().Any(c => c.Name == name && c.IsEffectivelyVisible && c.Bounds is { Width: > 0, Height: > 0 });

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

        /// <summary>Ferme la fenetre sans effacer le dossier : le poste « redemarre » sur le meme dossier.</summary>
        public async ValueTask StopAsync()
        {
            Window.GuardUnsavedOnClose = false;
            Window.Close();
            if (Root.Shell is { } shell) await shell.Session.DisposeAsync();
            _audio.Dispose();
        }

        public async ValueTask DisposeAsync()
        {
            await StopAsync();
            try { Directory.Delete(Dir, recursive: true); } catch (Exception) { }
        }
    }

    private static string Ascii(byte[] bytes) => Encoding.ASCII.GetString(bytes);

    // ------------------------------------------------------------------ rester connecte

    [AvaloniaFact]
    public async Task Stay_signed_in_keeps_the_renewal_token_protected_and_the_next_start_opens_without_the_password()
    {
        string dir;
        var server = new FakeServer();
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.Connect.StaySignedIn.Should().BeFalse("décochée à la première connexion");
            first.SignIn(staySignedIn: true);
            File.Exists(first.VaultPath).Should().BeTrue("la session est gardée à côté de client.json");
            byte[] sealedBytes = await File.ReadAllBytesAsync(first.VaultPath);
            if (OperatingSystem.IsWindows())
            {
                Ascii(sealedBytes).Should().NotContain(Renewal).And.NotContain("julie", "chiffré pour le compte Windows (DPAPI)");
                new SessionVault(first.VaultPath).Load()!.RenewalToken.Should().Be(Renewal);
            }
            else File.GetUnixFileMode(first.VaultPath).Should().Be(UnixFileMode.UserRead | UnixFileMode.UserWrite);
            string json = await File.ReadAllTextAsync(Path.Combine(first.Dir, "client.json"));
            json.Should().NotContain(Renewal).And.NotContain("sessionToken", "plus aucun jeton en clair dans client.json");
            json.Should().Contain("\"staySignedIn\": true", "la case reprend ce choix");
            await first.StopAsync();
        }

        // Le poste redemarre : la session reprend d'elle-meme, sans mot de passe ni code (dans les 2 heures).
        await using var second = new Rig(1600, 900, dir, server);
        second.Connect.StaySignedIn.Should().BeTrue();
        second.Started(() => second.Connect.IsAuthenticated, "reprise au démarrage");
        second.Connect.Status.Should().Contain("Session reprise sans mot de passe");
        server.Resumes.Should().ContainSingle().Which.Should().BeNull("aucun code demandé");
        server.Count("/api/auth/login").Should().Be(1, "le mot de passe n'a servi qu'une fois");
        second.Connect.Password.Should().BeEmpty();
        File.Exists(second.VaultPath).Should().BeTrue("le même jeton reste gardé");
    }

    /// <summary>
    /// « Souvenir connexion » : la case cochée, le poste relancé redemandait le mot de passe et le code. Rien d'autre que l'ouverture de la fenêtre, comme au lancement : l'écran
    /// passe de lui-même au choix de l'antenne, sans champ de mot de passe ; l'antenne s'ouvre ensuite sur la session reprise, une seule reprise en tout.
    /// </summary>
    [AvaloniaFact]
    public async Task Issue_2_the_relaunched_post_resumes_by_itself_and_never_shows_the_password()
    {
        var server = new FakeServer();
        string dir;
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: true);
            await first.StopAsync();
        }
        await using var second = new Rig(1600, 900, dir, server);
        second.Started(() => second.Connect.IsAuthenticated, "reprise au démarrage, sans geste");
        second.Tick(5);
        second.Shows("PasswordBox").Should().BeFalse("ni mot de passe");
        second.Shows("CodeBox").Should().BeFalse("ni code dans les 2 heures");
        second.Shows("StationList").Should().BeTrue("directement le choix de l'antenne");
        second.Connect.SelectedStation!.Code.Should().Be("RADIO", "la dernière antenne ouverte sur ce poste");
        second.Shot("reprise-demarrage-1600x900");
        second.OpenAir();
        second.Shell.Session.StationCode.Should().Be("RADIO");
        server.Resumes.Should().ContainSingle("une seule reprise, au lancement");
        server.Count("/api/auth/login").Should().Be(1);
    }

    [AvaloniaFact]
    public async Task Unchecked_keeps_nothing_and_the_next_start_asks_for_the_password()
    {
        var server = new FakeServer();
        string dir;
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: false);
            File.Exists(first.VaultPath).Should().BeFalse();
            (await File.ReadAllTextAsync(Path.Combine(first.Dir, "client.json"))).Should().NotContain("sessionToken");
            await first.StopAsync();
        }
        await using var second = new Rig(1600, 900, dir, server);
        second.Tick(10);
        second.Connect.IsAuthenticated.Should().BeFalse();
        second.Connect.IsBusy.Should().BeFalse("rien à reprendre");
        server.Resumes.Should().BeEmpty();
        second.Shows("PasswordBox").Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task A_server_that_refuses_remember_me_says_so_and_nothing_is_kept()
    {
        await using var rig = new Rig(1600, 900, server: new FakeServer { RememberRefused = true });
        rig.SignIn(staySignedIn: true);
        rig.Connect.Status.Should().Contain("ne permet pas de rester connecté");
        File.Exists(rig.VaultPath).Should().BeFalse();
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task A_code_due_at_start_asks_for_the_code_never_for_the_password(int width, int height)
    {
        var server = new FakeServer();
        string dir;
        var first = new Rig(width, height, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: true);
            await first.StopAsync();
        }
        server.ResumeNeedsCode = true;
        await using var second = new Rig(width, height, dir, server);
        second.Started(() => second.Connect.Step == ConnectStep.SessionCode, "reprise au démarrage, code dû");
        second.Connect.Heading.Should().Be(TotpGuide.ReverifyTitle);
        second.Tick(5);
        second.Shows("CodeBox").Should().BeTrue();
        second.Shows("PasswordBox").Should().BeFalse("jamais le mot de passe");
        second.Find<TextBox>("CodeBox").IsFocused.Should().BeTrue("le curseur dans le seul champ à remplir");
        second.Find<Button>("CancelCodeButton").Content.Should().Be("Changer de compte");
        second.Shot($"reprise-code-{width}x{height}");

        second.Connect.TotpCode = "000000";
        second.Finish(second.Connect.SubmitCodeCommand.ExecuteAsync(null), "mauvais code");
        second.Connect.ShowCodeError.Should().BeTrue();
        second.Connect.Status.Should().Be(TotpGuide.CodeInvalid);
        second.Connect.TotpCode = GoodCode;
        second.Finish(second.Connect.SubmitCodeCommand.ExecuteAsync(null), "code");
        second.Connect.IsAuthenticated.Should().BeTrue(second.Connect.Status);
        server.Resumes.Should().Equal(null, "000000", GoodCode);
    }

    [AvaloniaFact]
    public async Task A_session_ended_on_the_server_is_forgotten_and_the_password_is_asked()
    {
        var server = new FakeServer();
        string dir;
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: true);
            await first.StopAsync();
        }
        server.Ended = true;
        await using var second = new Rig(1600, 900, dir, server);
        second.Started(() => !server.Resumes.IsEmpty, "reprise au démarrage, jeton refusé");
        second.Connect.IsAuthenticated.Should().BeFalse();
        second.Connect.Status.Should().Contain("Session terminée");
        second.Connect.Username.Should().Be("julie");
        File.Exists(second.VaultPath).Should().BeFalse("une session terminée est oubliée");
        second.Tick(5);
        second.Shows("PasswordBox").Should().BeTrue("retour normal au mot de passe");
        second.Shows("CodeBox").Should().BeFalse();
    }

    /// <summary>
    /// Poste lance avant le reseau ou le VPN : la reprise echoue sans rien oublier. L'ecran dit que le serveur ne repond pas (sous son adresse), le mot de passe reste possible, et le
    /// demarrage suivant, serveur revenu, reprend la session gardee sans mot de passe.
    /// </summary>
    [AvaloniaFact]
    public async Task A_server_unreachable_at_start_says_so_and_keeps_the_session_for_the_next_start()
    {
        var server = new FakeServer();
        string dir;
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: true);
            await first.StopAsync();
        }
        server.Unreachable = true;
        var second = new Rig(1600, 900, dir, server);
        {
            second.Started(() => second.Connect.HasError, "reprise au démarrage, serveur injoignable");
            second.Connect.IsAuthenticated.Should().BeFalse();
            second.Connect.ShowServerError.Should().BeTrue(second.Connect.Status);
            second.Connect.Status.Should().StartWith("Serveur injoignable");
            File.Exists(second.VaultPath).Should().BeTrue("un serveur injoignable ne termine pas la session : elle reste gardée");
            second.Connect.Username.Should().Be("julie");
            second.Tick(5);
            second.Shows("PasswordBox").Should().BeTrue("le mot de passe reste possible");
            await second.StopAsync();
        }
        server.Unreachable = false;
        await using var third = new Rig(1600, 900, dir, server);
        third.Started(() => third.Connect.IsAuthenticated, "reprise au démarrage suivant");
        server.Resumes.Should().ContainSingle("la reprise précédente n'a jamais atteint le serveur");
        server.Count("/api/auth/login").Should().Be(1, "jamais le mot de passe");
    }

    [AvaloniaFact]
    public async Task Against_an_older_server_only_the_bearer_is_kept_protected_and_follows_its_renewals()
    {
        var server = new FakeServer { Contract = "1.22", SecondFactor = null };
        string dir;
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: true);
            first.Connect.Status.Should().Contain("plus ancien");
            var kept = new SessionVault(first.VaultPath).Load()!;
            kept.RenewalToken.Should().BeNull();
            kept.BearerToken.Should().Be(server.LastIssued);
            // Un renouvellement : le coffre suit le jeton neuf.
            first.Finish(first.LiveClient.RefreshAsync(), "renouvellement");
            first.Config.RememberSessionToken(server.LastIssued);
            new SessionVault(first.VaultPath).Load()!.BearerToken.Should().Be(server.LastIssued);
            await first.StopAsync();
        }
        await using var second = new Rig(1600, 900, dir, server);
        second.Started(() => second.Connect.IsAuthenticated, "reprise au démarrage, serveur plus ancien");
        server.Count("/api/auth/me").Should().BeGreaterThan(0, "reprise par le jeton porteur, comme avant");
        server.Resumes.Should().BeEmpty("ce serveur ne connaît pas la reprise");
    }

    [AvaloniaFact]
    public async Task A_token_left_in_clear_by_an_older_post_moves_into_the_vault_and_leaves_client_json()
    {
        var server = new FakeServer { Contract = "1.22", SecondFactor = null };
        string dir = Path.Combine(Path.GetTempPath(), "radio-session-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        string legacyToken;
        {
            // Ce qu'un poste 0.4 ecrivait : le jeton en clair.
            using var api = new ApiClient(new Uri("https://serveur.exemple:8443"), handler: server);
            legacyToken = (await api.LoginAsync("julie", "secret", "STUDIO-1")).Token;
            await File.WriteAllTextAsync(Path.Combine(dir, "client.json"),
                $"{{\"configVersion\":2,\"serverUrl\":\"https://serveur.exemple:8443\",\"lastUser\":\"julie\",\"sessionToken\":\"{legacyToken}\",\"airMode\":\"Remote\"}}");
        }
        await using var rig = new Rig(1600, 900, dir, server);
        rig.Started(() => rig.Connect.IsAuthenticated, "reprise au démarrage, jeton d'un ancien poste");
        rig.Connect.StaySignedIn.Should().BeTrue("il la gardait déjà");
        (await File.ReadAllTextAsync(Path.Combine(dir, "client.json"))).Should().NotContain(legacyToken).And.NotContain("sessionToken");
        new SessionVault(rig.VaultPath).Load()!.BearerToken.Should().Be(legacyToken);
    }

    // ------------------------------------------------------------------ code redemande, antenne ouverte

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task When_the_code_is_due_the_panel_asks_for_it_beside_the_air_and_the_code_brings_everything_back(int width, int height)
    {
        await using var rig = new Rig(width, height);
        rig.SignIn(staySignedIn: true);
        rig.OpenAir();
        var due = rig.LiveClient.SecondFactorDueUtc!.Value;
        rig.UtcNow = due.AddMinutes(-3);
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeFalse();
        rig.Toasts.Items.Should().Contain(t => t.Message.Contains("Code de votre téléphone dans quelques minutes"), "prévenu cinq minutes avant");
        rig.Shell.IsReconnecting.Should().BeFalse();

        rig.UtcNow = due.AddSeconds(1);
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeTrue();
        rig.Shell.ShowCodeDueBanner.Should().BeTrue();
        rig.Shell.Reconnection.Should().NotBeNull("le volet s'ouvre de lui-même à l'échéance");
        rig.Shell.Reconnection!.Step.Should().Be(ConnectStep.SessionCode);
        rig.Tick(5);
        rig.Shows("CodeDueBanner").Should().BeTrue();
        rig.Shows("ReconnectPanel").Should().BeTrue();
        rig.Shows("CodeBox").Should().BeTrue();
        rig.Shows("PasswordBox").Should().BeFalse();
        rig.Shows("CancelCodeButton").Should().BeFalse("« Plus tard » suffit sur l'antenne ouverte");
        rig.Shows("SessionCodeWaiting").Should().BeTrue();
        rig.Shell.Main.IsSessionExpired.Should().BeFalse("rien n'expire");
        rig.Shot($"code-redemande-{width}x{height}");

        // « Plus tard » : le bandeau reste, il rouvre le volet.
        rig.Shell.Reconnection.CancelReconnectCommand.Execute(null);
        rig.Tick(5);
        rig.Shell.IsReconnecting.Should().BeFalse();
        rig.Shows("CodeDueBanner").Should().BeTrue();
        rig.ClickOn(rig.Find<Button>("EnterCodeButton"));
        rig.Shell.Reconnection.Should().NotBeNull();

        var screen = rig.Shell.Reconnection!;
        rig.Server.DueAfterCode = rig.UtcNow.AddHours(2);
        screen.TotpCode = GoodCode;
        rig.Finish(screen.SubmitCodeCommand.ExecuteAsync(null), "code");
        rig.Server.Count("/api/auth/totp/session").Should().Be(1);
        rig.Server.Count("/api/auth/login").Should().Be(1, "jamais le mot de passe");
        rig.Shell.IsReconnecting.Should().BeFalse();
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeFalse("l'échéance repart de deux heures");
        rig.Shows("CodeDueBanner").Should().BeFalse();
        rig.Toasts.Items.Should().Contain(t => t.Message.Contains("Code accepté"));
    }

    [AvaloniaFact]
    public async Task A_gesture_refused_for_the_code_opens_the_panel_even_before_the_announced_time()
    {
        await using var rig = new Rig(1600, 900);
        rig.SignIn(staySignedIn: false);
        rig.OpenAir();
        rig.Server.CodeDue = true;
        var call = rig.LiveClient.GetAsync<List<StationSummaryDto>>("/api/stations");
        rig.Until(() => call.IsCompleted, "le geste refusé");
        call.IsFaulted.Should().BeTrue();
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeTrue("le serveur l'a dit");
        rig.Shell.Reconnection!.Step.Should().Be(ConnectStep.SessionCode);
        rig.Shell.Main.IsSessionExpired.Should().BeFalse();
    }

    // ------------------------------------------------------------------ « Perte de la connexion »

    /// <summary>Changer d'antenne (barre de titre, palette, mode) : client neuf sur le meme jeton, donc la meme session sur le serveur.</summary>
    private static void SwitchAntenna(Rig rig)
    {
        var before = rig.LiveClient;
        var switched = rig.Root.SwitchAsync(rig.Connect.Stations.Single(s => s.Code == "RADIO"), studioLocal: false);
        rig.Until(() => switched.IsCompleted, "changement d'antenne");
        switched.Result.Should().BeNull("le changement aboutit");
        rig.LiveClient.Should().NotBeSameAs(before, "la nouvelle antenne a son propre client");
        rig.Tick(5);
    }

    [AvaloniaFact]
    public async Task After_changing_antenna_the_code_is_still_asked_at_the_due_time_and_brings_every_gesture_back()
    {
        await using var rig = new Rig(1600, 900);
        rig.SignIn(staySignedIn: true);
        rig.OpenAir();
        var due = rig.LiveClient.SecondFactorDueUtc!.Value;
        SwitchAntenna(rig);
        // Avant la correction : le client neuf, repris par GET /api/auth/me, ne savait ni le contrat ni l'echeance. Pas de volet, pas de bandeau ; passe l'echeance, le serveur
        // ne laissait que les lectures et le poste n'offrait aucun moyen de donner le code : « on ne peut plus rien faire ».
        rig.LiveClient.ServerHasSessions.Should().BeTrue("même session, même serveur 1.23");
        rig.LiveClient.SecondFactorDueUtc.Should().Be(due, "l'échéance de la session suit le changement d'antenne");
        rig.LiveClient.SecondFactorMinutes.Should().Be(120);
        rig.Shell.Session.EnterCode.Should().NotBeNull("le volet du code reste possible sur la nouvelle antenne");
        rig.Server.Count("/api/auth/refresh").Should().Be(0, "rien de plus demandé au serveur pour le savoir");

        rig.UtcNow = due.AddSeconds(1);
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeTrue();
        rig.Shell.ShowCodeDueBanner.Should().BeTrue();
        rig.Shell.Reconnection.Should().NotBeNull("le volet s'ouvre de lui-même à l'échéance, après un changement d'antenne aussi");
        rig.Shell.Reconnection!.Step.Should().Be(ConnectStep.SessionCode);
        rig.Tick(5);
        rig.Shows("CodeDueBanner").Should().BeTrue();
        rig.Shows("CodeBox").Should().BeTrue();

        var screen = rig.Shell.Reconnection!;
        rig.Server.DueAfterCode = rig.UtcNow.AddHours(2);
        screen.TotpCode = GoodCode;
        rig.Finish(screen.SubmitCodeCommand.ExecuteAsync(null), "code");
        rig.Server.Count("/api/auth/totp/session").Should().Be(1);
        rig.Server.Count("/api/auth/login").Should().Be(1, "jamais le mot de passe");
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeFalse("l'échéance repart de deux heures");
        rig.Shows("CodeDueBanner").Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task After_changing_antenna_a_gesture_refused_for_the_code_opens_the_panel_instead_of_leaving_the_post_stuck()
    {
        await using var rig = new Rig(1600, 900);
        rig.SignIn(staySignedIn: false);
        rig.OpenAir();
        SwitchAntenna(rig);
        rig.Server.CodeDue = true;
        var call = rig.LiveClient.GetAsync<List<StationSummaryDto>>("/api/stations");
        rig.Until(() => call.IsCompleted, "le geste refusé");
        call.IsFaulted.Should().BeTrue();
        rig.Tick(30);
        rig.Shell.IsCodeDue.Should().BeTrue("le serveur l'a dit");
        rig.Shell.ShowCodeDueBanner.Should().BeTrue("un refus 403 totp_session_required n'est jamais avalé");
        rig.Shell.Reconnection.Should().NotBeNull();
        rig.Shell.Reconnection!.Step.Should().Be(ConnectStep.SessionCode);
        rig.Shell.Main.IsSessionExpired.Should().BeFalse();

        rig.Shell.Reconnection!.TotpCode = GoodCode;
        rig.Finish(rig.Shell.Reconnection!.SubmitCodeCommand.ExecuteAsync(null), "code");
        var again = rig.LiveClient.GetAsync<List<StationSummaryDto>>("/api/stations");
        rig.Until(() => again.IsCompleted, "le geste refait");
        again.IsCompletedSuccessfully.Should().BeTrue("le geste se refait après le code");
    }

    [AvaloniaFact]
    public async Task A_code_accepted_gives_the_rights_back_even_when_the_websocket_missed_the_change()
    {
        await using var rig = new Rig(1600, 900);
        rig.SignIn(staySignedIn: false);
        rig.OpenAir();
        var session = rig.Shell.Session;
        var full = session.Access;
        full.Can(Perm.AntennePiloter, "RADIO").Should().BeTrue("le compte de test pilote");
        // Echeance passee : le message « access » du WebSocket a reduit la session aux lectures. Puis le socket se rouvre (mise en veille, coupure) : le serveur ne redit les droits
        // qu'a un changement vu par la connexion ouverte, le retour des droits apres le code n'arrive donc jamais par lui.
        session.UpdateAccess(full.Within(Perm.KeptWhileCodeDue));
        session.Can(Perm.AntennePiloter).Should().BeFalse();
        rig.Server.CodeDue = true;
        var refused = rig.LiveClient.GetAsync<List<StationSummaryDto>>("/api/stations");
        rig.Until(() => refused.IsCompleted, "le geste refusé");
        rig.Tick(30);
        var screen = rig.Shell.Reconnection ?? throw new Xunit.Sdk.XunitException("aucun volet du code");
        screen.TotpCode = GoodCode;
        rig.Finish(screen.SubmitCodeCommand.ExecuteAsync(null), "code");
        rig.Tick(10);
        session.Can(Perm.AntennePiloter).Should().BeTrue("le code rend à la session tous les droits du compte, sans attendre le WebSocket");
        session.Access.Fingerprint.Should().Be(full.Fingerprint);
    }

    // ------------------------------------------------------------------ se deconnecter

    [AvaloniaFact]
    public async Task Signing_out_ends_the_session_on_the_server_forgets_it_here_and_comes_back_to_the_login_screen()
    {
        await using var rig = new Rig(1600, 900);
        rig.SignIn(staySignedIn: true);
        rig.OpenAir();
        File.Exists(rig.VaultPath).Should().BeTrue();
        rig.Shows("SignOutButton").Should().BeTrue("visible dans la barre de titre");
        rig.ClickOn(rig.Find<Button>("SignOutButton"));
        var dialog = rig.Dialogs.Current ?? throw new Xunit.Sdk.XunitException("aucune confirmation");
        dialog.Request.Question.Should().Be("Se déconnecter ?");
        dialog.Request.Detail.Should().Contain("Le serveur continue l'antenne");
        rig.Shot("deconnexion-confirmation-1600x900");
        dialog.ConfirmCommand.Execute(null);
        rig.Until(() => rig.Root.Page is ConnectViewModel, "retour à l'écran de connexion");

        rig.Server.Logouts.Should().ContainSingle();
        var (bearer, body) = rig.Server.Logouts.Single();
        bearer.Should().NotBeNullOrEmpty("la session du jeton porteur");
        body.Should().Contain(Renewal, "et celle du jeton de renouvellement");
        File.Exists(rig.VaultPath).Should().BeFalse("plus rien de gardé");
        rig.Connect.IsAuthenticated.Should().BeFalse();
        rig.Connect.Password.Should().BeEmpty();
        rig.Connect.Status.Should().Contain("le serveur continue l'antenne");
        rig.Server.Count("/control/release").Should().Be(0, "en télécommande, rien à rendre");
        rig.Tick(5);
        rig.Shows("PasswordBox").Should().BeTrue();
        rig.Shot("deconnexion-ecran-1600x900");
    }

    /// <summary>
    /// « Se déconnecter » sur une session reprise au démarrage (le cas du poste « Rester connecté ») : le serveur termine aussi la session du jeton de renouvellement, le coffre est
    /// effacé, l'écran revenu ne reprend rien, et le démarrage suivant redemande le mot de passe.
    /// </summary>
    [AvaloniaFact]
    public async Task Signing_out_after_a_resume_forgets_the_kept_session_and_the_next_start_asks_for_the_password()
    {
        var server = new FakeServer();
        string dir;
        var first = new Rig(1600, 900, server: server);
        {
            dir = first.Dir;
            first.SignIn(staySignedIn: true);
            await first.StopAsync();
        }
        var second = new Rig(1600, 900, dir, server);
        {
            second.Started(() => second.Connect.IsAuthenticated, "reprise au démarrage");
            second.OpenAir();
            second.ClickOn(second.Find<Button>("SignOutButton"));
            (second.Dialogs.Current ?? throw new Xunit.Sdk.XunitException("aucune confirmation")).ConfirmCommand.Execute(null);
            second.Until(() => second.Root.Page is ConnectViewModel, "retour à l'écran de connexion");
            second.Tick(10);
            server.Logouts.Should().ContainSingle().Which.Body.Should().Contain(Renewal, "la session gardée se termine sur le serveur");
            File.Exists(second.VaultPath).Should().BeFalse("plus rien de gardé");
            server.Resumes.Should().ContainSingle("l'écran revenu ne reprend rien");
            second.Connect.IsAuthenticated.Should().BeFalse();
            second.Shows("PasswordBox").Should().BeTrue();
            await second.StopAsync();
        }
        await using var third = new Rig(1600, 900, dir, server);
        third.Tick(10);
        third.Connect.IsAuthenticated.Should().BeFalse();
        server.Resumes.Should().ContainSingle("rien à reprendre au démarrage suivant");
        third.Shows("PasswordBox").Should().BeTrue();
        third.Connect.Username.Should().Be("julie", "compte prérempli");
    }

    [AvaloniaFact]
    public async Task Signing_out_in_studio_local_gives_the_air_back_to_the_server_first()
    {
        await using var rig = new Rig(1600, 900, studioLocal: true);
        rig.SignIn(staySignedIn: false);
        rig.OpenAir();
        rig.Until(() => rig.Shell.Session.HoldsAir(), "le poste tient l'antenne");
        rig.ClickOn(rig.Find<Button>("SignOutButton"));
        var dialog = rig.Dialogs.Current ?? throw new Xunit.Sdk.XunitException("aucune confirmation");
        dialog.Request.Question.Should().Contain("Rendre l'antenne de RADIO");
        dialog.Request.Verb.Should().Be("Rendre l'antenne et se déconnecter");
        dialog.Request.Severity.Should().Be(ConfirmSeverity.Destructive);
        rig.Shot("deconnexion-studio-local-1600x900");

        // Rester connecte : rien ne bouge.
        dialog.CancelCommand.Execute(null);
        rig.Tick(5);
        rig.Root.Page.Should().BeOfType<ShellViewModel>();
        rig.Server.Count("/control/release").Should().Be(0);

        rig.ClickOn(rig.Find<Button>("SignOutButton"));
        rig.Dialogs.Current!.ConfirmCommand.Execute(null);
        rig.Until(() => rig.Root.Page is ConnectViewModel, "retour à l'écran de connexion");
        var log = rig.Server.Log.ToList();
        int release = log.FindIndex(p => p.EndsWith("/control/release", StringComparison.Ordinal));
        int logout = log.FindIndex(p => p == "/api/auth/logout");
        release.Should().BeGreaterThan(-1, "l'antenne est rendue au serveur");
        logout.Should().BeGreaterThan(release, "avant la fin de la session");
        rig.Connect.Status.Should().Contain("le serveur a repris l'antenne");
    }
}

