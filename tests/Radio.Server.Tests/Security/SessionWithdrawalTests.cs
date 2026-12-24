using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Backends;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Security;

/// <summary>
/// Un droit retire s'applique aux sessions ouvertes en moins d'une minute, sans redemarrage, et sans requete par battement. Un poste a l'antenne n'est jamais coupe : ses commandes sont refusees, son son et sa session
/// continuent. Sans FFmpeg, seuls les tests qui n'ont pas besoin d'une station a l'antenne tournent.
/// </summary>
public sealed class SessionWithdrawalTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _mediaDir = Path.Combine(Path.GetTempPath(), "radio-droits-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private long _mediaId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer _api = null!;

    private RadioDbContext Db() => new(_database.Options);

    /// <summary>Le meme compte vu par un autre processus : pas d'invalidation du cache du serveur, seulement la base.</summary>
    private UserService Elsewhere() => new(Db);

    public async Task InitializeAsync()
    {
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            _stationId = st.Id;
            Directory.CreateDirectory(_mediaDir);
            string path = Path.Combine(_mediaDir, "titre.bin");
            await File.WriteAllBytesAsync(path, new byte[4096]);
            var item = new MediaItem { StationId = st.Id, Title = "Titre", Artist = "Artiste", FilePath = path, FilePathHash = RadioDbContext.HashPath(path), DurationMs = 180_000 };
            db.MediaItems.Add(item);
            await db.SaveChangesAsync();
            _mediaId = item.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        var options = new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100), AccessCacheTtl: TimeSpan.FromMilliseconds(300), AccessSweep: TimeSpan.FromMilliseconds(200));
        var context = new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_mediaDir, "vt"), ServerVersion = "test", MediaRoot = _mediaDir };
        if (_ffmpeg is not null)
        {
            var fmt = new AudioFormat(48000, 2);
            _audio = new AudioEngine(fmt, new NullAudioBackend(), new FfmpegDecoderFactory(_ffmpeg), new AudioEngineOptions(PlayerRingSeconds: 1));
            var bus = _audio.CreateBus("ON AIR");
            _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
            _writer = new DurableWriter(Db);
            _service = new StationPlayoutService(_stationId, "RADIO", Db, _audio, bus, new AirLockService(Db), _writer);
            await _service.StartAsync();
            _service.Engine.Stop();
            context = new ApiContext { Db = Db, Runtime = new StationRuntime { Service = _service, ActionHost = new ServerActionHost(_service, Db) }, VoiceTrackRoot = Path.Combine(_mediaDir, "vt"), ServerVersion = "test", MediaRoot = _mediaDir };
        }
        _api = await ApiServer.StartAsync(options, context);
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_mediaDir, true); } catch (Exception) { }
    }

    private async Task<(ApiClient Api, HttpClient Http)> SessionAsync(string user, string password)
    {
        var api = new ApiClient(_api.BaseAddress);
        await api.LoginAsync(user, password, "test");
        var http = new HttpClient { BaseAddress = _api.BaseAddress };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", api.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        return (api, http);
    }

    private Task WithdrawAsync(string user, bool enabled = true) => Elsewhere().ChangeAsync(new UserUpsertRequest(user, user, null, UserRole.Observer, enabled, null, false, Array.Empty<PermissionRuleDto>()));

    private static async Task EventuallyAsync(Func<Task<bool>> condition, TimeSpan within, string because)
    {
        var until = DateTime.UtcNow + within;
        while (DateTime.UtcNow < until)
        {
            if (await condition()) return;
            await Task.Delay(50);
        }
        (await condition()).Should().BeTrue(because);
    }

    [Fact]
    public void The_default_settings_keep_the_promise_of_one_minute()
    {
        var total = AccessService.DefaultTtl + new ApiOptions("127.0.0.1", 0).AccessSweepValue;
        total.Should().BeLessThan(TimeSpan.FromMinutes(1), "cache des droits plus revue d'un WebSocket ouvert");
        AccessService.DefaultTtl.Should().BeLessThan(TimeSpan.FromMinutes(1));
    }

    [Fact]
    public async Task Rights_are_read_once_per_period_not_once_per_heartbeat()
    {
        int opened = 0;
        var now = DateTime.UtcNow;
        var service = new AccessService(() => { Interlocked.Increment(ref opened); return Db(); }, TimeSpan.FromSeconds(30), () => now);
        int id;
        using (var db = Db()) id = await db.Users.Where(u => u.Username == "julie").Select(u => u.Id).SingleAsync();
        for (int i = 0; i < 1000; i++) (await service.ForAsync(id)).Can(Perm.AntenneVoir, "RADIO").Should().BeTrue();
        opened.Should().Be(1, "mille battements, une lecture");
        now = now.AddSeconds(31);
        await service.ForAsync(id);
        opened.Should().Be(2);
    }

    [Fact]
    public async Task When_the_database_is_out_of_reach_the_last_reading_stays_valid()
    {
        bool broken = false;
        var now = DateTime.UtcNow;
        var service = new AccessService(() => broken ? throw new InvalidOperationException("base injoignable") : Db(), TimeSpan.FromSeconds(30), () => now);
        int id;
        using (var db = Db()) id = await db.Users.Where(u => u.Username == "julie").Select(u => u.Id).SingleAsync();
        (await service.ForAsync(id)).Can(Perm.AntennePiloter, "RADIO").Should().BeTrue();
        broken = true;
        now = now.AddMinutes(5);
        (await service.ForAsync(id)).Can(Perm.AntennePiloter, "RADIO").Should().BeTrue("l'antenne ne dépend pas de la base");
        var unknown = () => service.ForAsync(id + 1000);
        await unknown.Should().ThrowAsync<InvalidOperationException>("jamais lu : on ne devine pas");
    }

    [Fact]
    public async Task A_right_withdrawn_elsewhere_applies_to_an_open_session_without_closing_it()
    {
        var (_, http) = await SessionAsync("julie", "motdepasse2");
        (await http.GetAsync($"/api/media/{_mediaId}")).StatusCode.Should().Be(HttpStatusCode.OK);
        await WithdrawAsync("julie");
        await EventuallyAsync(async () => (await http.GetAsync($"/api/media/{_mediaId}")).StatusCode == HttpStatusCode.Forbidden, TimeSpan.FromSeconds(5), "droit retiré d'un autre processus : relu à l'expiration du cache");
        // La session reste : le jeton est valide, le compte se relit, seule la commande est refusee.
        (await http.GetAsync("/api/auth/me")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.PostAsync("/api/auth/refresh", null)).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.GetFromJsonAsync<List<StationSummaryDto>>("/api/stations")).Should().BeEmpty("plus aucun droit : la station n'existe plus pour ce compte");
    }

    [Fact]
    public async Task A_change_made_through_this_server_applies_at_once_and_the_refusal_names_the_right()
    {
        var (_, admin) = await SessionAsync("admin", "motdepasse1");
        var (_, julie) = await SessionAsync("julie", "motdepasse2");
        (await julie.GetAsync("/api/stations/RADIO/cartwall")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await admin.PutAsJsonAsync("/api/users", new UserUpsertRequest("julie", "Julie", null, UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.MediathequeVoir, "RADIO") }))).StatusCode.Should().Be(HttpStatusCode.OK);
        var refused = await julie.GetAsync("/api/stations/RADIO/cartwall");
        refused.StatusCode.Should().Be(HttpStatusCode.Forbidden, "même processus : tout de suite");
        var error = await refused.Content.ReadFromJsonAsync<ApiErrorDto>();
        error!.Code.Should().Be(ApiErrorCodes.PermissionDenied);
        error.Permission.Should().Be(Perm.CartwallVoir);
        error.Detail.Should().Contain("Voir le cartwall").And.Contain("RADIO");
        (await julie.GetAsync($"/api/media/{_mediaId}")).StatusCode.Should().Be(HttpStatusCode.OK, "ce droit-là reste");
    }

    [Fact]
    public async Task A_disabled_or_deleted_account_can_do_nothing_within_the_same_delay()
    {
        var (_, http) = await SessionAsync("julie", "motdepasse2");
        await WithdrawAsync("julie", enabled: false);
        await EventuallyAsync(async () => (await http.GetAsync($"/api/media/{_mediaId}")).StatusCode == HttpStatusCode.Forbidden, TimeSpan.FromSeconds(5), "désactivé");
        (await http.PostAsync("/api/auth/refresh", null)).StatusCode.Should().Be(HttpStatusCode.Unauthorized, "comme avant : pas de jeton neuf");
        await Elsewhere().DeleteAsync("julie");
        await Task.Delay(400);
        (await http.GetAsync($"/api/media/{_mediaId}")).StatusCode.Should().Be(HttpStatusCode.Forbidden);
    }

    [Fact]
    public async Task The_api_refuses_escalation_and_writes_it_to_the_journal()
    {
        var (_, admin) = await SessionAsync("admin", "motdepasse1");
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("chef", "Chef", "motdepasse3", UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.ComptesVoir), new PermissionRuleDto(Perm.ComptesDroits), new PermissionRuleDto(Perm.AntenneVoir, "RADIO") }));
        var (_, chef) = await SessionAsync("chef", "motdepasse3");
        var refused = await chef.PutAsJsonAsync("/api/users", new UserUpsertRequest("julie", "Julie", null, UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.AntenneForcer, "RADIO") }));
        refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        var flag = await chef.PutAsJsonAsync("/api/users", new UserUpsertRequest("julie", "Julie", null, UserRole.Observer, true, null, true, Array.Empty<PermissionRuleDto>()));
        flag.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        using var db = Db();
        (await db.Audit.AsNoTracking().Where(a => a.Action == "user.upsert" && a.User == "chef" && !a.Success).CountAsync()).Should().Be(2);
    }

    private async Task<WebSocket> OpenWsAsync(ApiClient api)
    {
        var ws = new ClientWebSocket();
        await ws.ConnectAsync(api.WebSocketUri("RADIO"), CancellationToken.None);
        return ws;
    }

    /// <summary>Lit jusqu'a la fermeture, ou jusqu'au type de message cherche. Rend les types vus.</summary>
    private static async Task<(List<string> Types, WebSocketCloseStatus? Closed, string? Reason, JsonElement? Found)> ReadAsync(WebSocket ws, string? until, TimeSpan within)
    {
        using var cts = new CancellationTokenSource(within);
        var types = new List<string>();
        var buffer = new byte[256 * 1024];
        try
        {
            while (ws.State == WebSocketState.Open)
            {
                var text = new StringBuilder();
                WebSocketReceiveResult r;
                do
                {
                    r = await ws.ReceiveAsync(buffer, cts.Token);
                    if (r.MessageType == WebSocketMessageType.Close) return (types, ws.CloseStatus, ws.CloseStatusDescription, null);
                    text.Append(Encoding.UTF8.GetString(buffer, 0, r.Count));
                } while (!r.EndOfMessage);
                using var doc = JsonDocument.Parse(text.ToString());
                string type = doc.RootElement.GetProperty("type").GetString()!;
                types.Add(type);
                if (type == until) return (types, null, null, doc.RootElement.GetProperty("data").Clone());
            }
        }
        catch (OperationCanceledException) { }
        return (types, ws.CloseStatus, ws.CloseStatusDescription, null);
    }

    [SkippableFact]
    public async Task A_websocket_without_the_right_is_closed_and_refused_when_it_comes_back()
    {
        Skip.If(_service is null, "ffmpeg introuvable");
        var (api, _) = await SessionAsync("julie", "motdepasse2");
        using var ws = await OpenWsAsync(api);
        await WithdrawAsync("julie");
        var (_, closed, reason, _) = await ReadAsync(ws, null, TimeSpan.FromSeconds(10));
        closed.Should().Be(WebSocketCloseStatus.PolicyViolation, "plus le droit de voir l'antenne");
        reason.Should().Be(ApiErrorCodes.PermissionDenied);
        using var again = new ClientWebSocket();
        var reopen = () => again.ConnectAsync(api.WebSocketUri("RADIO"), CancellationToken.None);
        await reopen.Should().ThrowAsync<WebSocketException>("403 à l'ouverture");
    }

    [SkippableFact]
    public async Task A_websocket_is_told_when_its_rights_change()
    {
        Skip.If(_service is null, "ffmpeg introuvable");
        var (api, _) = await SessionAsync("julie", "motdepasse2");
        using var ws = await OpenWsAsync(api);
        // Premier passage de la revue : les droits du moment, toujours (un socket rouvert apres le code du telephone redit que les droits sont revenus).
        var (_, _, _, initial) = await ReadAsync(ws, "access", TimeSpan.FromSeconds(10));
        initial.Should().NotBeNull("à l'ouverture, le poste reçoit ses droits du moment");
        await Elsewhere().ChangeAsync(new UserUpsertRequest("julie", "julie", null, UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.AntenneVoir, "RADIO"), new PermissionRuleDto(Perm.PigesEcouter, "RADIO") }));
        var (_, _, _, found) = await ReadAsync(ws, "access", TimeSpan.FromSeconds(10));
        found.Should().NotBeNull("le poste relit ses boutons sans attendre");
        found!.Value.GetProperty("rules").GetArrayLength().Should().Be(2);
        ws.State.Should().Be(WebSocketState.Open);
    }

    /// <summary>
    /// Le coeur de la demande : un poste qui tient l'antenne en studio local perd tous ses droits, son compte est meme desactive. Le bail se renouvelle, les fichiers viennent, le WebSocket reste, les commandes sont refusees ;
    /// il rend l'antenne quand il veut. Puis, une fois rendue, plus rien.
    /// </summary>
    [SkippableTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_post_on_air_is_never_cut_by_a_change_of_rights(bool stillEnabled)
    {
        Skip.If(_service is null, "ffmpeg introuvable");
        var (api, http) = await SessionAsync("julie", "motdepasse2");
        var granted = await (await http.PostAsJsonAsync("/api/stations/RADIO/control/request", new Endpoints.ControlRequest("poste-1", "Studio 1", false))).Content.ReadFromJsonAsync<LockResult>(ApiClient.Json);
        granted!.Granted.Should().BeTrue();
        Guid lease = granted.Token!.Value;
        var heartbeat = new HeartbeatRequest(_stationId, "poste-1", "Studio 1", true, lease, ContractVersion.Major);
        (await http.PostAsJsonAsync("/api/stations/RADIO/heartbeat", heartbeat)).StatusCode.Should().Be(HttpStatusCode.OK);
        using var ws = await OpenWsAsync(api);

        await WithdrawAsync("julie", stillEnabled);
        await Task.Delay(500); // au-dela du cache de ce test : le retrait est lu

        // Le bail se renouvelle : le son continue.
        for (int i = 0; i < 3; i++)
        {
            var answer = await (await http.PostAsJsonAsync("/api/stations/RADIO/heartbeat", heartbeat)).Content.ReadFromJsonAsync<HeartbeatResponse>(ApiClient.Json);
            answer!.LeaseRenewed.Should().BeTrue("un changement de droits ne coupe pas l'antenne");
            await Task.Delay(50);
        }
        // Ce dont le son depend reste ouvert.
        (await http.GetAsync($"/api/media/{_mediaId}/file")).StatusCode.Should().Be(HttpStatusCode.OK, "le prochain titre se télécharge");
        (await http.GetAsync($"/api/media/{_mediaId}")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.GetAsync("/api/stations/RADIO/state")).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.PostAsJsonAsync("/api/stations/RADIO/asrun", new List<AsRunDto>())).StatusCode.Should().Be(HttpStatusCode.OK, "ce qui a été joué se note toujours");
        // Le WebSocket reste ouvert : il dit aussi que les droits ont change.
        var (_, closed, _, found) = await ReadAsync(ws, "access", TimeSpan.FromSeconds(5));
        closed.Should().BeNull();
        found.Should().NotBeNull();
        ws.State.Should().Be(WebSocketState.Open, "un poste à l'antenne garde sa connexion");

        // Les commandes sont refusees, chacune avec son droit, et ne coupent rien.
        foreach (string kind in new[] { "PlayNext", "Remove", "ClearPending" })
        {
            var refused = await http.PostAsJsonAsync("/api/stations/RADIO/air/commands", new AirCommandDto(kind));
            refused.StatusCode.Should().Be(HttpStatusCode.Forbidden, kind);
        }
        (await http.PutAsync("/api/stations/RADIO/cartwall", new StringContent("{}"))).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await http.PostAsJsonAsync("/api/stations/RADIO/control/request", new Endpoints.ControlRequest("poste-2", "Studio 2", false))).StatusCode.Should().Be(HttpStatusCode.Forbidden, "reprendre l'antenne ne se fait plus");
        (await http.GetAsync("/api/stations/RADIO/airchecks")).StatusCode.Should().Be(HttpStatusCode.Forbidden, "ce dont le son ne dépend pas est refusé");
        (await _service!.Locks.GetAsync(_stationId)).HolderId.Should().Be("poste-1", "il tient toujours l'antenne");

        // Quand il la rend, c'est fini.
        (await http.PostAsJsonAsync("/api/stations/RADIO/control/release", new Endpoints.ControlRelease("poste-1", lease))).StatusCode.Should().Be(HttpStatusCode.OK);
        (await http.GetAsync($"/api/media/{_mediaId}/file")).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await http.PostAsJsonAsync("/api/stations/RADIO/heartbeat", heartbeat)).StatusCode.Should().Be(HttpStatusCode.Forbidden, "plus de bail");
        (await http.PostAsJsonAsync("/api/stations/RADIO/control/release", new Endpoints.ControlRelease("poste-1", lease))).StatusCode.Should().Be(HttpStatusCode.Forbidden);
    }

    [SkippableFact]
    public async Task A_heartbeat_with_someone_elses_lease_does_not_pass()
    {
        Skip.If(_service is null, "ffmpeg introuvable");
        var (_, julie) = await SessionAsync("julie", "motdepasse2");
        var granted = await (await julie.PostAsJsonAsync("/api/stations/RADIO/control/request", new Endpoints.ControlRequest("poste-1", "Studio 1", false))).Content.ReadFromJsonAsync<LockResult>(ApiClient.Json);
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("rien", "Rien", "motdepasse3", UserRole.Observer, true, null, false, Array.Empty<PermissionRuleDto>()));
        var (_, rien) = await SessionAsync("rien", "motdepasse3");
        var guess = new HeartbeatRequest(_stationId, "poste-1", "x", true, Guid.NewGuid(), ContractVersion.Major);
        (await rien.PostAsJsonAsync("/api/stations/RADIO/heartbeat", guess)).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await rien.PostAsJsonAsync("/api/stations/RADIO/heartbeat", new HeartbeatRequest(_stationId, "autre", "x", false, null, ContractVersion.Major))).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await rien.PostAsJsonAsync("/api/stations/RADIO/control/release", new Endpoints.ControlRelease("poste-1", Guid.NewGuid()))).StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await _service!.Locks.GetAsync(_stationId)).HolderId.Should().Be("poste-1");
        await julie.PostAsJsonAsync("/api/stations/RADIO/control/release", new Endpoints.ControlRelease("poste-1", granted!.Token!.Value));
    }

    [SkippableFact]
    public async Task Each_command_asks_for_its_own_right_over_a_real_antenna()
    {
        Skip.If(_service is null, "ffmpeg introuvable");
        await new UserService(Db).ChangeAsync(new UserUpsertRequest("regie", "Régie", "motdepasse3", UserRole.Observer, true, null, false, new[] { new PermissionRuleDto(Perm.AntenneVoir, "RADIO"), new PermissionRuleDto(Perm.AntennePiloter, "RADIO") }));
        var (_, regie) = await SessionAsync("regie", "motdepasse3");
        (await regie.PostAsJsonAsync("/api/stations/RADIO/air/commands", new AirCommandDto("Stop"))).StatusCode.Should().Be(HttpStatusCode.OK);
        var remove = await regie.PostAsJsonAsync("/api/stations/RADIO/air/commands", new AirCommandDto("Remove", EntryId: 1));
        remove.StatusCode.Should().Be(HttpStatusCode.Forbidden);
        (await remove.Content.ReadFromJsonAsync<ApiErrorDto>())!.Permission.Should().Be(Perm.AntennePlaylist);
        var hour = await regie.PostAsJsonAsync("/api/stations/RADIO/air/commands", new AirCommandDto("ClearPending"));
        (await hour.Content.ReadFromJsonAsync<ApiErrorDto>())!.Permission.Should().Be(Perm.AntenneHeures);
        using var db = Db();
        (await db.Audit.AsNoTracking().Where(a => a.User == "regie" && a.Action == "air.Remove" && !a.Success).CountAsync()).Should().Be(1, "un refus est au journal");
    }
}
