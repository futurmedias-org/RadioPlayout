using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using FluentAssertions;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Hosting.Server;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Microsoft.AspNetCore.Http;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Diagnostics;
using Radio.Tests.Encoders;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Stereo Tool integre et sorties de diffusion par l'API (ADR-0041, contrat 1.7), Kestrel reel, station reelle, base SQLite : roles (etat pour
/// tous, commandes pour l'administrateur), bypass persiste et audite, licence en ecriture seule (jamais dans une reponse, l'audit ou un
/// fichier lisible), presets verifies avec historique et telechargement, ticket a usage unique echange contre un cookie HttpOnly limite au
/// chemin puis mandataire HTTP + WebSocket vers l'interface web, sorties sans mot de passe en lecture et appliquees a chaud, test de connexion
/// traduit en francais avec le mini Icecast (`encoder listen`), et nouveau preset qui relance Stereo Tool (faux binaire) avec la licence.
/// </summary>
public sealed class StereoToolApiTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-st-api-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private StationEncoderRunner? _encoders;
    private StereoToolService? _stereoTool;
    private ApiServer? _api;
    private WebApplication? _upstream;
    private int _upstreamPort;

    public StereoToolApiTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            db.Stations.Add(new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
            _stationId = st.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        if (_ffmpeg is null) return;

        (_upstream, _upstreamPort) = await StartUpstreamAsync();
        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(Db);
        _service = new StationPlayoutService(_stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer, options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
        await _service.StartAsync();
        _service.Engine.Stop();
        _encoders = new StationEncoderRunner(_service, new EncoderProfileService(Db), _ffmpeg, bus, reloadEvery: TimeSpan.FromHours(1), routerOptions: new Radio.Server.Encoders.Processing.SignalRouterOptions(FirstSoundGraceMs: 100));
        await _encoders.StartAsync();
        _stereoTool = new StereoToolService(_stationId, "RADIO", Db, _encoders.Router, new StereoToolServiceOptions(Path.Combine(_root, "stereotool"), PollEvery: TimeSpan.FromMilliseconds(300)), _service.RaiseIncident);
        await _stereoTool.StartAsync();
        var runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db), Encoders = _encoders, StereoTool = _stereoTool, StereoToolUiPort = () => _upstreamPort };
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100)),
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
        if (_upstream is not null) await _upstream.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    /// <summary>Interface web factice de Stereo Tool : une page servie a la racine avec des liens absolus, un script, une redirection, un WebSocket d'echo.</summary>
    private static async Task<(WebApplication, int)> StartUpstreamAsync()
    {
        var b = WebApplication.CreateBuilder(new WebApplicationOptions { ApplicationName = "faux-stereo-tool-web" });
        b.Logging.ClearProviders();
        b.WebHost.ConfigureKestrel(k => k.Listen(IPAddress.Loopback, 0));
        var app = b.Build();
        app.UseWebSockets();
        app.MapGet("/", (HttpContext c) => Results.Content(
            "<!doctype html><html><head><title>Stereo Tool</title><script src=\"/app.js\"></script></head><body><img src=\"/img/logo.png\"><a href=\"//cdn.example.org/x\">x</a>"
            + $"<p>cookie={c.Request.Headers.Cookie}</p></body></html>", "text/html"));
        app.MapGet("/app.js", () => Results.Text("var st = 'ok';", "application/javascript"));
        // Comme stereo_tool_cmd : un Referer qui n'est pas a sa propre adresse lui fait servir sa page d'accueil a la place du fichier.
        app.MapGet("/st-loader.js", (HttpContext c) => c.Request.Headers.Referer.ToString() is { Length: > 0 } r && !r.StartsWith($"http://127.0.0.1:{c.Connection.LocalPort}/", StringComparison.Ordinal)
            ? Results.Content("<!DOCTYPE html><html><body>accueil</body></html>", "text/html")
            : Results.Text("var loader = 'ok';", "application/javascript"));
        app.MapGet("/moved", () => Results.Redirect("/app.js"));
        app.Map("/ws", async (HttpContext ctx) =>
        {
            if (!ctx.WebSockets.IsWebSocketRequest) { ctx.Response.StatusCode = 400; return; }
            using var ws = await ctx.WebSockets.AcceptWebSocketAsync();
            var buf = new byte[1024];
            while (ws.State == WebSocketState.Open)
            {
                var r = await ws.ReceiveAsync(buf, CancellationToken.None);
                if (r.MessageType == WebSocketMessageType.Close) { await ws.CloseAsync(WebSocketCloseStatus.NormalClosure, null, CancellationToken.None); break; }
                var reply = Encoding.UTF8.GetBytes("echo:" + Encoding.UTF8.GetString(buf, 0, r.Count));
                await ws.SendAsync(reply, WebSocketMessageType.Text, true, CancellationToken.None);
            }
        });
        await app.StartAsync();
        var address = app.Services.GetRequiredService<IServer>().Features.Get<IServerAddressesFeature>()!.Addresses.First();
        return (app, new Uri(address).Port);
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var c = new ApiClient(_api!.BaseAddress);
        await c.LoginAsync(user, password, "test");
        return c;
    }

    [SkippableFact]
    public async Task An_open_interface_of_stereo_tool_closes_at_the_next_request_once_the_right_is_withdrawn()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var admin = await LoginAsync("admin", "motdepasse1");
        await admin.PutAsync<UserDto>("/api/users", new UserUpsertRequest("reglage", "Réglage", "motdepasse7", UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.TraitementRegler, "RADIO"), new PermissionRuleDto(Perm.AntenneVoir, "RADIO") }));
        using var reglage = await LoginAsync("reglage", "motdepasse7");
        var url = await new ApiStereoToolStore(reglage, "RADIO").OpenUiAsync();
        using var browser = new HttpClient(new HttpClientHandler { CookieContainer = new CookieContainer(), AllowAutoRedirect = false });
        (await browser.GetAsync(url)).StatusCode.Should().Be(HttpStatusCode.Redirect);
        var page = new Uri(_api!.BaseAddress, "/api/stations/RADIO/ui/stereotool/app.js");
        (await browser.GetAsync(page)).StatusCode.Should().Be(HttpStatusCode.OK);

        await admin.PutAsync<UserDto>("/api/users", new UserUpsertRequest("reglage", "Réglage", null, UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.AntenneVoir, "RADIO") }));
        var refused = await browser.GetAsync(page);
        refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await refused.Content.ReadAsStringAsync()).Should().Contain("<h1>Acc&#232;s retir&#233;").And.NotContain("var st");
        (await browser.GetAsync(page)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "la session de l'interface est fermée, le droit rendu ne la rouvre pas");
    }

    private HttpClient Raw(ApiClient logged)
    {
        var http = new HttpClient { BaseAddress = _api!.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", logged.Token);
        return http;
    }

    private async Task<List<AuditEntryDto>> AuditAsync()
    {
        using var admin = await LoginAsync("admin", "motdepasse1");
        return await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
    }

    [SkippableFact]
    public async Task Status_is_readable_by_every_role_but_bypass_is_admin_only_persisted_and_audited()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var status = await new ApiStereoToolStore(visiteur, "RADIO").GetStatusAsync();
        status.State.Should().Be(ProcessingState.Off, "traitement integre desactive tant qu'il n'est pas active");
        status.StateLabel.Should().Be("DÉSACTIVÉ");
        status.LicenceText.Should().Be("Licence non enregistrée (Stereo Tool ajoute son annonce)");

        foreach (var (user, pwd) in new[] { ("visiteur", "motdepasse3"), ("julie", "motdepasse2"), ("prog", "motdepasse6") })
        {
            using var c = await LoginAsync(user, pwd);
            var act = () => new ApiStereoToolStore(c, "RADIO").SetBypassAsync(true);
            (await act.Should().ThrowAsync<StereoToolException>()).Which.Status.Should().Be(403, $"{user} : bypass réservé à l'administrateur");
        }
        using var admin = await LoginAsync("admin", "motdepasse1");
        var store = new ApiStereoToolStore(admin, "RADIO");
        (await store.SetBypassAsync(true)).BypassRequested.Should().BeTrue();
        (await new ServerSettingsStore(Db).GetAsync(ServerSettingsStore.StereoToolBypassKey("RADIO"))).Should().Be("on", "le bypass survit au redemarrage");
        _stereoTool!.Engine.Bypass.Should().BeTrue();
        (await store.SetBypassAsync(false)).BypassRequested.Should().BeFalse();
        var audit = await AuditAsync();
        audit.Where(a => a.Action == "stereotool.bypass" && a.Success).Select(a => a.Details).Should().Contain(new[] { "bypass activé : son brut à l'antenne", "bypass retiré : retour au traité" });
        audit.Count(a => a.Action == "stereotool.bypass" && !a.Success).Should().Be(0, "les refus de role sont ceux du point d'entree (403)");
    }

    [SkippableFact]
    public async Task Licence_is_write_only_never_returned_never_audited_and_stored_for_the_server_only()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        const string key = "<ABCD-EFGH-IJKL-MNOP-9876>";
        using var admin = await LoginAsync("admin", "motdepasse1");
        using var http = Raw(admin);
        var put = await http.PutAsJsonAsync("/api/stations/RADIO/stereotool/licence", new StereoToolLicenceRequest(key));
        put.StatusCode.Should().Be(HttpStatusCode.OK);
        string body = await put.Content.ReadAsStringAsync();
        body.Should().NotContain("ABCD").And.Contain("9876");
        string status = await http.GetStringAsync("/api/stations/RADIO/stereotool");
        status.Should().NotContain("ABCD", "la licence n'est jamais relue");
        var dto = JsonSerializer.Deserialize<StereoToolStatusDto>(status, ApiClient.Json)!;
        dto.LicenceRegistered.Should().BeTrue();
        dto.LicenceSuffix.Should().Be("9876");
        dto.LicenceText.Should().Be("Licence enregistrée (se termine par …9876)");
        (await AuditAsync()).Where(a => a.Action == "stereotool.licence").Should().OnlyContain(a => a.Details != null && !a.Details.Contains("ABCD"))
            .And.Contain(a => a.Details == "licence enregistrée (se termine par …9876)");
        var file = _stereoTool!.Store.LicencePath;
        File.ReadAllText(file).Should().Be(key, "seul le serveur la lit, pour la passer a stereo_tool_cmd");
        if (!OperatingSystem.IsWindows()) File.GetUnixFileMode(file).Should().Be(UnixFileMode.UserRead | UnixFileMode.UserWrite, "0600");
        (await File.ReadAllTextAsync(_stereoTool.Store.StatusPath)).Should().NotContain("ABCD", "status.json (lu par la ligne de commande) non plus");

        var bad = await http.PutAsJsonAsync("/api/stations/RADIO/stereotool/licence", new StereoToolLicenceRequest("pas une cle"));
        bad.StatusCode.Should().Be(HttpStatusCode.BadRequest);
        (await bad.Content.ReadAsStringAsync()).Should().Contain("chevrons");
        using var prog = await LoginAsync("prog", "motdepasse6");
        var act = () => new ApiStereoToolStore(prog, "RADIO").SetLicenceAsync("<AUTRE-CLE-0000>");
        (await act.Should().ThrowAsync<StereoToolException>()).Which.Status.Should().Be(403);
        (await new ApiStereoToolStore(admin, "RADIO").ClearLicenceAsync()).LicenceRegistered.Should().BeFalse();
        File.Exists(file).Should().BeFalse();
    }

    [SkippableFact]
    public async Task Sts_upload_is_checked_kept_in_a_history_of_ten_and_the_active_one_downloads()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var admin = await LoginAsync("admin", "motdepasse1");
        var store = new ApiStereoToolStore(admin, "RADIO");
        string dir = Path.Combine(_root, "local");
        Directory.CreateDirectory(dir);
        string elf = Path.Combine(dir, "stereo_tool_cmd.sts");
        File.WriteAllBytes(elf, new byte[] { 0x7F, (byte)'E', (byte)'L', (byte)'F', 2, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 });
        var refused = () => store.UploadStsAsync(elf);
        (await refused.Should().ThrowAsync<StereoToolException>()).Which.Message.Should().Contain("programme Linux");

        string preset = Path.Combine(dir, "preset principal 2024.sts");
        File.WriteAllText(preset, "[Stereo Tool Configuration]\nVersion=11.05\n[Multiband]\nEnabled=1\n");
        var result = await store.UploadStsAsync(preset);
        result.Sts.Name.Should().Be("preset principal 2024.sts");
        result.Warnings.Should().BeEmpty();
        result.Message.Should().Contain("enregistré");
        (await store.GetStatusAsync()).ActiveSts!.Name.Should().Be("preset principal 2024.sts");
        string copy = Path.Combine(dir, "copie.sts");
        await store.DownloadActiveStsAsync(copy);
        File.ReadAllText(copy).Should().Be(File.ReadAllText(preset));

        for (int i = 0; i < 11; i++)
        {
            string p = Path.Combine(dir, $"essai {i}.sts");
            File.WriteAllText(p, $"[Stereo Tool]\nEssai={i}\n");
            await store.UploadStsAsync(p);
        }
        var history = await admin.GetAsync<List<StereoToolStsDto>>("/api/stations/RADIO/stereotool/sts/history");
        history.Should().HaveCount(10, "les 10 derniers presets sont gardes");
        history[0].Name.Should().Be("essai 10.sts");
        history[0].IsActive.Should().BeTrue();
        Directory.EnumerateFiles(_stereoTool!.Store.StsDirectory, "*.sts").Should().HaveCount(10);
        await admin.PostAsync<StereoToolStsDto>($"/api/stations/RADIO/stereotool/sts/activate?file={Uri.EscapeDataString(history[3].FileName)}", null);
        (await store.GetStatusAsync()).ActiveSts!.Name.Should().Be(history[3].Name, "retour arriere sur un preset garde");

        using var julie = await LoginAsync("julie", "motdepasse2");
        var forbidden = () => new ApiStereoToolStore(julie, "RADIO").UploadStsAsync(preset);
        (await forbidden.Should().ThrowAsync<StereoToolException>()).Which.Status.Should().Be(403);
        (await AuditAsync()).Should().Contain(a => a.Action == "stereotool.sts.upload" && !a.Success && a.Details!.Contains("programme Linux"));
    }

    [Theory]
    [InlineData("https://radio.example.org/api/stations/RADIO/ui/stereotool/", "http://127.0.0.1:8091/")]
    [InlineData("https://radio.example.org/api/stations/RADIO/ui/stereotool", "http://127.0.0.1:8091/")]
    [InlineData("https://radio.example.org/api/stations/radio/ui/stereotool/js/a.js?x=1", "http://127.0.0.1:8091/js/a.js?x=1")]
    [InlineData("https://radio.example.org/admin/stereotool?station=RADIO", null)]
    [InlineData("pas une adresse", null)]
    public void Referer_is_brought_back_to_the_stereo_tool_address(string referer, string? expected)
        => StereoToolUiProxy.UpstreamReferer(referer, 8091, StereoToolUiProxy.Prefix("RADIO")).Should().Be(expected);

    [SkippableFact]
    public async Task Ui_ticket_is_exchanged_once_for_a_path_scoped_http_only_cookie_and_the_proxy_relays_http_and_websocket()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var admin = await LoginAsync("admin", "motdepasse1");
        var url = await new ApiStereoToolStore(admin, "RADIO").OpenUiAsync();
        url.AbsolutePath.Should().Be("/api/stations/RADIO/ui/stereotool/");
        url.Query.Should().StartWith("?ticket=");

        var cookies = new CookieContainer();
        using var browser = new HttpClient(new HttpClientHandler { CookieContainer = cookies, AllowAutoRedirect = false });
        // Le navigateur integre n'envoie ni jeton ni en-tete de contrat.
        var first = await browser.GetAsync(url);
        first.StatusCode.Should().Be(HttpStatusCode.Redirect);
        first.Headers.Location!.ToString().Should().Be("/api/stations/RADIO/ui/stereotool/", "le ticket disparait de l'adresse");
        string setCookie = first.Headers.GetValues("Set-Cookie").Single();
        setCookie.Should().StartWith("radio_st_RADIO=").And.Contain("httponly").And.Contain("path=/api/stations/RADIO/ui/stereotool").And.Contain("samesite=strict");

        var page = await browser.GetAsync(new Uri(_api!.BaseAddress, "/api/stations/RADIO/ui/stereotool/"));
        page.StatusCode.Should().Be(HttpStatusCode.OK);
        string html = await page.Content.ReadAsStringAsync();
        html.Should().Contain("<base href=\"/api/stations/RADIO/ui/stereotool/\">");
        html.Should().Contain("src=\"/api/stations/RADIO/ui/stereotool/app.js\"").And.Contain("src=\"/api/stations/RADIO/ui/stereotool/img/logo.png\"");
        html.Should().Contain("href=\"//cdn.example.org/x\"", "une adresse d'un autre site n'est pas touchee");
        html.Should().NotContain("radio_st_RADIO", "le cookie de session ne part jamais vers Stereo Tool");
        (await browser.GetStringAsync(new Uri(_api.BaseAddress, "/api/stations/RADIO/ui/stereotool/app.js"))).Should().Be("var st = 'ok';");
        // Script charge par la page : le navigateur envoie le Referer de la page relayee ; ramene a l'adresse de Stereo Tool, le script arrive
        // (avant : page d'accueil a la place du script, interface figee sur ses gabarits « {{ serverStatus.text }} »).
        using (var script = new HttpRequestMessage(HttpMethod.Get, new Uri(_api.BaseAddress, "/api/stations/RADIO/ui/stereotool/st-loader.js")))
        {
            script.Headers.Referrer = new Uri(_api.BaseAddress, "/api/stations/RADIO/ui/stereotool/");
            (await (await browser.SendAsync(script)).Content.ReadAsStringAsync()).Should().Be("var loader = 'ok';");
        }
        var moved = await browser.GetAsync(new Uri(_api.BaseAddress, "/api/stations/RADIO/ui/stereotool/moved"));
        moved.Headers.Location!.ToString().Should().Be("/api/stations/RADIO/ui/stereotool/app.js", "les redirections restent sous le prefixe");

        // WebSocket : meme cookie, meme chemin.
        using (var ws = new ClientWebSocket())
        {
            ws.Options.Cookies = cookies;
            var wsUri = new UriBuilder(_api.BaseAddress) { Scheme = "ws", Path = "/api/stations/RADIO/ui/stereotool/ws" }.Uri;
            await ws.ConnectAsync(wsUri, CancellationToken.None);
            await ws.SendAsync(Encoding.UTF8.GetBytes("ping"), WebSocketMessageType.Text, true, CancellationToken.None);
            var buf = new byte[256];
            var r = await ws.ReceiveAsync(buf, CancellationToken.None);
            Encoding.UTF8.GetString(buf, 0, r.Count).Should().Be("echo:ping");
            await ws.CloseAsync(WebSocketCloseStatus.NormalClosure, null, CancellationToken.None);
        }

        using var stranger = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false });
        (await stranger.GetAsync(url)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "un ticket ne sert qu'une fois");
        (await stranger.GetAsync(new Uri(_api.BaseAddress, "/api/stations/RADIO/ui/stereotool/app.js"))).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "sans cookie, rien");
        var other = await new ApiStereoToolStore(admin, "RADIO").OpenUiAsync();
        (await stranger.GetAsync(new Uri(_api.BaseAddress, other.PathAndQuery.Replace("/RADIO/", "/AUTRE/")))).StatusCode.Should().NotBe(HttpStatusCode.Redirect, "un ticket vaut pour sa station");

        using var julie = await LoginAsync("julie", "motdepasse2");
        var act = () => new ApiStereoToolStore(julie, "RADIO").OpenUiAsync();
        (await act.Should().ThrowAsync<StereoToolException>()).Which.Status.Should().Be(403, "l'interface de Stereo Tool est reservee a l'administrateur");
        (await AuditAsync()).Should().Contain(a => a.Action == "stereotool.ui" && a.User == "admin");
    }

    private static BroadcastOutputUpsertDto Output(int port, string? password, long id = 0, int bitrate = 128, string mount = "/live", bool enabled = true)
        => new(id, "principal", enabled, StreamServerKind.Icecast2, "127.0.0.1", port, mount, "source", password, StreamCodec.Mp3, bitrate, 48000, 2, "Ma radio", null, null, null, false,
            MetadataMode.Off, 8, null, EncoderSignalSource.Processed);

    [SkippableFact]
    public async Task Outputs_never_return_passwords_keep_them_when_omitted_and_apply_live_to_that_encoder_only()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var mini = new MiniIcecastServer(0, "source", "motdepasse-source") { RefuseBusyMount = true };
        mini.Start();
        using var admin = await LoginAsync("admin", "motdepasse1");
        var outputs = new ApiBroadcastOutputStore(admin, "RADIO");
        var saved = await outputs.SaveAsync(Output(mini.Port, "motdepasse-source"));
        saved.PasswordSet.Should().BeTrue();
        saved.Id.Should().BeGreaterThan(0);
        using var http = Raw(admin);
        (await http.GetStringAsync("/api/stations/RADIO/outputs")).Should().NotContain("motdepasse-source", "le mot de passe est en ecriture seule");
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        using (var vis = Raw(visiteur))
        {
            (await vis.GetStringAsync("/api/stations/RADIO/encoders")).Should().NotContain("motdepasse-source", "l'ancienne route ne le montre plus non plus");
            (await vis.GetAsync("/api/stations/RADIO/outputs")).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        }

        // Appliquee a chaud : l'encodeur demarre et se connecte sans redemarrer le serveur.
        var deadline = DateTime.UtcNow.AddSeconds(15);
        while (mini.SourceConnections == 0 && DateTime.UtcNow < deadline) await Task.Delay(200);
        mini.SourceConnections.Should().Be(1);
        mini.LastMount.Should().Be("/live");
        var listed = (await outputs.ListAsync()).Single();
        listed.Status.Should().NotBeNull();

        // Modification sans mot de passe : celui enregistre reste ; l'encodeur redemarre (nouvelle connexion source).
        await outputs.SaveAsync(Output(mini.Port, null, saved.Id, bitrate: 96));
        (await new EncoderProfileService(Db).GetByIdAsync(_stationId, saved.Id))!.Password.Should().Be("motdepasse-source");
        deadline = DateTime.UtcNow.AddSeconds(15);
        while (mini.SourceConnections < 2 && DateTime.UtcNow < deadline) await Task.Delay(200);
        mini.SourceConnections.Should().Be(2, "seule cette sortie redemarre, avec ses nouveaux reglages");
        var test = await outputs.TestAsync(Output(mini.Port, null, saved.Id, bitrate: 96));
        test.Outcome.Should().Be(OutputTestOutcome.AlreadyStreaming, "elle diffuse deja : pas de seconde source");

        var dup = () => outputs.SaveAsync(Output(mini.Port, "x") with { Id = 0 });
        (await dup.Should().ThrowAsync<StereoToolException>()).Which.Message.Should().Contain("s'appelle déjà");
        (await outputs.DeleteAsync(saved.Id)).Should().BeTrue();
        (await outputs.ListAsync()).Should().BeEmpty();
        var audit = await AuditAsync();
        audit.Should().Contain(a => a.Action == "output.save" && a.Details!.Contains("mot de passe modifié") && a.Details.Contains("(création)"));
        audit.Should().Contain(a => a.Action == "output.delete" && a.Details!.StartsWith("principal"));
        audit.Where(a => a.Action.StartsWith("output.")).Should().OnlyContain(a => a.Details == null || !a.Details.Contains("motdepasse-source"));
    }

    [SkippableFact]
    public async Task Test_connection_reports_refused_password_busy_mount_dns_refusal_and_timeout_in_plain_french()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var mini = new MiniIcecastServer(0, "source", "bon-mot-de-passe") { RefuseBusyMount = true };
        mini.Start();
        using var admin = await LoginAsync("admin", "motdepasse1");
        var outputs = new ApiBroadcastOutputStore(admin, "RADIO");

        var ok = await outputs.TestAsync(Output(mini.Port, "bon-mot-de-passe"));
        ok.Success.Should().BeTrue();
        ok.Outcome.Should().Be(OutputTestOutcome.Ok);
        ok.Message.Should().StartWith("Connexion réussie");
        mini.BytesReceived.Should().Be(0, "le test ne diffuse rien");

        var refused = await outputs.TestAsync(Output(mini.Port, "mauvais"));
        refused.Outcome.Should().Be(OutputTestOutcome.AuthRefused);
        refused.Message.Should().StartWith("Mot de passe refusé");

        // Une autre source tient deja le point de montage.
        using var holder = new IcecastSink(new SinkOptions("127.0.0.1", mini.Port, "/occupe", "source", "bon-mot-de-passe", "audio/mpeg", 128, 48000, 2, null, null, null, null, false));
        await holder.ConnectAsync(CancellationToken.None);
        var busy = await outputs.TestAsync(Output(mini.Port, "bon-mot-de-passe", mount: "/occupe"));
        busy.Outcome.Should().Be(OutputTestOutcome.MountInUse);
        busy.Message.Should().Contain("déjà utilisé");

        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        int closedPort = ((IPEndPoint)listener.LocalEndpoint).Port;
        listener.Stop();
        var conn = await outputs.TestAsync(Output(closedPort, "x"));
        conn.Outcome.Should().Be(OutputTestOutcome.ConnectionRefused);
        conn.Message.Should().StartWith("Connexion refusée");

        var dns = await outputs.TestAsync(Output(80, "x") with { Host = "serveur-introuvable.invalid" });
        dns.Outcome.Should().Be(OutputTestOutcome.DnsFailure);
        dns.Message.Should().StartWith("Adresse introuvable");

        var invalid = await outputs.TestAsync(Output(mini.Port, "x") with { Host = "" });
        invalid.Outcome.Should().Be(OutputTestOutcome.Invalid);

        // Un serveur qui accepte la connexion mais ne repond jamais (delai court en appel direct).
        var silent = new TcpListener(IPAddress.Loopback, 0);
        silent.Start();
        try
        {
            int port = ((IPEndPoint)silent.LocalEndpoint).Port;
            var profile = new EncoderProfileDto(0, 1, "x", true, StreamServerKind.Icecast2, "127.0.0.1", port, "/x", "source", "x", StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, null);
            var timeout = await StreamConnectionTester.TestAsync(profile, TimeSpan.FromSeconds(1));
            timeout.Outcome.Should().Be(OutputTestOutcome.Timeout);
            timeout.Message.Should().Contain("ne répond pas");
        }
        finally { silent.Stop(); }

        using var prog = await LoginAsync("prog", "motdepasse6");
        var act = () => new ApiBroadcastOutputStore(prog, "RADIO").TestAsync(Output(mini.Port, "x"));
        (await act.Should().ThrowAsync<StereoToolException>()).Which.Status.Should().Be(403, "la diffusion est reservee a l'administrateur");
        (await AuditAsync()).Count(a => a.Action == "output.test").Should().Be(6);
    }

    [SkippableFact]
    public async Task A_new_preset_sent_through_the_api_restarts_stereo_tool_with_it_and_with_the_licence()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var (exe, prefix) = FakeStereoToolHarness.Locate();
        Skip.If(prefix.Count > 0, "hote natif du faux binaire absent");
        var settings = new ServerSettingsStore(Db);
        using var admin = await LoginAsync("admin", "motdepasse1");
        var store = new ApiStereoToolStore(admin, "RADIO");
        // Licence d'abord (traitement encore desactive), puis activation : le premier demarrage la recoit deja.
        await store.SetLicenceAsync("<ABCD-EFGH-IJKL-4321>");
        await settings.SetAsync(ServerSettingsStore.StereoToolCommandKey("RADIO"), exe);
        await settings.SetIntAsync(ServerSettingsStore.StereoToolWebPortKey("RADIO"), 0);
        await settings.SetAsync(ServerSettingsStore.StereoToolEnabledKey("RADIO"), "on");
        try
        {
            await _stereoTool!.ReloadAsync();
            var deadline = DateTime.UtcNow.AddSeconds(10);
            while (!(_stereoTool.Engine.Status.Running) && DateTime.UtcNow < deadline) await Task.Delay(100);
            var first = _stereoTool.Engine.Status;
            first.Running.Should().BeTrue("le faux stereo_tool_cmd tourne");
            first.Command.Should().Contain("-k <…4321>").And.NotContain("ABCD");
            int? pid = first.ProcessId;

            string preset = Path.Combine(_root, "nouveau.sts");
            File.WriteAllText(preset, "[Stereo Tool]\nPreset=nouveau\n");
            var result = await store.UploadStsAsync(preset);
            result.Message.Should().Contain("redémarre");
            deadline = DateTime.UtcNow.AddSeconds(10);
            while (!(_stereoTool.Engine.Status is { Running: true } s && s.ProcessId != pid && s.Command!.Contains(result.Sts.FileName)) && DateTime.UtcNow < deadline) await Task.Delay(100);
            var second = _stereoTool.Engine.Status;
            second.ProcessId.Should().NotBe(pid, "Stereo Tool a ete relance");
            second.Command.Should().Contain("-s ").And.Contain(result.Sts.FileName).And.Contain("-k <…4321>", "la licence est repassee a chaque demarrage");
            second.Restarts.Should().Be(0, "un changement de preset n'est pas une panne");
            (await store.GetStatusAsync()).State.Should().NotBe(ProcessingState.Off);
        }
        finally
        {
            await settings.SetAsync(ServerSettingsStore.StereoToolEnabledKey("RADIO"), "off");
            await _stereoTool!.ReloadAsync();
            var deadline = DateTime.UtcNow.AddSeconds(5);
            while (_stereoTool.Engine.Status.Running && DateTime.UtcNow < deadline) await Task.Delay(100);
        }
    }

    [Theory]
    [InlineData("RADIO")]
    [InlineData("AUTRE")]
    public void Proxy_prefix_is_the_one_the_stereo_tool_page_computes_for_its_files_and_websocket(string code)
    {
        // index.html de stereo_tool_cmd 11.05 : prefixe = chemin jusqu'au premier « stereotool » compris, plus « / » ; il doit retomber sur le
        // prefixe du mandataire, sinon ses scripts et son WebSocket partent en 404 et l'interface reste sur « Connection Lost » (staging, 03/10).
        string page = StereoToolUiProxy.Prefix(code);
        int end = page.IndexOf("stereotool", StringComparison.Ordinal);
        (page[..end] + "stereotool" + "/").Should().Be(page);
        StereoToolUiProxy.IsProxyPath(new Microsoft.AspNetCore.Http.PathString(page + "js/objectsloader-min.js")).Should().BeTrue();
        StereoToolUiProxy.IsProxyPath(new Microsoft.AspNetCore.Http.PathString($"/api/stations/{code}/stereotool/status")).Should().BeFalse();
    }
}
