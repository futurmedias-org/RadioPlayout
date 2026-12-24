using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Security.Cryptography;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Radio.Server.Tests.Api;
using Xunit;

namespace Radio.Server.Tests.Airchecks;

/// <summary>
/// Ecoute d'une pige qui n'est plus que sur S3 (ADR-0057), par la vraie API : le poste voit la meme chose que pour un fichier local (liste, taille, seuil, plages, nom, audit) et ne parle jamais au bucket.
/// </summary>
public sealed class AircheckRemoteListenTests : IAsyncLifetime
{
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
    private readonly TestDatabase _database = new();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-s3-listen-" + Guid.NewGuid().ToString("N"));
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly ServerSecretBox _box = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));
    private readonly DateOnly _yesterday = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, Paris)).AddDays(-1);
    private FakeS3 _s3 = null!;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer? _api;
    private AircheckCatalog? _catalog;
    private AircheckArchiveService? _archive;
    private byte[] _remote = Array.Empty<byte>();
    private int _metricsPort;

    private RadioDbContext Db() => _database.Db();

    public async Task InitializeAsync()
    {
        _s3 = await FakeS3.StartAsync();
        int stationId;
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        if (_ffmpeg is null) return;

        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(Db);
        _service = new StationPlayoutService(stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
        await _service.StartAsync();
        _service.Engine.Stop();
        _catalog = new AircheckCatalog(_root, "RADIO", Paris);

        await new AircheckS3SettingsStore(Db, _box).SaveAsync(new AircheckS3Input(true, _s3.Endpoint, "", FakeS3.Bucket, "piges", FakeS3.AccessKey, FakeS3.SecretKey, true, 0, 10_000));
        _archive = new AircheckArchiveService(Db, _box, new AircheckArchiveOptions { QuietAfterWrite = TimeSpan.Zero });
        // Logger jamais demarre (comme AircheckApiTests) : seule sa retention sert.
        var logger = new AudioLogger(new AudioLoggerOptions(_root, "RADIO", RetentionDays: 30, MinFreeBytes: 0, TimeZone: Paris), "ffmpeg", new TonePcmSource(fmt));
        var runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db), Airchecks = _catalog, AudioLogger = logger };
        // Comme « run » : l'observateur relie le catalogue au service.
        await new AircheckArchiveObserver(_archive).OnStartedAsync(runtime);
        _metricsPort = Radio.Server.Tests.Api.MetricsPortTests.FreePort();
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100), MetricsPort: _metricsPort,
                Metrics: new Radio.Server.Api.Metrics.MetricsExporterOptions(MinRenderInterval: TimeSpan.Zero)),
            new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test", AircheckArchive = _archive, Secrets = _box });

        // Une heure envoyee puis effacee du disque, une heure encore locale.
        _remote = Audio(1_500_000, 21);
        string path = _catalog.PathFor(_yesterday, 21);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        await File.WriteAllBytesAsync(path, _remote);
        File.SetLastWriteTimeUtc(path, DateTime.UtcNow.AddHours(-3));
        await _archive.CycleAsync(true, false, default);
        File.Exists(path).Should().BeFalse("conservation a 0 : seule la copie reste");
    }

    private static byte[] Audio(int bytes, int seed)
    {
        var data = new byte[bytes];
        new Random(seed).NextBytes(data);
        return data;
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_archive is not null) await _archive.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        await _s3.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user = "julie", string password = "motdepasse2")
    {
        var c = new ApiClient(_api!.BaseAddress);
        await c.LoginAsync(user, password, "test");
        return c;
    }

    private HttpClient Raw(ApiClient logged)
    {
        var http = new HttpClient { BaseAddress = _api!.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", logged.Token);
        return http;
    }

    private string Url(int hour = 21) => $"/api/stations/RADIO/airchecks/{_yesterday:yyyy-MM-dd}/{hour}";

    [SkippableFact]
    public async Task The_listing_shows_a_remote_hour_like_a_local_one()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        // Une heure locale le meme jour, une heure courte seulement distante.
        string local = _catalog!.PathFor(_yesterday, 3);
        Directory.CreateDirectory(Path.GetDirectoryName(local)!);
        await File.WriteAllBytesAsync(local, Audio(1_200_000, 3));
        File.SetLastWriteTimeUtc(local, DateTime.UtcNow.AddMinutes(-1));
        _s3.Put($"piges/RADIO/{_yesterday:yyyy-MM-dd}/07.mp3", Audio(300_000, 7));
        // L'inventaire met l'index a jour : l'objet 07 n'etait pas connu.
        await _archive!.CycleAsync(true, true, default);

        using var julie = await LoginAsync();
        var days = await new ApiAircheckStore(julie, "RADIO").ListAsync(_yesterday.AddDays(-1), _yesterday);
        var hours = days.Should().ContainSingle().Which.Hours;
        hours.Select(h => h.Hour).Should().Equal(3, 7, 21);
        var remote = hours.Single(h => h.Hour == 21);
        remote.SizeBytes.Should().Be(_remote.Length, "taille exacte : le cache du poste la compare");
        remote.IsComplete.Should().BeTrue("au-dessus du seuil, comme un fichier local");
        remote.IsRecording.Should().BeFalse();
        remote.FileName.Should().Be($"RADIO_{_yesterday:yyyy-MM-dd}_21h.mp3");
        remote.StartedUtc.Should().Be(TimeZoneInfo.ConvertTimeToUtc(_yesterday.ToDateTime(new TimeOnly(21, 0)), Paris));
        hours.Single(h => h.Hour == 7).IsComplete.Should().BeFalse("300 Ko : meme seuil qu'un fichier local");
    }

    [SkippableFact]
    public async Task The_server_relays_the_stream_with_ranges_exactly_like_a_file()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync();
        using var http = Raw(julie);

        var full = await http.GetAsync(Url());
        full.StatusCode.Should().Be(HttpStatusCode.OK);
        full.Content.Headers.ContentType!.MediaType.Should().Be("audio/mpeg");
        full.Content.Headers.ContentDisposition!.FileNameStar.Should().Be($"RADIO_{_yesterday:yyyy-MM-dd}_21h.mp3");
        full.Content.Headers.ContentLength.Should().Be(_remote.Length);
        full.Headers.AcceptRanges.Should().Contain("bytes");
        (await full.Content.ReadAsByteArrayAsync()).Should().Equal(_remote);

        async Task<HttpResponseMessage> RangeAsync(RangeHeaderValue range)
        {
            var req = new HttpRequestMessage(HttpMethod.Get, Url());
            req.Headers.Range = range;
            return await http.SendAsync(req);
        }
        var middle = await RangeAsync(new RangeHeaderValue(1000, 1999));
        middle.StatusCode.Should().Be(HttpStatusCode.PartialContent);
        middle.Content.Headers.ContentRange!.ToString().Should().Be($"bytes 1000-1999/{_remote.Length}");
        (await middle.Content.ReadAsByteArrayAsync()).Should().Equal(_remote.Skip(1000).Take(1000));

        var open = await RangeAsync(new RangeHeaderValue(1_499_000, null));
        open.StatusCode.Should().Be(HttpStatusCode.PartialContent);
        (await open.Content.ReadAsByteArrayAsync()).Should().Equal(_remote.Skip(1_499_000));

        var suffix = await RangeAsync(new RangeHeaderValue(null, 500));
        suffix.StatusCode.Should().Be(HttpStatusCode.PartialContent);
        (await suffix.Content.ReadAsByteArrayAsync()).Should().Equal(_remote.Skip(_remote.Length - 500));

        (await RangeAsync(new RangeHeaderValue(_remote.Length + 10, null))).StatusCode.Should().Be(HttpStatusCode.RequestedRangeNotSatisfiable);

        foreach (var header in full.Headers.Concat(full.Content.Headers))
        {
            string text = string.Join(",", header.Value);
            text.Should().NotContain(_s3.Port.ToString(), "le bucket n'apparait pas").And.NotContain(FakeS3.Bucket).And.NotContain("X-Amz");
            header.Key.Should().NotStartWith("x-amz");
        }
    }

    [SkippableFact]
    public async Task The_real_client_store_downloads_and_resumes_from_the_server()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync();
        var store = new ApiAircheckStore(julie, "RADIO");
        string target = Path.Combine(_root, "poste", "piste.mp3");
        Directory.CreateDirectory(Path.GetDirectoryName(target)!);
        await File.WriteAllBytesAsync(target + ".part", _remote.Take(700_000).ToArray());
        await store.DownloadAsync(_yesterday, 21, target);
        (await File.ReadAllBytesAsync(target)).Should().Equal(_remote, "reprise d'un fichier partiel : une plage vers le serveur, qui la demande au bucket");
    }

    [SkippableFact]
    public async Task Listening_from_S3_is_audited_once_and_keeps_the_role_check()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync();
        using var http = Raw(julie);
        (await http.GetAsync(Url())).StatusCode.Should().Be(HttpStatusCode.OK);
        var req = new HttpRequestMessage(HttpMethod.Get, Url());
        req.Headers.Range = new RangeHeaderValue(1000, 1999);
        (await http.SendAsync(req)).StatusCode.Should().Be(HttpStatusCode.PartialContent);
        using (var db = Db())
        {
            var audit = await db.Audit.AsNoTracking().Where(a => a.Action == "airchecks.download").ToListAsync();
            audit.Should().ContainSingle("une reprise n'est pas un nouveau telechargement").Which.Details.Should().Contain($"RADIO_{_yesterday:yyyy-MM-dd}_21h.mp3");
        }
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        using var rawVisiteur = Raw(visiteur);
        (await rawVisiteur.GetAsync(Url())).StatusCode.Should().Be(HttpStatusCode.Forbidden);
    }

    [SkippableFact]
    public async Task A_service_down_answers_a_clear_error_and_a_gone_object_a_404()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync();
        using var http = Raw(julie);
        _s3.Down = true;
        var down = await http.GetAsync(Url());
        down.StatusCode.Should().Be(HttpStatusCode.ServiceUnavailable);
        var error = await down.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json);
        error!.Error.Should().Contain("injoignable");
        error.Detail.Should().NotContain(_s3.Endpoint).And.NotContain(FakeS3.Bucket).And.NotContain(FakeS3.AccessKey);
        _s3.Down = false;

        _s3.Objects.Clear();
        (await http.GetAsync(Url())).StatusCode.Should().Be(HttpStatusCode.NotFound);
        (await http.GetAsync(Url(5))).StatusCode.Should().Be(HttpStatusCode.NotFound, "heure inconnue partout");
    }

    [SkippableFact]
    public async Task A_local_file_is_preferred_and_the_bucket_is_not_asked()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        string path = _catalog!.PathFor(_yesterday, 21);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        await File.WriteAllBytesAsync(path, _remote);
        File.SetLastWriteTimeUtc(path, DateTime.UtcNow);
        int before = _s3.Requests.Count;
        using var julie = await LoginAsync();
        using var http = Raw(julie);
        (await (await http.GetAsync(Url())).Content.ReadAsByteArrayAsync()).Should().Equal(_remote);
        _s3.Requests.Count.Should().Be(before);
    }

    [SkippableFact]
    public async Task The_piges_page_of_the_administration_keeps_working_and_tells_the_state()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var browser = new Radio.Server.Tests.Admin.AdminBrowser(_api!.BaseAddress);
        (await browser.LoginAsync("admin", "motdepasse1")).StatusCode.Should().Be(HttpStatusCode.Redirect);
        string page = WebUtility.HtmlDecode(await browser.PageAsync("/admin/piges?station=RADIO"));
        page.Should().Contain("Stockage S3").And.Contain("ACTIF").And.Contain("1 heure(s) sur S3").And.Contain("Rétention");
        page.Should().NotContain(FakeS3.Bucket).And.NotContain(FakeS3.AccessKey).And.NotContain(_s3.Endpoint);
    }

    [SkippableFact]
    public async Task An_empty_hour_is_listed_incomplete_and_answers_empty()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        string path = _catalog!.PathFor(_yesterday, 2);
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        await File.WriteAllBytesAsync(path, Array.Empty<byte>());
        File.SetLastWriteTimeUtc(path, DateTime.UtcNow.AddHours(-3));
        await _archive!.CycleAsync(true, false, default);
        File.Exists(path).Should().BeFalse("une heure vide se copie et s'efface comme une autre");
        _s3.Objects[$"piges/RADIO/{_yesterday:yyyy-MM-dd}/02.mp3"].Data.Should().BeEmpty();

        using var julie = await LoginAsync();
        using var http = Raw(julie);
        var r = await http.GetAsync(Url(2));
        r.StatusCode.Should().Be(HttpStatusCode.OK);
        (await r.Content.ReadAsByteArrayAsync()).Should().BeEmpty();
        _catalog.Find(_yesterday, 2)!.IsComplete.Should().BeFalse();
    }

    [SkippableFact]
    public async Task The_export_says_how_the_upload_goes_with_nothing_sensitive()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var http = new HttpClient { BaseAddress = new Uri($"http://127.0.0.1:{_metricsPort}") };
        string text = await http.GetStringAsync("/metrics");
        var f = Radio.Server.Tests.Api.PrometheusText.Parse(text);
        f.Keys.Should().Contain(Radio.Server.Tests.Api.MetricsExportTests.AircheckS3Families, "toutes les séries du stockage S3 sont là quand l'envoi est actif");
        f.Value("radio_aircheck_s3_uploaded_files_total", ("station", "RADIO")).Should().Be(1);
        f.Value("radio_aircheck_s3_uploaded_bytes_total", ("station", "RADIO")).Should().Be(_remote.Length);
        f.Value("radio_aircheck_s3_late", ("station", "RADIO")).Should().Be(0);
        f.Value("radio_aircheck_s3_pending_files", ("station", "RADIO")).Should().Be(0);
        f.Value("radio_aircheck_s3_remote_files", ("station", "RADIO")).Should().Be(1);
        foreach (string family in Radio.Server.Tests.Api.MetricsExportTests.AircheckS3Families)
            f[family].Samples.Should().OnlyContain(s => s.Labels.Count == 1 && s.Labels["station"] == "RADIO", "aucune étiquette sensible");
        text.Should().NotContainAny(FakeS3.Bucket, FakeS3.AccessKey, FakeS3.SecretKey, _s3.Endpoint, "piges/");

        // Désactivé : les séries disparaissent, comme le stockage.
        await new AircheckS3SettingsStore(Db, _box).SaveAsync(new AircheckS3Input(false, _s3.Endpoint, "", FakeS3.Bucket, "piges", FakeS3.AccessKey, null, true, 0, 10_000));
        _archive!.Refresh();
        await _archive.CycleAsync(true, false, default);
        Radio.Server.Tests.Api.PrometheusText.Parse(await http.GetStringAsync("/metrics")).Keys.Should().NotContain("radio_aircheck_s3_late");
    }

    [SkippableFact]
    public async Task A_second_api_without_the_service_only_knows_local_files()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var catalog = new AircheckCatalog(_root, "RADIO", Paris);
        var runtime = new StationRuntime { Service = _service!, ActionHost = new ServerActionHost(_service!, Db), Airchecks = catalog };
        await using var bare = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_root, "vt2"), ServerVersion = "test" });
        using var julie = new ApiClient(bare.BaseAddress);
        await julie.LoginAsync("julie", "motdepasse2", "test");
        (await new ApiAircheckStore(julie, "RADIO").ListAsync(_yesterday, _yesterday)).Should().BeEmpty();
    }
}
