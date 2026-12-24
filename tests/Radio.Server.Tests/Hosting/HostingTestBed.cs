using System.Net.WebSockets;
using System.Text;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Api.Security;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Radio.Server.Encoders.Diagnostics;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Banc des tests multi-stations (ADR-0049) : base SQLite, Icecast de diagnostic (l'Icecast « maison »), gestionnaire de stations avec de vrais
/// <see cref="StationHost"/> (moteur audio a horloge logicielle, encodeurs ffmpeg, service d'antenne), API reelle devant eux.
/// </summary>
internal sealed class HostingTestBed : IAsyncDisposable
{
    public readonly TestDatabase Database;
    public readonly string Root = Path.Combine(Path.GetTempPath(), "radio-hosting-" + Guid.NewGuid().ToString("N"));
    public readonly string? Ffmpeg = FfmpegDecoderFactory.Locate();
    public MiniIcecastServer Icecast { get; } = new();
    public StationHostManager? Manager { get; private set; }
    public ApiServer? Api { get; private set; }
    /// <summary>Code dont le demarrage echoue (station en panne simulee) ; null = toutes demarrent.</summary>
    public volatile string? FailingCode;
    public string MediaRoot => Path.Combine(Root, "media");
    /// <summary>Port de l'export Prometheus de l'API du banc (ADR-0052) ; 0 = pas d'export.</summary>
    public int MetricsPort { get; set; }
    public Radio.Server.Api.Metrics.MetricsExporterOptions? MetricsOptions { get; set; }
    /// <summary>Stations couvertes par le flux de secours (RADIO_SECOURS_STATIONS) ; null : aucune.</summary>
    public string? SecoursStations { get; set; }

    public HostingTestBed(TestDatabase database)
    {
        Database = database;
        Directory.CreateDirectory(MediaRoot);
        Icecast.Start();
    }

    public RadioDbContext Db() => Database.Db();

    public bool Available => Ffmpeg is not null;

    public StationHostOptions Options(bool multi = true) => new()
    {
        FfmpegPath = Ffmpeg!,
        InstanceId = "test",
        LoggerRoot = Path.Combine(Root, "logger"),
        VoiceTrackRoot = Path.Combine(Root, "vt"),
        StereoToolRoot = Path.Combine(Root, "stereotool"),
        HookDirectory = Path.Combine(Root, "hooks"),
        AudioLogger = false,
        AutoGenerate = false,
        CheckFilesExist = false,
        Engine = new AudioEngineOptions(PlayerRingSeconds: 1),
        EncoderRouter = new Radio.Server.Encoders.Processing.SignalRouterOptions(FirstSoundGraceMs: 100), // stations sans playlist : leur sortie n'attend pas un son qui ne vient pas
        StatusLineEvery = TimeSpan.FromHours(1),
        Icecast = new HouseIcecastOptions("127.0.0.1", Icecast.Port, "hackme", "https://flux.example.org"),
        MediaRoot = MediaRoot,
        MultiStation = multi,
    };

    public async Task SeedAsync(params string[] codes)
    {
        using var db = Db();
        await db.Database.EnsureCreatedAsync();
        foreach (var code in codes) db.Stations.Add(new Station { Code = code, Name = "Radio " + code, TimeZone = "Europe/Paris" });
        await db.SaveChangesAsync();
        var users = new UserService(Db);
        if (await users.CountAsync() == 0)
        {
            await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
            await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, null));
        }
    }

    /// <summary>Demarre le gestionnaire (stations actives demarrees) puis l'API devant lui.</summary>
    public async Task StartAsync(int maxStations = 10, string mode = "all", params string[] codes)
    {
        var options = Options();
        Manager = new StationHostManager(Db, async (row, ct) =>
            {
                if (string.Equals(row.Code, FailingCode, StringComparison.OrdinalIgnoreCase)) throw new InvalidOperationException("dossier de la station inaccessible (essai)");
                return await StationHost.StartAsync(row, options, Db, null, ct);
            },
            new StationHostingOptions { Mode = mode, Codes = codes, MaxStations = maxStations, PollInterval = TimeSpan.FromMilliseconds(300) });
        await Manager.StartAsync();
        Api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100), MetricsPort: MetricsPort, Metrics: MetricsOptions),
            new ApiContext { Db = Db, Hosting = Manager, VoiceTrackRoot = Path.Combine(Root, "vt"), ServerVersion = "test", MediaRoot = MediaRoot, Icecast = Options().Icecast, SecoursCoverage = Radio.Server.Core.Secours.SecoursCoverage.Parse(SecoursStations) });
    }

    public async Task<ApiClient> LoginAsync(string user = "admin", string password = "motdepasse1")
    {
        var c = new ApiClient(Api!.BaseAddress);
        await c.LoginAsync(user, password, "test");
        return c;
    }

    /// <summary>Attend qu'une condition devienne vraie (relecture du gestionnaire, connexion d'un encodeur…).</summary>
    public static async Task EventuallyAsync(Func<Task<bool>> condition, string because, int seconds = 20)
    {
        var deadline = DateTime.UtcNow.AddSeconds(seconds);
        while (DateTime.UtcNow < deadline)
        {
            if (await condition()) return;
            await Task.Delay(100);
        }
        (await condition()).Should().BeTrue(because);
    }

    public static Task EventuallyAsync(Func<bool> condition, string because, int seconds = 20) => EventuallyAsync(() => Task.FromResult(condition()), because, seconds);

    public async Task<StationHostingDto> HostingOfAsync(ApiClient admin, string code)
        => (await admin.GetAsync<HostingDto>("/api/hosting")).Stations.Single(s => s.Code == code);

    public async Task<ClientWebSocket> OpenSocketAsync(ApiClient client, string code)
    {
        var ws = new ClientWebSocket();
        var uri = new UriBuilder(Api!.BaseAddress) { Scheme = "ws", Path = "/ws/stations/" + code, Query = $"access_token={client.Token}&contract={ContractVersion.Full}" }.Uri;
        await ws.ConnectAsync(uri, CancellationToken.None);
        return ws;
    }

    /// <summary>Prochain message texte du WebSocket ; null quand le serveur ferme la connexion.</summary>
    public static async Task<string?> ReceiveAsync(ClientWebSocket ws, int seconds = 10)
    {
        var buffer = new byte[256 * 1024];
        using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(seconds));
        var sb = new StringBuilder();
        while (true)
        {
            var r = await ws.ReceiveAsync(buffer, cts.Token);
            if (r.MessageType == WebSocketMessageType.Close) return null;
            sb.Append(Encoding.UTF8.GetString(buffer, 0, r.Count));
            if (r.EndOfMessage) return sb.ToString();
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (Api is not null) await Api.DisposeAsync();
        if (Manager is not null) await Manager.DisposeAsync();
        Icecast.Dispose();
        try { Directory.Delete(Root, true); } catch (Exception) { }
    }
}
