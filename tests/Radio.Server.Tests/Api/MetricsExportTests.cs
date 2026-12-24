using System.Diagnostics;
using System.Globalization;
using System.Net;
using System.Net.Sockets;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Api.Metrics;
using Radio.Server.Data;
using Radio.Server.Tests.Hosting;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>Format de l'exposition (ADR-0052) : echappement, regroupement par famille, valeurs ; l'analyseur des tests refuse bien ce qu'il doit.</summary>
public sealed class PrometheusExpositionTests
{
    [Fact]
    public void Label_values_escape_backslash_quote_and_newline_and_nothing_else()
    {
        var x = new PrometheusExposition();
        x.Gauge("radio_test", "aide", 1, ("encoder", "a\\b\"c\nd é è"));
        string text = x.Render();
        text.Should().Contain("radio_test{encoder=\"a\\\\b\\\"c\\nd é è\"} 1\n");
        PrometheusText.Parse(text).Value("radio_test", ("encoder", "a\\b\"c\nd é è")).Should().Be(1, "la valeur relue est celle de depart");
    }

    [Fact]
    public void A_carriage_return_never_reaches_the_output()
        => PrometheusExposition.EscapeLabelValue("a\rb").Should().Be("a b", "\\r n'a pas d'echappement valide dans ce format");

    [Fact]
    public void Help_escapes_backslash_and_newline_but_keeps_quotes()
        => PrometheusExposition.EscapeHelp("a\\b\nc\"d").Should().Be("a\\\\b\\nc\"d");

    [Fact]
    public void Samples_of_a_family_stay_together_behind_one_help_and_one_type()
    {
        var x = new PrometheusExposition();
        x.Gauge("radio_a", "aide a", 1, ("station", "A"));
        x.Gauge("radio_b", "aide b", 2, ("station", "A"));
        x.Gauge("radio_a", "aide a", 3, ("station", "B"));
        x.Gauge("radio_a", "aide a", 9, ("station", "B"));
        x.Counter("radio_c_total", "aide c", 4);
        string text = x.Render();
        text.Should().Be("# HELP radio_a aide a\n# TYPE radio_a gauge\nradio_a{station=\"A\"} 1\nradio_a{station=\"B\"} 3\n" +
                         "# HELP radio_b aide b\n# TYPE radio_b gauge\nradio_b{station=\"A\"} 2\n" +
                         "# HELP radio_c_total aide c\n# TYPE radio_c_total counter\nradio_c_total 4\n");
        PrometheusText.Parse(text).Should().HaveCount(3);
    }

    [Theory]
    [InlineData(double.NaN, "NaN")]
    [InlineData(double.PositiveInfinity, "+Inf")]
    [InlineData(double.NegativeInfinity, "-Inf")]
    [InlineData(1.5, "1.5")]
    [InlineData(-200.0, "-200")]
    public void Values_use_the_invariant_format(double value, string expected)
    {
        var previous = CultureInfo.CurrentCulture;
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("fr-FR");
        try { PrometheusExposition.Format(value).Should().Be(expected); }
        finally { CultureInfo.CurrentCulture = previous; }
    }

    [Theory]
    [InlineData("radio_a 1", "sans HELP ni TYPE")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a gauge\nradio_a 1", "pas de saut de ligne final")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a gauge\nradio_a{x=\"a\\t\"} 1\n", "echappement invalide")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a gauge\nradio_a 1\nradio_a 2\n", "serie en double")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a gauge\nradio_a 1,5\n", "virgule decimale")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a counter\nradio_a 1\n", "compteur sans _total")]
    [InlineData("# HELP radio_a_total a\n# TYPE radio_a_total gauge\nradio_a_total 1\n", "jauge en _total")]
    [InlineData("# HELP radio_a_hours a\n# TYPE radio_a_hours gauge\nradio_a_hours 1\n", "unite qui n'est pas celle de base")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a gauge\nradio_a 1\n# HELP radio_b b\n# TYPE radio_b gauge\nradio_b 1\n# HELP radio_a a\n# TYPE radio_a gauge\n", "famille en deux morceaux")]
    [InlineData("# HELP radio_a a\n# TYPE radio_a gauge\nradio_a{é=\"1\"} 1\n", "nom d'etiquette invalide")]
    public void The_test_parser_refuses_a_bad_exposition(string text, string reason)
    {
        var act = () => PrometheusText.Parse(text);
        act.Should().Throw<FormatException>(reason);
    }
}

/// <summary>
/// Port de l'export sur une API reelle sans station (ADR-0052) : ce port ne sert que /metrics, /metrics n'existe sur aucun autre, 0 n'ouvre rien, un port
/// inutilisable n'empeche pas l'API de demarrer, une base indisponible n'empeche pas de repondre.
/// </summary>
public sealed class MetricsPortTests : IAsyncDisposable
{
    private readonly TestDatabase _database = new();
    private readonly List<ApiServer> _servers = new();

    public MetricsPortTests()
    {
        using var db = _database.Db();
        db.Database.EnsureCreated();
    }

    private async Task<ApiServer> StartAsync(ApiOptions options)
    {
        var api = await ApiServer.StartAsync(options, new ApiContext { Db = _database.Db, VoiceTrackRoot = Path.GetTempPath(), ServerVersion = "test" });
        _servers.Add(api);
        return api;
    }

    internal static int FreePort()
    {
        var l = new TcpListener(IPAddress.Loopback, 0);
        l.Start();
        int port = ((IPEndPoint)l.LocalEndpoint).Port;
        l.Stop();
        return port;
    }

    public async ValueTask DisposeAsync()
    {
        foreach (var s in _servers) await s.DisposeAsync();
        _database.Dispose();
    }

    [Fact]
    public async Task Port_zero_opens_nothing_and_metrics_is_not_an_api_route()
    {
        int probe = FreePort();
        var api = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-export-assez-long", ProbePort: probe));
        api.Metrics.Should().BeNull("aucun exportateur, aucun ecouteur");
        using var main = new HttpClient { BaseAddress = api.BaseAddress };
        (await main.GetAsync("/metrics")).StatusCode.Should().Be(HttpStatusCode.NotFound);
        using var probes = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{probe}") };
        (await probes.GetAsync("/metrics")).StatusCode.Should().Be(HttpStatusCode.NotFound);
    }

    [Fact]
    public async Task The_metrics_port_serves_only_metrics_and_no_other_port_serves_it()
    {
        int port = FreePort(), probe = FreePort();
        var api = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-export-assez-long", ProbePort: probe, MetricsPort: port));
        using var http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{port}") };

        var ok = await http.GetAsync("/metrics");
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        ok.Content.Headers.ContentType!.ToString().Should().Be("text/plain; version=0.0.4; charset=utf-8");
        ok.Content.Headers.ContentEncoding.Should().BeEmpty();
        var families = PrometheusText.Parse(await ok.Content.ReadAsStringAsync());
        families.Value("radio_server_info", ("version", "test"), ("contract", ContractVersion.Full)).Should().Be(1);
        families.Should().ContainKeys("radio_server_uptime_seconds", "process_resident_memory_bytes", "process_num_threads", "process_cpu_seconds_total", "dotnet_gc_collections_total", "dotnet_total_memory_bytes");

        using (var head = new HttpRequestMessage(HttpMethod.Head, "/metrics"))
        {
            var r = await http.SendAsync(head);
            r.StatusCode.Should().Be(HttpStatusCode.OK);
            (await r.Content.ReadAsStringAsync()).Should().BeEmpty();
        }
        (await http.PostAsync("/metrics", null)).StatusCode.Should().Be(HttpStatusCode.MethodNotAllowed);
        foreach (string path in new[] { "/", "/metrics/", "/metricsx", "/api/version", "/api/health", "/healthz/live", "/healthz/ready", "/admin", "/updates/RELEASES" })
            (await http.GetAsync(path)).StatusCode.Should().Be(HttpStatusCode.NotFound, path);

        using var main = new HttpClient { BaseAddress = api.BaseAddress };
        (await main.GetAsync("/metrics")).StatusCode.Should().Be(HttpStatusCode.NotFound, "l'API n'expose jamais les metriques");
        (await main.GetAsync("/api/version")).StatusCode.Should().Be(HttpStatusCode.OK);
        using var probes = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{probe}") };
        (await probes.GetAsync("/metrics")).StatusCode.Should().Be(HttpStatusCode.NotFound);
    }

    [Fact]
    public async Task An_unusable_metrics_port_never_stops_the_api()
    {
        // Port deja pris par un autre processus.
        var taken = new TcpListener(IPAddress.Loopback, 0);
        taken.Start();
        try
        {
            var api = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-export-assez-long", MetricsPort: ((IPEndPoint)taken.LocalEndpoint).Port));
            api.Metrics.Should().BeNull();
            using var main = new HttpClient { BaseAddress = api.BaseAddress };
            (await main.GetAsync("/api/version")).StatusCode.Should().Be(HttpStatusCode.OK);
        }
        finally { taken.Stop(); }

        // Meme port que les sondes : l'export s'efface, les sondes restent.
        int shared = FreePort();
        var withProbes = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-export-assez-long", ProbePort: shared, MetricsPort: shared));
        withProbes.Metrics.Should().BeNull();
        using var probes = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{shared}") };
        (await probes.GetAsync("/healthz/live")).StatusCode.Should().Be(HttpStatusCode.OK);

        // Port hors bornes.
        var outOfRange = await StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-export-assez-long", MetricsPort: 70000));
        outOfRange.Metrics.Should().BeNull();
    }
}

/// <summary>
/// Sortie reelle de /metrics devant une station reelle (ADR-0052) : moteur a horloge logicielle, service d'antenne, encodeurs ffmpeg vers un Icecast de
/// diagnostic, base SQLite remplie de donnees reconnaissables. Le relevé est valide, complet, et ne laisse rien sortir de ce qu'il ne doit pas.
/// </summary>
public sealed class MetricsExportTests : IAsyncLifetime
{
    private const string JwtSecret = "secret-jwt-a-ne-jamais-voir-dans-les-metriques";
    private const string EncoderPassword = "mot-de-passe-du-flux-a-ne-jamais-voir";
    private const string SpecialEncoderName = "sortie \"studio\" \\ sud";
    private const string MediaTitle = "TITRE-A-NE-JAMAIS-VOIR";
    private const string MediaArtist = "ARTISTE-A-NE-JAMAIS-VOIR";
    private const string MediaPath = "/chemin/a/ne/jamais/voir/fichier.flac";
    private const string Mount = "/point-de-montage-a-ne-jamais-voir";
    private static readonly string[] AllowedLabels = { "station", "encoder", "mode", "check", "channel", "state", "kind", "generation", "version", "contract" };

    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;
    private StationHost? _host;
    private ApiServer? _api;
    private HttpClient? _http;
    private int _port;
    private volatile bool _databaseDown;
    private volatile ManualResetEventSlim? _databaseHangs;

    private RadioDbContext Db()
    {
        if (_databaseHangs is { } hang) hang.Wait();
        if (_databaseDown) throw new InvalidOperationException("base injoignable (essai) " + JwtSecret);
        return _database.Db();
    }

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        if (!_bed.Available) return;
        await _bed.SeedAsync("RADIO", "AUTRE");
        Station row;
        using (var db = _database.Db())
        {
            row = await db.Stations.AsNoTracking().SingleAsync(s => s.Code == "RADIO");
            // Un element present, un element manquant ; 48 heures generees d'avance sur la liste principale.
            db.MediaItems.Add(new MediaItem { StationId = row.Id, Title = MediaTitle, Artist = MediaArtist, FilePath = MediaPath, FilePathHash = "h1", DurationMs = 180_000, SearchText = "a", AutoCueOutMs = 180_000 });
            db.MediaItems.Add(new MediaItem { StationId = row.Id, Title = MediaTitle, Artist = MediaArtist, FilePath = MediaPath + "2", FilePathHash = "h2", DurationMs = 180_000, SearchText = "b", AutoCueOutMs = 180_000, IsMissing = true });
            var next = Radio.Server.Core.Scheduling.GridResolver.FloorHour(DateTime.UtcNow).AddHours(1);
            for (int i = 0; i < 48; i++) db.LogHours.Add(new LogHourRow { StationId = row.Id, LogListId = LogListDto.MainId, HourStartUtc = next.AddHours(i), ClockName = "Horloge" });
            // Une sortie qui ne se connectera pas, au nom a echapper, avec tout ce qui ne doit pas sortir.
            db.EncoderProfiles.Add(new EncoderProfileRow { StationId = row.Id, Name = SpecialEncoderName, Host = "127.0.0.1", Port = MetricsPortTests.FreePort(), Mount = Mount, User = "source", Password = EncoderPassword, BitrateKbps = 128, SampleRate = 48000, Channels = 2 });
            await db.SaveChangesAsync();
        }
        _host = await StationHost.StartAsync(row, _bed.Options(multi: false), _database.Db);
        _host.Service.ListenerCount = () => 7;
        // De vraies lignes de playlist, titre et chemin compris : la premiere joue, les autres restent a venir.
        string tone = Path.Combine(_bed.MediaRoot, "ton-a-ne-jamais-voir.wav");
        TestAudio.WriteWav(tone, 60, 0.5f);
        for (int i = 0; i < 3; i++)
        {
            _host.Service.Store.Playlist.Append(new PlaylistEntry
            {
                Title = MediaTitle,
                Artist = MediaArtist,
                FilePath = tone,
                DurationMs = 60_000,
                Cues = new CuePointsDto(0, 60_000, null, null, null, null, null, 0),
            });
        }
        _port = MetricsPortTests.FreePort();
        _api = await ApiServer.StartAsync(
            new ApiOptions("127.0.0.1", 0, JwtSecret, MetricsPort: _port,
                Metrics: new MetricsExporterOptions(DatabaseCache: TimeSpan.Zero, DatabaseRetry: TimeSpan.Zero, DatabaseWait: TimeSpan.FromSeconds(5), MinRenderInterval: TimeSpan.Zero)),
            new ApiContext { Db = Db, Hosting = new SingleStationHosting(_host.Runtime), SecoursCoverage = Radio.Server.Core.Secours.SecoursCoverage.Parse("RADIO"), Icecast = _bed.Options(multi: false).Icecast, VoiceTrackRoot = Path.Combine(_bed.Root, "vt"), ServerVersion = "test", MediaRoot = _bed.MediaRoot });
        _http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{_port}") };
    }

    public async Task DisposeAsync()
    {
        _databaseHangs?.Set();
        _http?.Dispose();
        if (_api is not null) await _api.DisposeAsync();
        if (_host is not null) await _host.DisposeAsync();
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    private Task<string> ScrapeAsync() => _http!.GetStringAsync("/metrics");

    private async Task<IReadOnlyDictionary<string, PrometheusText.Family>> ParseAsync() => PrometheusText.Parse(await ScrapeAsync());

    private async Task<IReadOnlyDictionary<string, PrometheusText.Family>> EventuallyAsync(Func<IReadOnlyDictionary<string, PrometheusText.Family>, bool> condition, string because)
    {
        IReadOnlyDictionary<string, PrometheusText.Family> last = await ParseAsync();
        await HostingTestBed.EventuallyAsync(async () => condition(last = await ParseAsync()), because, 30);
        return last;
    }

    /// <summary>Toutes les metriques de l'export, une fois la station a l'antenne et ses sorties lancees (sert aussi a verifier tableau de bord et alertes).</summary>
    internal static readonly string[] AllFamilies =
    {
        "radio_server_info", "radio_server_uptime_seconds", "radio_server_database_cache_age_seconds", "radio_metrics_collect_errors_total",
        "process_start_time_seconds", "process_cpu_seconds_total", "process_resident_memory_bytes", "process_num_threads",
        "dotnet_total_memory_bytes", "dotnet_threadpool_threads", "dotnet_gc_collections_total", "dotnet_gc_pause_seconds_total",
        "radio_station_hosted", "radio_station_on_air", "radio_station_studio_on_air", "radio_station_mode", "radio_station_item_remaining_seconds", "radio_station_schedule_offset_seconds",
        "radio_station_pending_items", "radio_station_listeners", "radio_station_health_status", "radio_station_health_check_status", "radio_station_silence_active", "radio_station_silence_duration_seconds",
        "radio_station_air_peak_dbfs", "radio_station_air_rms_dbfs", "radio_station_database_up", "radio_station_database_pending_writes", "radio_station_scheduled_ahead_seconds", "radio_station_media_missing_items",
        "radio_station_secours_ready",
        "radio_encoder_connected", "radio_encoder_sent_bytes_total", "radio_encoder_reconnects_total", "radio_encoder_restarts_total", "radio_encoder_dropped_blocks_total",
        "radio_processing_state", "radio_processing_output_level_db", "radio_processing_restarts_total", "radio_incidents_total",
    };

    /// <summary>Metriques du stockage S3 des piges (ADR-0057) : seulement quand l'envoi est actif, donc pas dans <see cref="AllFamilies"/> ; verifiees par AircheckRemoteListenTests.</summary>
    internal static readonly string[] AircheckS3Families =
    {
        "radio_aircheck_s3_pending_files", "radio_aircheck_s3_pending_bytes", "radio_aircheck_s3_oldest_pending_age_seconds", "radio_aircheck_s3_late", "radio_aircheck_s3_low_disk", "radio_aircheck_s3_remote_files", "radio_aircheck_s3_missing_files",
        "radio_aircheck_s3_uploaded_files_total", "radio_aircheck_s3_uploaded_bytes_total", "radio_aircheck_s3_failures_total", "radio_aircheck_s3_last_upload_timestamp_seconds", "radio_aircheck_local_free_bytes",
    };

    /// <summary>Par station couverte seulement, et elle suit l'etat de la sortie locale ; AUTRE, tenue ailleurs, n'a pas de serie.</summary>
    [SkippableFact]
    public async Task The_secours_metric_follows_the_local_output_of_a_covered_station()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        var f = await EventuallyAsync(x => x.ContainsKey("radio_station_secours_ready"), "metrique du secours");
        f["radio_station_secours_ready"].Samples.Should().ContainSingle("RADIO seule est couverte");
        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, false));
        f = await EventuallyAsync(x => x.Value("radio_station_secours_ready", ("station", "RADIO")) == 0, "sans sortie locale active : 0");
        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, true));
        await EventuallyAsync(x => x.Value("radio_station_secours_ready", ("station", "RADIO")) == 1, "de retour : 1");
    }

    [SkippableFact]
    public async Task The_real_output_is_valid_complete_and_true()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var f = await EventuallyAsync(x => x.Value("radio_station_on_air", ("station", "RADIO")) == 1 && x.Value("radio_encoder_connected", ("station", "RADIO"), ("encoder", "web")) == 1
                && x.Value("radio_station_air_peak_dbfs", ("station", "RADIO"), ("channel", "left")) > -12,
            "la station prend l'antenne, joue son titre, et sa sortie se connecte a l'Icecast de diagnostic");

        f.Keys.Should().BeEquivalentTo(AllFamilies);
        f["radio_metrics_collect_errors_total"].Samples.Single().Value.Should().Be(0);
        f.Value("radio_station_hosted", ("station", "RADIO")).Should().Be(1);
        f.Value("radio_station_secours_ready", ("station", "RADIO")).Should().Be(1, "sa sortie locale est active");
        f.Value("radio_station_studio_on_air", ("station", "RADIO")).Should().Be(0);
        f.Value("radio_station_mode", ("station", "RADIO"), ("mode", "auto")).Should().Be(1);
        f.Value("radio_station_mode", ("station", "RADIO"), ("mode", "live")).Should().Be(0);
        f.Value("radio_station_listeners", ("station", "RADIO")).Should().Be(7);
        f.Value("radio_station_pending_items", ("station", "RADIO")).Should().BeGreaterOrEqualTo(1);
        f.Value("radio_station_media_missing_items", ("station", "RADIO")).Should().Be(1);
        f.Value("radio_station_database_up", ("station", "RADIO")).Should().Be(1);
        f.Value("radio_station_scheduled_ahead_seconds", ("station", "RADIO")).Should().BeInRange(47 * 3600, 49 * 3600);
        f.Value("radio_station_health_check_status", ("station", "RADIO"), ("check", "audio")).Should().Be(0);
        f.Value("radio_station_air_peak_dbfs", ("station", "RADIO"), ("channel", "right")).Should().BeInRange(-12, 0, "un ton a -6 dBFS");
        f.Value("radio_station_air_rms_dbfs", ("station", "RADIO"), ("channel", "right")).Should().BeInRange(-15, 0);
        f.Value("radio_station_silence_active", ("station", "RADIO")).Should().Be(0);
        f.Value("radio_station_item_remaining_seconds", ("station", "RADIO")).Should().BeInRange(1, 60);
        f.Value("radio_processing_state", ("station", "RADIO"), ("state", "off")).Should().Be(1);
        f.Value("radio_processing_output_level_db", ("station", "RADIO")).Should().BeLessOrEqualTo(0);

        // La sortie vivante envoie ; celle qui ne joint rien sort a 0, son nom echappe et relu a l'identique.
        f = await EventuallyAsync(x => x.Value("radio_encoder_sent_bytes_total", ("station", "RADIO"), ("encoder", "web")) > 0, "les octets avancent");
        f.Value("radio_encoder_connected", ("station", "RADIO"), ("encoder", SpecialEncoderName)).Should().Be(0);
        (await ScrapeAsync()).Should().Contain("encoder=\"sortie \\\"studio\\\" \\\\ sud\"");

        // Une seule station ici : l'autre station de la base, tenue ailleurs, n'apparait pas.
        f["radio_station_on_air"].Samples.Should().ContainSingle().Which.Labels["station"].Should().Be("RADIO");
    }

    [SkippableFact]
    public async Task Nothing_secret_ever_comes_out()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        // Un incident dont le message porte chemin, titre et identifiant, comme les vrais.
        _host!.Service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "fichier", $"Fichier illisible : {MediaPath} ({MediaTitle})", 4242, "server"));
        await EventuallyAsync(x => x.Value("radio_encoder_connected", ("station", "RADIO"), ("encoder", "web")) == 1, "les sorties tournent");
        string text = await ScrapeAsync();

        text.Should().NotContainAny(JwtSecret, EncoderPassword, "hackme", MediaTitle, MediaArtist, MediaPath, Mount, "chemin", "4242", _bed.Root, Path.GetTempPath(), _database.ConnectionString, "motdepasse", "ton-a-ne-jamais-voir");
        text.Should().NotContain("127.0.0.1", "pas d'adresse de serveur de flux");
        foreach (var family in PrometheusText.Parse(text).Values)
        {
            foreach (var sample in family.Samples)
            {
                sample.Labels.Keys.Should().BeSubsetOf(AllowedLabels, family.Name);
                // Aucun chemin ni adresse en etiquette, et pas de valeur longue (ni titre ni message).
                foreach (var (label, value) in sample.Labels.Where(l => l.Key != "encoder"))
                {
                    value.Should().NotContainAny("/", "\\", ":", " ");
                    value.Length.Should().BeLessThan(33, $"{family.Name} {label}");
                }
            }
        }
    }

    [SkippableFact]
    public async Task Incidents_are_counted_by_kind_with_a_bounded_label()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var before = await ParseAsync();
        foreach (string kind in MetricsExporter.KnownIncidentKinds) before.Value("radio_incidents_total", ("station", "RADIO"), ("kind", kind)).Should().NotBeNull(kind);
        double baseline = before.Value("radio_incidents_total", ("station", "RADIO"), ("kind", "logger"))!.Value;

        _host!.Service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "logger", "message", null, "server"));
        _host.Service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "logger", "message", null, "server"));
        _host.Service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "Nature / avec un chemin et bien trop longue pour une etiquette", "message", null, "server"));
        for (int i = 0; i < 200; i++) _host.Service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "nature-" + i, "message", null, "server"));

        var f = await ParseAsync();
        f.Value("radio_incidents_total", ("station", "RADIO"), ("kind", "logger")).Should().Be(baseline + 2);
        f.Value("radio_incidents_total", ("station", "RADIO"), ("kind", "autre")).Should().BeGreaterOrEqualTo(1, "une nature illisible tombe dans « autre »");
        f["radio_incidents_total"].Samples.Should().HaveCountLessOrEqualTo(41, "cardinalite bornee");
    }

    [SkippableFact]
    public async Task A_database_error_does_not_prevent_the_answer_and_cached_values_stay()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var up = await EventuallyAsync(x => x.Value("radio_station_scheduled_ahead_seconds", ("station", "RADIO")) > 0, "valeurs lues en base");
        up.Value("radio_station_database_up", ("station", "RADIO")).Should().Be(1);

        _databaseDown = true;
        var down = await EventuallyAsync(x => x.Value("radio_station_database_up", ("station", "RADIO")) == 0, "la lecture ratee se voit");
        down.Value("radio_station_scheduled_ahead_seconds", ("station", "RADIO")).Should().BeInRange(47 * 3600, 49 * 3600, "dernieres valeurs connues");
        down.Value("radio_station_media_missing_items", ("station", "RADIO")).Should().Be(1);
        down.Value("radio_station_on_air", ("station", "RADIO")).Should().Be(1, "l'antenne ne depend pas de la base de l'export");
        down.Value("radio_metrics_collect_errors_total").Should().Be(0, "une base en panne n'est pas une erreur de l'export");
        (await ScrapeAsync()).Should().NotContain(JwtSecret, "le message d'erreur reste au journal");

        _databaseDown = false;
        await EventuallyAsync(x => x.Value("radio_station_database_up", ("station", "RADIO")) == 1, "retour de la base");
    }

    [SkippableFact]
    public async Task A_hung_database_never_blocks_the_scrape()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        await EventuallyAsync(x => x.Value("radio_station_scheduled_ahead_seconds", ("station", "RADIO")) > 0, "valeurs lues en base");
        var hang = new ManualResetEventSlim(false);
        _databaseHangs = hang;
        try
        {
            // La lecture bloque : le releve l'attend DatabaseWait (5 s dans ce test), une seule fois, puis plus du tout.
            var first = Stopwatch.StartNew();
            await ScrapeAsync();
            first.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(9));
            var second = Stopwatch.StartNew();
            var f = await ParseAsync();
            second.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(2), "une lecture qui traine n'est attendue qu'une fois");
            f.Value("radio_station_database_up", ("station", "RADIO")).Should().Be(0, "une lecture qui ne revient pas : base non accessible");
            f.Value("radio_station_on_air", ("station", "RADIO")).Should().Be(1);
        }
        finally
        {
            _databaseHangs = null;
            hang.Set();
        }
        await EventuallyAsync(x => x.Value("radio_station_database_up", ("station", "RADIO")) == 1, "retour de la base");
    }

    [SkippableFact]
    public async Task A_burst_of_scrapes_is_computed_at_most_once_per_interval()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var exporter = new MetricsExporter(new ApiContext { Db = _database.Db, Hosting = new SingleStationHosting(_host!.Runtime), VoiceTrackRoot = "x", ServerVersion = "test" }, Microsoft.Extensions.Logging.Abstractions.NullLogger.Instance,
            new MetricsExporterOptions(MinRenderInterval: TimeSpan.FromMinutes(1)));
        var first = await exporter.RenderAsync();
        var results = await Task.WhenAll(Enumerable.Range(0, 50).Select(_ => exporter.RenderAsync()));
        results.Should().OnlyContain(r => ReferenceEquals(r, first), "le meme releve sert tant que l'intervalle n'est pas ecoule");
    }
}

/// <summary>Plusieurs stations (ADR-0049) : une station active qui ne demarre pas sort a 0, son alerte « hors antenne » ne disparait pas avec elle.</summary>
public sealed class MetricsMultiStationTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        if (!_bed.Available) return;
        await _bed.SeedAsync("UNE", "PANNE");
        _bed.FailingCode = "PANNE";
        _bed.MetricsPort = MetricsPortTests.FreePort();
        _bed.MetricsOptions = new MetricsExporterOptions(DatabaseCache: TimeSpan.Zero, MinRenderInterval: TimeSpan.Zero);
        await _bed.StartAsync();
    }

    public async Task DisposeAsync()
    {
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    [SkippableFact]
    public async Task A_station_in_error_stays_visible_at_zero_and_each_station_has_its_series()
    {
        Skip.If(_bed.Manager is null, "ffmpeg introuvable");
        using var http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{_bed.MetricsPort}") };
        IReadOnlyDictionary<string, PrometheusText.Family> f = PrometheusText.Parse(await http.GetStringAsync("/metrics"));
        await HostingTestBed.EventuallyAsync(async () =>
        {
            f = PrometheusText.Parse(await http.GetStringAsync("/metrics"));
            return f.Value("radio_station_on_air", ("station", "UNE")) == 1 && f.Value("radio_station_hosted", ("station", "PANNE")) == 0;
        }, "UNE a l'antenne, PANNE en erreur", 30);

        f.Value("radio_station_hosted", ("station", "UNE")).Should().Be(1);
        f.Value("radio_station_on_air", ("station", "PANNE")).Should().Be(0);
        f.Value("radio_station_studio_on_air", ("station", "PANNE")).Should().Be(0);
        f.Value("radio_station_health_status", ("station", "PANNE")).Should().BeNull("aucun moteur : pas de sante a lire");

        // La station se retablit : ses series apparaissent, ses compteurs repartent.
        _bed.FailingCode = null;
        await _bed.Manager!.RetryAsync("PANNE");
        await HostingTestBed.EventuallyAsync(async () =>
        {
            f = PrometheusText.Parse(await http.GetStringAsync("/metrics"));
            return f.Value("radio_station_hosted", ("station", "PANNE")) == 1;
        }, "PANNE demarre", 30);
        f.Value("radio_incidents_total", ("station", "PANNE"), ("kind", "reprise")).Should().NotBeNull();
    }
}
