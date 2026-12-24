using System.Net;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Administration web devant une station tenue par le serveur (service d'antenne, encodeurs, Stereo Tool integre sans binaire, catalogue de
/// piges) : tableau de bord avec l'etat d'antenne et la sante, licence Stereo Tool en ecriture seule (ni page, ni audit, ni journal), activation
/// et bypass persistes et audites, ouverture de l'interface relayee avec la meme session (ticket du mandataire), reglages des piges.
/// </summary>
public sealed class AdminWebStationTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-admin-station-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private StationEncoderRunner? _encoders;
    private StereoToolService? _stereoTool;
    private ApiServer? _api;

    public AdminWebStationTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "DEMO", Name = "Radio de démonstration", TimeZone = "Europe/Paris" };
            db.Stations.AddRange(st, new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
            _stationId = st.Id;
            db.Incidents.Add(new IncidentRow { StationId = st.Id, AtUtc = DateTime.UtcNow.AddMinutes(-5), Kind = "silence", Message = "Silence de 12 s à l'antenne", Source = "server" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "DEMO" }));
        if (_ffmpeg is null) return;

        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(Db);
        _service = new StationPlayoutService(_stationId, "DEMO", Db, _audio, bus, new AirLockService(Db), _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
        await _service.StartAsync();
        _service.Engine.Stop();
        _encoders = new StationEncoderRunner(_service, new EncoderProfileService(Db), _ffmpeg, bus, reloadEvery: TimeSpan.FromHours(1), routerOptions: new Radio.Server.Encoders.Processing.SignalRouterOptions(FirstSoundGraceMs: 100));
        await _encoders.StartAsync();
        // Pas de binaire stereo_tool_cmd : le traitement integre se regle et s'active, son moteur reste en secours brut.
        _stereoTool = new StereoToolService(_stationId, "DEMO", Db, _encoders.Router,
            new StereoToolServiceOptions(Path.Combine(_root, "stereotool"), DefaultCommand: Path.Combine(_root, "absent", "stereo_tool_cmd"), PollEvery: TimeSpan.FromMilliseconds(300)), _service.RaiseIncident);
        await _stereoTool.StartAsync();
        var health = new Radio.Server.Core.Health.HealthMonitor();
        health.Register("base", () => (HealthStatus.Ok, "ok"));
        health.Register("encodeurs", _encoders.Health);
        var runtime = new StationRuntime
        {
            Service = _service,
            ActionHost = new ServerActionHost(_service, Db),
            Encoders = _encoders,
            StereoTool = _stereoTool,
            Health = health,
            Airchecks = new AircheckCatalog(Path.Combine(_root, "logger"), "DEMO", TimeZoneInfo.Utc),
        };
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_stereoTool is not null) await _stereoTool.DisposeAsync();
        if (_encoders is not null) await _encoders.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<AdminBrowser> SignedInAsync(string user, string password)
    {
        var b = new AdminBrowser(_api!.BaseAddress);
        (await b.LoginAsync(user, password)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        return b;
    }

    private async Task<List<AuditRow>> AuditAsync(string prefix)
    {
        using var db = Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action.StartsWith(prefix)).OrderBy(a => a.Id).ToListAsync();
    }

    [SkippableFact]
    public async Task Dashboard_shows_the_hosted_station_state_health_and_recent_alerts()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var b = await SignedInAsync("admin", "motdepasse1");
        var html = WebUtility.HtmlDecode(await b.PageAsync("/admin"));
        html.Should().Contain("Radio de démonstration").And.Contain("À l'antenne").And.Contain("Base de données").And.Contain("Sorties");
        html.Should().Contain("Silence de 12 s à l'antenne", "alertes récentes lues en base");
        html.Should().Contain("NON TENUE PAR CE SERVEUR", "l'autre station");
        html.Should().Contain("http-equiv=\"refresh\"");
    }

    [SkippableFact]
    public async Task Stereo_tool_licence_is_write_only_in_pages_audit_and_status()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        const string key = "<WXYZ-1234-SECRET-CLE-4321>";
        using var b = await SignedInAsync("admin", "motdepasse1");
        var bad = await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=Licence", ("LicenceKey", "pas-une-cle"));
        bad.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var ok = await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=Licence", ("LicenceKey", key));
        ok.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var page = WebUtility.HtmlDecode(await b.PageAsync("/admin/stereotool?station=DEMO"));
        page.Should().NotContain("SECRET").And.NotContain(key).And.Contain("…4321").And.Contain("ENREGISTRÉE");
        page.Should().Contain("type=\"password\"").And.Contain("placeholder=\"inchangée\"");
        _stereoTool!.Status.LicenceSuffix.Should().Be("4321");
        File.ReadAllText(_stereoTool.Store.LicencePath).Should().Be(key, "stockée pour le serveur seul");
        var audit = await AuditAsync("stereotool.licence");
        audit.Should().HaveCount(2).And.OnlyContain(a => !a.Details!.Contains("SECRET") && !a.Details.Contains("pas-une-cle"));
        audit[0].Success.Should().BeFalse();
        audit[1].Details.Should().Be("licence enregistrée (se termine par …4321)");

        var clear = await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=ClearLicence");
        clear.StatusCode.Should().Be(HttpStatusCode.Redirect);
        _stereoTool.Status.LicenceRegistered.Should().BeFalse();
    }

    [SkippableFact]
    public async Task Stereo_tool_activation_and_bypass_are_persisted_audited_and_the_ui_opens_with_the_same_session()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var b = await SignedInAsync("admin", "motdepasse1");
        (await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=Enable", ("Value", "true"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        var settings = new ServerSettingsStore(Db);
        (await settings.GetAsync(ServerSettingsStore.StereoToolEnabledKey("DEMO"))).Should().Be("on");
        _stereoTool!.Status.Enabled.Should().BeTrue();
        (await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=Bypass", ("Value", "true"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await settings.GetAsync(ServerSettingsStore.StereoToolBypassKey("DEMO"))).Should().Be("on");
        _stereoTool.Status.BypassRequested.Should().BeTrue();
        (await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=Enable", ("Value", "false"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await settings.GetAsync(ServerSettingsStore.StereoToolEnabledKey("DEMO"))).Should().Be("off");
        (await AuditAsync("stereotool.enable")).Should().HaveCount(2).And.OnlyContain(a => a.Success && a.StationId == _stationId);
        (await AuditAsync("stereotool.bypass")).Should().ContainSingle(a => a.Details == "bypass activé : son brut à l'antenne");

        // Interface web : ticket a usage unique du mandataire, puis cookie limite a l'interface ; aucune nouvelle connexion demandee.
        var open = await b.PostAsync("/admin/stereotool?station=DEMO", "/admin/stereotool?station=DEMO&handler=OpenUi");
        open.StatusCode.Should().Be(HttpStatusCode.Redirect);
        string ticketUrl = open.Headers.Location!.OriginalString;
        ticketUrl.Should().StartWith("/api/stations/DEMO/ui/stereotool/?ticket=");
        var exchange = await b.GetAsync(ticketUrl);
        exchange.StatusCode.Should().Be(HttpStatusCode.Redirect);
        exchange.Headers.GetValues("Set-Cookie").Should().Contain(c => c.StartsWith("radio_st_DEMO=", StringComparison.Ordinal));
        (await b.GetAsync(ticketUrl)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "ticket à usage unique");
        (await AuditAsync("stereotool.ui")).Should().ContainSingle(a => a.User == "admin");
    }

    [SkippableFact]
    public async Task Stereo_tool_reduction_is_bounded_persisted_audited_and_applied_to_the_router_at_once()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var b = await SignedInAsync("admin", "motdepasse1");
        const string page = "/admin/stereotool?station=DEMO", post = "/admin/stereotool?station=DEMO&handler=Reduction";
        var settings = new ServerSettingsStore(Db);

        (await b.PostAsync(page, post, ("Reduction", "4,5"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await settings.GetAsync(ServerSettingsStore.StereoToolOutputGainKey("DEMO"))).Should().Be("-4.5");
        _stereoTool!.OutputGainDb.Should().Be(-4.5);
        _stereoTool.Engine.Router.ProcessedGainDb.Should().Be(-4.5, "appliquée tout de suite, sans attendre la relecture des réglages");
        var html = WebUtility.HtmlDecode(await b.PageAsync(page));
        html.Should().Contain("Niveau de sortie").And.Contain("−4,5 dB").And.Contain("value=\"4.5\"");

        (await b.PostAsync(page, post, ("Reduction", "-40"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        (await settings.GetAsync(ServerSettingsStore.StereoToolOutputGainKey("DEMO"))).Should().Be("-24.0", "signe admis, réduction bornée à 24 dB");
        (await b.PostAsync(page, post, ("Reduction", "fort"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        _stereoTool.OutputGainDb.Should().Be(-24, "une saisie illisible ne change rien");
        (await b.PostAsync(page, post, ("Reduction", "0"))).StatusCode.Should().Be(HttpStatusCode.Redirect);
        _stereoTool.Engine.Router.ProcessedGainDb.Should().Be(0);
        (await settings.GetAsync(ServerSettingsStore.StereoToolOutputGainKey("DEMO"))).Should().Be("0.0");

        (await AuditAsync("stereotool.level")).Select(a => a.Details).Should().Equal(
            "réduction du traité : 4,5 dB (avant 0 dB)", "réduction du traité : 24 dB (avant 4,5 dB)", "réduction du traité : 0 dB (avant 24 dB)");
    }

    [SkippableFact]
    public async Task Airchecks_settings_follow_the_api_rules_and_are_audited()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var b = await SignedInAsync("prog", "motdepasse6");
        var page = WebUtility.HtmlDecode(await b.PageAsync("/admin/piges"));
        page.Should().Contain("MP3").And.Contain("Rétention");
        var refused = await b.PostAsync("/admin/piges?station=DEMO", "/admin/piges?station=DEMO", ("RetentionDays", "0"), ("BitrateKbps", "128"));
        refused.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var ok = await b.PostAsync("/admin/piges?station=DEMO", "/admin/piges?station=DEMO", ("RetentionDays", "45"), ("BitrateKbps", "192"));
        ok.StatusCode.Should().Be(HttpStatusCode.Redirect);
        var settings = new ServerSettingsStore(Db);
        (await settings.GetIntAsync(ServerSettingsStore.LoggerRetentionKey("DEMO"))).Should().Be(45);
        (await settings.GetIntAsync(ServerSettingsStore.LoggerBitrateKey("DEMO"))).Should().Be(192);
        var audit = await AuditAsync("airchecks.settings");
        audit.Should().HaveCount(2);
        audit[0].Success.Should().BeFalse();
        audit[1].Details.Should().Contain("45 jour(s)").And.Contain("192 kb/s");
        audit[1].User.Should().Be("prog");
    }
}
