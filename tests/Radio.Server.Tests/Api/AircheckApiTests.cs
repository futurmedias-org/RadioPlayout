using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Text.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Piges par l'API (Kestrel reel, station reelle, base SQLite) : liste par journee depuis une racine de logger fabriquee (heure en cours
/// comprise), telechargement avec plages HTTP, 409 sur l'heure en cours, reglages de la retention et de la qualite persistes, appliques au
/// logger et audites, roles, compatibilite avec un client anterieur, magasin du client (progression, reprise d'un fichier partiel).
/// </summary>
public sealed class AircheckApiTests : IAsyncLifetime
{
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
    private static readonly DateTime Now = new(2026, 9, 24, 8, 30, 0, DateTimeKind.Utc); // 10h30 a Paris
    private static readonly DateOnly Today = new(2026, 9, 24);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-airchecks-api-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer? _api;
    private AudioLogger? _logger;
    private AircheckCatalog? _catalog;
    private string _currentFile = "";

    public AircheckApiTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    private string Write(DateOnly day, int hour, int bytes)
    {
        var dir = Path.Combine(_root, "RADIO", day.ToString("yyyy-MM-dd"));
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, $"{hour:00}.mp3");
        File.WriteAllBytes(path, Enumerable.Range(0, bytes).Select(i => (byte)((i * 7 + hour) % 251)).ToArray());
        return path;
    }

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            _stationId = st.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));

        // Avant-hier complet sauf 03h, hier complet, aujourd'hui : 07h incomplete (serveur demarre en cours d'heure), 08h et 09h completes, 10h en cours.
        for (int h = 0; h < 24; h++) if (h != 3) Write(Today.AddDays(-2), h, 1_200_000);
        for (int h = 0; h < 24; h++) Write(Today.AddDays(-1), h, 1_200_000);
        Write(Today, 7, 300_000);
        Write(Today, 8, 1_200_000);
        Write(Today, 9, 1_300_000);
        _currentFile = Write(Today, 10, 200_000);

        if (_ffmpeg is not null)
        {
            var fmt = new AudioFormat(48000, 2);
            _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
            var bus = _audio.CreateBus("ON AIR");
            _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
            _writer = new DurableWriter(Db);
            _service = new StationPlayoutService(_stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
            await _service.StartAsync();
            _service.Engine.Stop();
            // Logger jamais demarre (pas de ffmpeg necessaire) : seule la retention est exercee ; l'heure en cours vient d'un etat fabrique.
            _logger = new AudioLogger(new AudioLoggerOptions(_root, "RADIO", RetentionDays: 30, MinFreeBytes: 0, TimeZone: Paris), "ffmpeg", new TonePcmSource(fmt), utcNow: () => Now);
            AudioLoggerStatusDto Status() => new(true, _currentFile, Now.AddMinutes(-30), 200_000, 52, 1L << 40, null);
            _catalog = new AircheckCatalog(_root, "RADIO", Paris, status: Status);
            var runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db), AudioLogger = _logger, Airchecks = _catalog, AudioLoggerStatus = Status };
            _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100)), new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" });
        }
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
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

    [SkippableFact]
    public async Task Listing_shows_existing_hours_with_flags_newest_day_first_for_hosts_only()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        var store = new ApiAircheckStore(julie, "RADIO");
        var days = await store.ListAsync(Today.AddDays(-10), Today.AddDays(1));
        days.Select(d => d.LocalDate).Should().Equal(Today, Today.AddDays(-1), Today.AddDays(-2));
        days[2].Hours.Should().HaveCount(23, "03h manque avant-hier : seules les heures qui existent sont listees");
        days[1].Hours.Should().OnlyContain(h => h.IsComplete && !h.IsRecording);
        var today = days[0];
        today.Hours.Select(h => h.Hour).Should().Equal(7, 8, 9, 10);
        today.Hours[0].IsComplete.Should().BeFalse("300 Ko : le serveur a demarre en cours d'heure");
        today.Hours[1].IsComplete.Should().BeTrue();
        today.Hours[1].FileName.Should().Be("RADIO_2026-09-24_08h.mp3");
        today.Hours[1].StartedUtc.Should().Be(new DateTime(2026, 9, 24, 6, 0, 0, DateTimeKind.Utc), "08h a Paris = 06h UTC");
        var current = today.Hours[3];
        current.IsRecording.Should().BeTrue();
        current.IsComplete.Should().BeFalse();
        current.SizeBytes.Should().Be(200_000);
        current.StartedUtc.Should().Be(Now.AddMinutes(-30), "debut reel de l'enregistrement");

        (await store.ListAsync(Today.AddDays(-1), Today.AddDays(-1))).Should().ContainSingle().Which.LocalDate.Should().Be(Today.AddDays(-1));
        // Sans bornes : le serveur prend la journee locale de la station et la retention maximale.
        var all = await julie.GetAsync<List<AircheckDayDto>>("/api/stations/RADIO/airchecks");
        all.Should().HaveCount(3);
        var actBad = () => julie.GetAsync<List<AircheckDayDto>>("/api/stations/RADIO/airchecks?from=2026-09-25&to=2026-09-20");
        (await actBad.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);

        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var actForbidden = () => new ApiAircheckStore(visiteur, "RADIO").ListAsync(Today.AddDays(-1), Today);
        (await actForbidden.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden, "les piges demandent le role animateur");
        var actSettings = () => new ApiAircheckStore(visiteur, "RADIO").GetSettingsAsync();
        (await actSettings.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);
    }

    [SkippableFact]
    public async Task Download_streams_the_file_with_ranges_names_it_refuses_the_current_hour_and_audits()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        using var http = Raw(julie);
        var yesterday = Today.AddDays(-1);
        byte[] expected = await File.ReadAllBytesAsync(Path.Combine(_root, "RADIO", yesterday.ToString("yyyy-MM-dd"), "21.mp3"));

        var full = await http.GetAsync($"/api/stations/RADIO/airchecks/{yesterday:yyyy-MM-dd}/21");
        full.StatusCode.Should().Be(HttpStatusCode.OK);
        full.Content.Headers.ContentType!.MediaType.Should().Be("audio/mpeg");
        full.Content.Headers.ContentDisposition!.FileNameStar.Should().Be("RADIO_2026-09-23_21h.mp3");
        full.Headers.AcceptRanges.Should().Contain("bytes");
        (await full.Content.ReadAsByteArrayAsync()).Should().Equal(expected);

        var req = new HttpRequestMessage(HttpMethod.Get, $"/api/stations/RADIO/airchecks/{yesterday:yyyy-MM-dd}/21");
        req.Headers.Range = new RangeHeaderValue(1000, 1999);
        var partial = await http.SendAsync(req);
        partial.StatusCode.Should().Be(HttpStatusCode.PartialContent, "une reprise ou un lecteur qui se deplace demandent une plage");
        (await partial.Content.ReadAsByteArrayAsync()).Should().Equal(expected.Skip(1000).Take(1000));

        var current = await http.GetAsync($"/api/stations/RADIO/airchecks/{Today:yyyy-MM-dd}/10");
        current.StatusCode.Should().Be(HttpStatusCode.Conflict, "l'heure en cours d'enregistrement n'est pas telechargeable");
        var err = await current.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json);
        err!.Error.Should().Contain("en cours");
        err.Detail.Should().Contain("prochaine heure ronde");
        (await http.GetAsync($"/api/stations/RADIO/airchecks/{Today.AddDays(-2):yyyy-MM-dd}/3")).StatusCode.Should().Be(HttpStatusCode.NotFound, "03h manque avant-hier");
        (await http.GetAsync($"/api/stations/RADIO/airchecks/{Today:yyyy-MM-dd}/24")).StatusCode.Should().Be(HttpStatusCode.BadRequest);
        // Une heure incomplete (serveur demarre en cours d'heure) reste telechargeable : c'est de l'antenne.
        (await http.GetAsync($"/api/stations/RADIO/airchecks/{Today:yyyy-MM-dd}/7")).StatusCode.Should().Be(HttpStatusCode.OK);

        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        using var rawVisiteur = Raw(visiteur);
        (await rawVisiteur.GetAsync($"/api/stations/RADIO/airchecks/{yesterday:yyyy-MM-dd}/21")).StatusCode.Should().Be(HttpStatusCode.Forbidden);

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit?take=100");
        var downloads = audit.Where(a => a.Action == "airchecks.download").ToList();
        downloads.Should().HaveCount(2, "le telechargement complet et l'heure incomplete ; la plage 1000-1999 (reprise) n'est pas auditee");
        downloads.Should().Contain(a => a.User == "julie" && a.Details!.Contains("RADIO_2026-09-23_21h.mp3"));
    }

    [SkippableFact]
    public async Task Settings_are_persisted_applied_to_the_logger_audited_and_guarded_by_role()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        var hostStore = new ApiAircheckStore(julie, "RADIO");
        var settings = await hostStore.GetSettingsAsync();
        settings.RetentionDays.Should().Be(30);
        settings.RootDirectory.Should().Be(Path.Combine(_root, "RADIO"));
        settings.FilesKept.Should().Be(23 + 24 + 4);
        settings.UsedBytes.Should().Be(23 * 1_200_000L + 24 * 1_200_000L + 300_000 + 1_200_000 + 1_300_000 + 200_000);
        settings.FreeBytes.Should().BeGreaterThan(0);

        var actHost = () => hostStore.SaveSettingsAsync(45);
        (await actHost.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden, "la retention est un reglage de programmateur");
        _logger!.RetentionDays.Should().Be(30, "rien n'a change");

        using var prog = await LoginAsync("prog", "motdepasse6");
        var progStore = new ApiAircheckStore(prog, "RADIO");
        foreach (int bad in new[] { 0, 366, -3 })
        {
            var actBad = () => progStore.SaveSettingsAsync(bad);
            (await actBad.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);
        }
        var saved = await progStore.SaveSettingsAsync(1);
        saved.RetentionDays.Should().Be(1);
        _logger.RetentionDays.Should().Be(1, "applique au logger sans redemarrage");
        using (var db = Db())
        {
            var row = await db.ServerSettings.SingleAsync(s => s.Key == "logger.retentionDays:RADIO");
            row.Value.Should().Be("1", "persiste : survit au redemarrage du serveur");
        }
        (await hostStore.GetSettingsAsync()).RetentionDays.Should().Be(1);
        // Effet a la purge suivante (rotation horaire) avec l'horloge figee au 24/09 : un jour de retention garde hier et aujourd'hui, avant-hier sort.
        Directory.Exists(Path.Combine(_root, "RADIO", Today.AddDays(-2).ToString("yyyy-MM-dd"))).Should().BeTrue();
        int kept = _logger.Purge();
        Directory.Exists(Path.Combine(_root, "RADIO", Today.AddDays(-2).ToString("yyyy-MM-dd"))).Should().BeFalse("plus vieux que la retention");
        Directory.Exists(Path.Combine(_root, "RADIO", Today.AddDays(-1).ToString("yyyy-MM-dd"))).Should().BeTrue();
        kept.Should().Be(24 + 4);
        (await hostStore.GetSettingsAsync()).FilesKept.Should().Be(28);

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit?take=100");
        audit.Should().Contain(a => a.Action == "airchecks.settings" && a.User == "prog" && a.Details!.Contains("30 → 1 jour") && a.Success);
        audit.Should().NotContain(a => a.Action == "airchecks.settings" && a.User == "julie");
        await progStore.SaveSettingsAsync(30);
    }

    [SkippableFact]
    public async Task Quality_is_persisted_applied_to_the_logger_without_restart_audited_validated_and_guarded_by_role()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        var hostStore = new ApiAircheckStore(julie, "RADIO");
        (await hostStore.GetSettingsAsync()).BitrateKbps.Should().Be(128, "le defaut depuis le 2026-09-24 : 64 kb/s a ete juge mediocre a l'ecoute");
        _logger!.BitrateKbps.Should().Be(128);

        var actHost = () => hostStore.SaveSettingsAsync(30, 192);
        (await actHost.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden, "la qualite est un reglage de programmateur");
        _logger.BitrateKbps.Should().Be(128, "rien n'a change");

        using var prog = await LoginAsync("prog", "motdepasse6");
        var progStore = new ApiAircheckStore(prog, "RADIO");
        foreach (int bad in new[] { 100, 0, -64, 48, 1000 })
        {
            var actBad = () => progStore.SaveSettingsAsync(30, bad);
            var refused = (await actBad.Should().ThrowAsync<ApiException>()).Which;
            refused.Status.Should().Be(HttpStatusCode.BadRequest, $"{bad} kb/s n'est pas un debit propose");
            refused.Message.Should().Contain("qualité");
        }
        _logger.BitrateKbps.Should().Be(128);
        using (var db = Db()) (await db.ServerSettings.AnyAsync(s => s.Key == "logger.bitrateKbps:RADIO")).Should().BeFalse("un refus ne persiste rien");

        var saved = await progStore.SaveSettingsAsync(30, 192);
        saved.BitrateKbps.Should().Be(192);
        saved.RetentionDays.Should().Be(30);
        _logger.BitrateKbps.Should().Be(192, "applique au logger sans redemarrage : le prochain fichier (heure ronde) sera encode a 192 kb/s");
        _logger.RetentionDays.Should().Be(30);
        using (var db = Db())
            (await db.ServerSettings.SingleAsync(s => s.Key == "logger.bitrateKbps:RADIO")).Value.Should().Be("192", "persiste : survit au redemarrage du serveur");
        (await hostStore.GetSettingsAsync()).BitrateKbps.Should().Be(192);

        // Un client anterieur n'envoie que la retention : la qualite reste telle quelle.
        using var http = Raw(prog);
        var legacy = await http.PutAsJsonAsync("/api/stations/RADIO/airchecks/settings", new { retentionDays = 45 });
        legacy.StatusCode.Should().Be(HttpStatusCode.OK);
        var afterLegacy = await legacy.Content.ReadFromJsonAsync<AircheckSettingsDto>(ApiClient.Json);
        afterLegacy!.RetentionDays.Should().Be(45);
        afterLegacy.BitrateKbps.Should().Be(192, "champ absent = qualite inchangee");
        _logger.BitrateKbps.Should().Be(192);

        (await progStore.SaveSettingsAsync(30, 128)).BitrateKbps.Should().Be(128, "les deux reglages changent dans le meme envoi");
        _logger.RetentionDays.Should().Be(30);

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = (await admin.GetAsync<List<AuditEntryDto>>("/api/audit?take=100")).Where(a => a.Action == "airchecks.settings").ToList();
        audit.Should().Contain(a => a.User == "prog" && a.Details == "qualité 128 → 192 kb/s" && a.Success, "seule la qualite a change : la retention inchangee n'encombre pas la trace");
        audit.Should().Contain(a => a.User == "prog" && a.Details == "rétention 30 → 45 jour(s)", "envoi d'un client anterieur : trace inchangee");
        audit.Should().Contain(a => a.User == "prog" && a.Details == "rétention 45 → 30 jour(s) · qualité 192 → 128 kb/s");
        audit.Should().NotContain(a => a.User == "julie");
    }

    [Fact]
    public void Settings_without_the_quality_field_read_as_the_default_and_an_update_without_it_leaves_it_alone()
    {
        // Ajout compatible du contrat : un serveur ou un client anterieur ne connait pas bitrateKbps.
        var dto = JsonSerializer.Deserialize<AircheckSettingsDto>("""{"retentionDays":30,"rootDirectory":"/piges/RADIO","usedBytes":10,"freeBytes":20,"filesKept":3}""", ApiClient.Json);
        dto!.BitrateKbps.Should().Be(128, "champ absent : la valeur par defaut du contrat");
        dto.RetentionDays.Should().Be(30);
        var update = JsonSerializer.Deserialize<AircheckSettingsUpdateDto>("""{"retentionDays":45}""", ApiClient.Json);
        update!.BitrateKbps.Should().BeNull("un client anterieur ne touche pas a la qualite");
        AircheckConventions.BitrateChoices.Should().Equal(64, 96, 128, 160, 192, 256, 320);
        AircheckConventions.IsValidBitrate(128).Should().BeTrue();
        AircheckConventions.IsValidBitrate(112).Should().BeFalse("pas de valeur libre");
        ServerSettingsStore.LoggerBitrateKey("RADIO").Should().Be("logger.bitrateKbps:RADIO");
    }

    [SkippableFact]
    public async Task Client_store_downloads_with_progress_to_a_temporary_file_and_resumes_a_partial_download()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        var store = new ApiAircheckStore(julie, "RADIO");
        var yesterday = Today.AddDays(-1);
        byte[] expected = await File.ReadAllBytesAsync(Path.Combine(_root, "RADIO", yesterday.ToString("yyyy-MM-dd"), "05.mp3"));
        string target = Path.Combine(_root, "poste", "RADIO_2026-09-23_05h.mp3");
        var progress = new List<double>();
        await store.DownloadAsync(yesterday, 5, target, new SyncProgress<double>(progress.Add));
        (await File.ReadAllBytesAsync(target)).Should().Equal(expected);
        File.Exists(target + ".part").Should().BeFalse("ecriture atomique");
        progress.Should().Contain(1d);
        progress.Should().BeInAscendingOrder();

        // Reprise : un « .part » qui contient le debut du fichier est complete par une plage, pas retelecharge.
        string resumed = Path.Combine(_root, "poste", "RADIO_2026-09-23_06h.mp3");
        byte[] six = await File.ReadAllBytesAsync(Path.Combine(_root, "RADIO", yesterday.ToString("yyyy-MM-dd"), "06.mp3"));
        Directory.CreateDirectory(Path.GetDirectoryName(resumed)!);
        await File.WriteAllBytesAsync(resumed + ".part", six.Take(700_000).ToArray());
        var resumeProgress = new List<double>();
        await store.DownloadAsync(yesterday, 6, resumed, new SyncProgress<double>(resumeProgress.Add));
        (await File.ReadAllBytesAsync(resumed)).Should().Equal(six);
        resumeProgress.First().Should().BeGreaterThan(0.5, "la part deja recue est comptee des le depart");

        // « .part » plus long que le fichier du serveur (fichier remplace) : on repart de zero.
        string stale = Path.Combine(_root, "poste", "RADIO_2026-09-23_07h.mp3");
        byte[] seven = await File.ReadAllBytesAsync(Path.Combine(_root, "RADIO", yesterday.ToString("yyyy-MM-dd"), "07.mp3"));
        await File.WriteAllBytesAsync(stale + ".part", new byte[seven.Length + 10]);
        await store.DownloadAsync(yesterday, 7, stale);
        (await File.ReadAllBytesAsync(stale)).Should().Equal(seven);

        var actCurrent = () => store.DownloadAsync(Today, 10, Path.Combine(_root, "poste", "en-cours.mp3"));
        var ex = (await actCurrent.Should().ThrowAsync<ApiException>()).Which;
        ex.Status.Should().Be(HttpStatusCode.Conflict);
        ex.Message.Should().Contain("en cours");
    }

    [SkippableFact]
    public async Task Server_without_aircheck_catalog_answers_a_clear_404()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        // Meme base, seconde API sans catalogue (--no-logger sans racine connue) : les points d'entree existent et l'expliquent.
        var runtime = new StationRuntime { Service = _service!, ActionHost = new ServerActionHost(_service!, Db) };
        await using var bare = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_root, "vt2"), ServerVersion = "test" });
        using var julie = new ApiClient(bare.BaseAddress);
        await julie.LoginAsync("julie", "motdepasse2", "test");
        var act = () => new ApiAircheckStore(julie, "RADIO").ListAsync(Today.AddDays(-1), Today);
        var ex = (await act.Should().ThrowAsync<ApiException>()).Which;
        ex.Status.Should().Be(HttpStatusCode.NotFound);
        ex.Message.Should().Contain("piges indisponibles");
    }

    /// <summary>Rapports recus dans le fil de l'appelant, dans l'ordre : <see cref="Progress{T}"/> les poste sur le pool de threads, sans ordre garanti.</summary>
    private sealed class SyncProgress<T>(Action<T> report) : IProgress<T>
    {
        public void Report(T value) => report(value);
    }
}
