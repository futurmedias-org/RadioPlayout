using System.Globalization;
using System.Text.Json;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Analysis;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Core.Alerts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Secours;
using Radio.Server.Core.Security;

/// <summary>
/// <c>serve &lt;réglages JSON&gt;</c> : le vrai serveur C# sur une base déjà remplie, pour le navigateur de tests/admin_pages.rs. Écrit son port, puis obéit à
/// l'entrée standard, une ligne à la fois, chacune confirmée par « ok » : <c>clock instant</c>, <c>release</c> (le scan retenu commence), <c>stop</c>.
/// Les réglages sont ceux de <c>tests/common/site.rs</c>, qui démarre le serveur Rust avec les mêmes.
/// </summary>
internal static class PageServer
{
    public static async Task<int> RunAsync(string settings)
    {
        var o = JsonDocument.Parse(settings).RootElement;
        string? Text(string name) => o.TryGetProperty(name, out var v) ? v.GetString() : null;
        bool On(string name) => o.TryGetProperty(name, out var v) && v.GetBoolean();
        string dir = Text("dir")!;
        var options = TempDb.OptionsFor(Path.Combine(dir, "radio.db"));
        Radio.Server.Data.RadioDbContext Db() => new(options);
        DateTime? clock = Text("clock") is { } at ? Instant(at) : null;
        var gate = new TaskCompletionSource();

        OidcOptions? oidc = null;
        if (o.TryGetProperty("applications", out var applications))
        {
            var clients = applications.EnumerateArray().Select(c => new OidcClient(c.GetProperty("id").GetString()!, "https://application.test/retour", Path.Combine(dir, "oidc.secret"), null,
                c.GetProperty("label").GetString(), c.GetProperty("url").GetString())).ToArray();
            oidc = new("https://radio.test", "radio.test", clients);
        }
        HouseIcecastOptions? icecast = Text("icecast") is { } publicUrl ? new("icecast", 8000, "motdepasse-source", publicUrl) : null;
        var coverage = SecoursCoverage.Parse(Text("secours"));

        var hosts = new List<StationHost>();
        if (o.TryGetProperty("hosted", out var hosted))
            foreach (var code in hosted.EnumerateArray().Select(c => c.GetString()!))
            {
                using var db = Db();
                var station = await db.Stations.AsNoTracking().SingleAsync(s => s.Code == code);
                hosts.Add(await StationHost.StartAsync(station, new StationHostOptions
                {
                    FfmpegPath = "ffmpeg", InstanceId = "test", LoggerRoot = Path.Combine(dir, "logger"), VoiceTrackRoot = Path.Combine(dir, "vt"), StereoToolRoot = Path.Combine(dir, "stereotool"),
                    Encoders = On("encoders"), AudioLogger = On("logger"), AutoLoad = false, AutoGenerate = false, CheckFilesExist = false, HookDirectory = Path.Combine(dir, "hooks"),
                    StereoToolCommand = Text("stereoTool"), Engine = new AudioEngineOptions(PlayerRingSeconds: 1), StatusLineEvery = TimeSpan.FromHours(1), EncoderReloadEvery = TimeSpan.FromHours(1),
                }, Db));
            }
        IStationHosting hosting = o.TryGetProperty("states", out var states) ? new StatedHosting(Text("mode") ?? "all", hosts, states) : new SingleStationHosting(hosts.FirstOrDefault()?.Runtime);
        var context = new ApiContext
        {
            Db = Db, Hosting = hosting, VoiceTrackRoot = Path.Combine(dir, "vt"), ServerVersion = "test", Secrets = On("noSecrets") ? null : ServerSecretBox.FromKey(Scenario.SecretsKey),
            AlertClient = o.TryGetProperty("discord", out var discord) ? new DiscordWebhookClient(new LocalDiscord(discord.GetInt32())) : null, Icecast = icecast, SecoursCoverage = coverage, MediaRoot = Text("mediaRoot"), StereoToolUiUrl = Text("stereoToolUi"), UpdatesRoot = Text("updates"),
            Analyzer = On("analyzer") ? new AudioAnalyzer(new Radio.Audio.Decoding.FfmpegDecoderFactory("ffmpeg")) : null, BeforeScanForTests = On("holdScan") ? ct => gate.Task.WaitAsync(ct) : null,
        };
        var api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", Totp: On("totp"), Oidc: oidc,
            TotpClockForTests: clock is null ? null : () => clock.Value), context, NullLoggerFactory.Instance);
        Console.WriteLine(api.BaseAddress.Port);
        while (Console.ReadLine() is { } line && line != "stop")
        {
            if (line.StartsWith("clock ", StringComparison.Ordinal)) clock = Instant(line[6..]);
            if (line == "release") gate.TrySetResult();
            Console.WriteLine("ok");
        }
        await api.DisposeAsync();
        foreach (var host in hosts) await host.DisposeAsync();
        return 0;
    }

    /// <summary>Aucune adresse de vrai Discord n'est jamais appelée : tout part vers ce port local.</summary>
    private sealed class LocalDiscord(int port) : DelegatingHandler(DiscordWebhookClient.CreateHandler())
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            request.RequestUri = new Uri($"http://127.0.0.1:{port}{request.RequestUri!.PathAndQuery}");
            return base.SendAsync(request, ct);
        }
    }

    private static DateTime Instant(string text) => DateTime.Parse(text, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal);

    /// <summary>Plusieurs stations dont l'état est écrit d'avance ; celles à l'antenne tournent vraiment.</summary>
    private sealed class StatedHosting : IStationHosting
    {
        private readonly List<StationHost> _hosts;
        private readonly JsonElement _states;

        public StatedHosting(string mode, List<StationHost> hosts, JsonElement states) => (Mode, _hosts, _states) = (mode, hosts, states);

        public string Mode { get; }
        public int MaxStations => 8;
        public IReadOnlyList<StationRuntime> Runtimes => _hosts.Select(h => h.Runtime).ToList();
        public StationRuntime? Get(string code) => _hosts.FirstOrDefault(h => h.StationCode.Equals(code, StringComparison.OrdinalIgnoreCase))?.Runtime;

        public StationHostingStatus Describe(string code, bool isEnabled)
        {
            if (Get(code) is not null) return new(code, true, StationHostingStates.OnAir, null, Instant("2026-01-02T03:04:05Z"));
            if (!_states.TryGetProperty(code, out var s)) return new(code, false, StationHostingStates.Stopped, isEnabled ? null : "station désactivée", null);
            return new(code, false, s[0].GetString()!, s[1].GetString(), s[2].GetString() is { } since ? Instant(since) : null);
        }

        public Task ObserveAsync(IStationRuntimeObserver observer) => Task.CompletedTask;
        public void Unobserve(IStationRuntimeObserver observer) { }

        /// <summary>« en attente » reste en attente, « en erreur » démarre, le reste se refuse.</summary>
        public Task<StationHostingStatus> RetryAsync(string code, CancellationToken ct = default)
        {
            var now = Describe(code, true);
            return now.State switch
            {
                StationHostingStates.Error when now.Reason!.Contains("tenace", StringComparison.Ordinal) => Task.FromResult(now),
                StationHostingStates.Error => Task.FromResult(new StationHostingStatus(code, false, StationHostingStates.Starting, null, null)),
                StationHostingStates.Pending => Task.FromResult(now),
                _ => throw new InvalidOperationException($"station {code} : rien à réessayer"),
            };
        }

        public Task<IAsyncDisposable> SuspendAsync(string code, CancellationToken ct = default) => Task.FromResult<IAsyncDisposable>(new MemoryStream());
        public void Refresh() { }
    }
}
