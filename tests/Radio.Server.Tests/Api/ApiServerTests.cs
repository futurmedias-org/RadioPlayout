using System.Net;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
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
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// API reelle (Kestrel sur un port libre) devant une station reelle (service d'antenne, horloge logicielle, automation
/// arretee) et une base SQLite : authentification, contrat, roles, audit, etat / heartbeat / verrou via le client HTTP
/// du poste, WebSocket, fichiers, marqueurs, administration.
/// </summary>
public sealed class ApiServerTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _mediaDir = Path.Combine(Path.GetTempPath(), "radio-api-" + Guid.NewGuid().ToString("N"));
    private int _stationId;
    private long _mediaId;
    private AudioEngine? _audio;
    private DurableWriter? _writer;
    private StationPlayoutService? _service;
    private ApiServer? _api;
    private LogLoader? _loader;

    public ApiServerTests()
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
            var other = new Station { Code = "AUTRE", Name = "Autre radio" };
            db.Stations.AddRange(st, other);
            await db.SaveChangesAsync();
            _stationId = st.Id;
            Directory.CreateDirectory(_mediaDir);
            string path = Path.Combine(_mediaDir, "titre.bin");
            await File.WriteAllBytesAsync(path, Enumerable.Range(0, 100_000).Select(i => (byte)(i % 251)).ToArray());
            var item = new MediaItem { StationId = st.Id, Title = "Titre", Artist = "Artiste", FilePath = path, FilePathHash = RadioDbContext.HashPath(path), DurationMs = 180_000, SearchText = "artiste titre", AutoCueOutMs = 180_000 };
            db.MediaItems.Add(item);
            for (int i = 0; i < 5; i++) db.MediaItems.Add(new MediaItem { StationId = st.Id, Title = "Chanson " + i, Artist = "Groupe", FilePath = $"/m/{i}.flac", FilePathHash = "h" + i, DurationMs = 200_000, SearchText = "groupe chanson " + i });
            await db.SaveChangesAsync();
            _mediaId = item.Id;
        }
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("admin", "Admin", "motdepasse1", UserRole.Admin, true, null));
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        await users.UpsertAsync(new UserUpsertRequest("bloque", "Bloqué", "motdepasse4", UserRole.Host, false, null));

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
            _loader = new LogLoader(Db, scheduling: new SchedulingService(Db));
            var runtime = new StationRuntime
            {
                Service = _service,
                ActionHost = new ServerActionHost(_service, Db),
                LoadNextHour = async ct =>
                {
                    var r = await new Radio.Server.Core.Scheduling.LogLoader(Db).LoadNextHourAsync(_stationId, _service.Store, DateTime.UtcNow, ct);
                    return r.HourStartUtc is null ? (false, "aucune heure planifiée à charger : générez d'abord la programmation") : (true, $"{r.Added} élément(s)");
                },
                // Un seul chargeur pour la station, comme en production (StationHost) : son verrou serialise chargement et regeneration.
                RegenerateLoadedHour = (hourUtc, confirmed, previewToken, by, from, ct) => _loader!
                    .RegenerateLoadedHourAsync(_stationId, _service.Store, hourUtc, () => DateTime.UtcNow, confirmed, previewToken, by, from, ct: ct),
                ReloadLoadedHour = (hourUtc, confirmed, previewToken, keepManual, by, from, ct) => _loader!
                    .ReloadLoadedHourAsync(_stationId, _service.Store, hourUtc, () => DateTime.UtcNow, confirmed, previewToken, keepManual, by, from, ct: ct),
            };
            _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long", WsPeriod: TimeSpan.FromMilliseconds(100)), new ApiContext { Db = Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_mediaDir, "vt"), ServerVersion = "test" });
        }
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        if (_service is not null) await _service.DisposeAsync();
        if (_writer is not null) await _writer.DisposeAsync();
        _audio?.Dispose();
        _database.Dispose();
        try { Directory.Delete(_mediaDir, true); } catch (Exception) { }
    }

    private ApiClient Client() => new(_api!.BaseAddress);

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var c = Client();
        await c.LoginAsync(user, password, "test");
        return c;
    }

    [SkippableFact]
    public async Task Version_and_health_are_public_but_everything_else_needs_contract_and_token()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var raw = new HttpClient { BaseAddress = _api!.BaseAddress };
        (await raw.GetAsync("/api/version")).StatusCode.Should().Be(HttpStatusCode.OK);
        var info = await raw.GetFromJsonAsync<ServerInfoDto>("/api/version", ApiClient.Json);
        info!.Contract.Should().Be(ContractVersion.Full);
        info.Stations.Should().Contain("RADIO");
        (await raw.GetAsync("/api/health")).StatusCode.Should().Be(HttpStatusCode.OK);

        var noContract = await raw.GetAsync("/api/stations");
        noContract.StatusCode.Should().Be(HttpStatusCode.BadRequest, "en-tete de contrat absent");
        raw.DefaultRequestHeaders.Add("X-Radio-Contract", "99.0");
        var old = await raw.GetAsync("/api/stations");
        old.StatusCode.Should().Be(HttpStatusCode.UpgradeRequired);
        var err = await old.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json);
        err!.ServerContract.Should().Be(ContractVersion.Full);
        err.Detail.Should().Contain("mettez à jour");

        var noToken = Client();
        var act = () => noToken.GetAsync<List<StationSummaryDto>>("/api/stations");
        (await act.Should().ThrowAsync<ApiException>()).Which.IsUnauthorized.Should().BeTrue();
    }

    [SkippableFact]
    public async Task Login_roles_station_scope_and_audit()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var bad = Client();
        var actBad = () => bad.LoginAsync("julie", "faux");
        (await actBad.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Unauthorized);
        var actDisabled = () => bad.LoginAsync("bloque", "motdepasse4");
        await actDisabled.Should().ThrowAsync<ApiException>();

        using var julie = await LoginAsync("julie", "motdepasse2");
        julie.User!.Role.Should().Be(UserRole.Host);
        julie.Stations.Select(s => s.Code).Should().Equal(new[] { "RADIO" }, "julie n'a que RADIO");
        (await julie.ResumeAsync(julie.Token!)).Should().BeTrue("un jeton conserve reprend la session");

        // Observateur : lecture oui, commande non.
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        (await visiteur.GetAsync<StationStateDto>("/api/stations/RADIO/state")).StationCode.Should().Be("RADIO");
        var actCmd = () => visiteur.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("PlayNext"));
        (await actCmd.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);
        var actUsers = () => visiteur.GetAsync<List<UserDto>>("/api/users");
        (await actUsers.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        // Station non autorisee pour julie.
        var actScope = () => julie.GetAsync<List<ClockDto>>("/api/stations/AUTRE/clocks");
        (await actScope.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        // Prise forcee : reservee a l'administrateur.
        var force = () => julie.PostAsync<LockResult>("/api/stations/RADIO/control/request", new { clientId = "s1", clientName = "Studio 1", force = true });
        (await force.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(a => a.Action == "login" && a.User == "julie" && a.Success);
        audit.Should().Contain(a => a.Action == "login" && a.User == "julie" && !a.Success, "le mauvais mot de passe est trace");
        audit.Should().Contain(a => a.Action == "control.force" && !a.Success);

        // Administration des comptes.
        var created = await admin.PutAsync<UserDto>("/api/users", new UserUpsertRequest("marc", "Marc", "motdepasse5", UserRole.Programmer, true, new[] { "radio" }));
        created.AllowedStations.Should().Equal("RADIO");
        (await admin.GetAsync<List<UserDto>>("/api/users")).Should().Contain(u => u.Username == "marc");
        var actShort = () => admin.PutAsync<UserDto>("/api/users", new UserUpsertRequest("court", "C", "1234", UserRole.Observer, true, null));
        (await actShort.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);
        (await admin.DeleteAsync<bool>("/api/users/marc")).Should().BeTrue();
    }

    /// <summary>
    /// Gestion des comptes depuis le poste (2026-09-24) : le magasin client traduit 403 / 409 / 400 en francais ; le serveur refuse en 409
    /// la suppression, la retrogradation et la desactivation de son propre compte et du dernier administrateur actif, et audite le refus
    /// comme tel, sans jamais ecrire un mot de passe.
    /// </summary>
    [SkippableFact]
    public async Task Account_rules_are_enforced_by_the_api_with_409_and_audited_without_passwords()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var forbidden = () => new ApiUserAdminStore(visiteur).ListAsync();
        var ex403 = (await forbidden.Should().ThrowAsync<UserAdminException>()).Which;
        ex403.Status.Should().Be(403);
        ex403.Message.Should().Be("Accès refusé : votre compte n'a pas le droit de gérer les comptes.");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var store = new ApiUserAdminStore(admin);
        (await store.ListAsync()).Select(u => u.Username).Should().Contain(new[] { "admin", "julie", "bloque" });

        var selfDelete = () => store.DeleteAsync("admin");
        var ex409 = (await selfDelete.Should().ThrowAsync<UserAdminException>()).Which;
        ex409.Status.Should().Be(409);
        ex409.Message.Should().Be("Opération refusée : Vous ne pouvez pas supprimer votre propre compte.");
        var selfDisable = () => store.UpsertAsync(new UserUpsertRequest("admin", "Admin", null, UserRole.Admin, false, null));
        (await selfDisable.Should().ThrowAsync<UserAdminException>()).Which.Message.Should().Be("Opération refusée : Vous ne pouvez pas désactiver votre propre compte.");
        var tooShort = () => store.UpsertAsync(new UserUpsertRequest("court", "Court", "1234", UserRole.Observer, true, null));
        (await tooShort.Should().ThrowAsync<UserAdminException>()).Which.Message.Should().Be("Requête refusée par le serveur : Mot de passe de 8 caractères minimum pour un nouveau compte.");

        // Un second administrateur peut retrograder le premier ; il devient alors le dernier administrateur actif, intouchable.
        (await store.UpsertAsync(new UserUpsertRequest("admin2", "Second", "motdepasse9", UserRole.Admin, true, null))).Role.Should().Be(UserRole.Admin);
        using var admin2 = await LoginAsync("admin2", "motdepasse9");
        var store2 = new ApiUserAdminStore(admin2);
        (await store2.UpsertAsync(new UserUpsertRequest("admin", "Admin", null, UserRole.Programmer, true, null))).Role.Should().Be(UserRole.Programmer);
        var lastDemote = () => store2.UpsertAsync(new UserUpsertRequest("admin2", "Second", null, UserRole.Host, true, null));
        (await lastDemote.Should().ThrowAsync<UserAdminException>()).Which.Message.Should().Be("Opération refusée : Vous ne pouvez pas changer vos propres droits : demandez-le à un autre compte.");
        (await store2.UpsertAsync(new UserUpsertRequest("admin", "Admin", null, UserRole.Admin, true, null))).Role.Should().Be(UserRole.Admin);
        (await store.UpsertAsync(new UserUpsertRequest("admin2", "Second", null, UserRole.Admin, false, null))).IsEnabled.Should().BeFalse("un autre administrateur actif reste");
        // Un compte desactive n'a plus aucun droit, son jeton encore valide compris : il ne touche plus a rien (contrat 1.21). Le dernier super administrateur : LastSuperAdminTests.
        var lastAdmin = () => store2.UpsertAsync(new UserUpsertRequest("admin", "Admin", null, UserRole.Admin, false, null));
        (await lastAdmin.Should().ThrowAsync<UserAdminException>()).Which.Status.Should().Be(403);
        var lastDelete = () => store2.DeleteAsync("admin");
        (await lastDelete.Should().ThrowAsync<UserAdminException>()).Which.Status.Should().Be(403);
        (await store.DeleteAsync("admin2")).Should().BeTrue("un administrateur desactive se supprime");

        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(a => a.Action == "user.delete" && a.User == "admin" && a.Details == "admin" && !a.Success, "le refus est audite comme tel");
        audit.Should().Contain(a => a.Action == "user.delete" && a.User == "admin" && a.Details == "admin2" && a.Success);
        audit.Should().Contain(a => a.Action == "user.upsert" && a.User == "admin" && a.Success && a.Details == "admin2 : création ; super administrateur : non → oui ; mot de passe modifié");
        audit.Should().Contain(a => a.Action == "user.upsert" && a.User == "admin" && !a.Success && a.Details!.StartsWith("admin désactivé"));
        audit.Should().NotContain(a => a.Details != null && (a.Details.Contains("motdepasse9") || a.Details.Contains("1234")), "jamais de mot de passe dans l'audit");
    }

    [SkippableFact]
    public async Task Station_link_state_heartbeat_control_and_asrun_go_through_the_api()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        var state = await link.GetStateAsync();
        state.StationId.Should().Be(_stationId);
        var hb = await link.HeartbeatAsync(new HeartbeatRequest(_stationId, "studio-1", "Studio 1", false, null, ContractVersion.Major));
        hb.Accepted.Should().BeTrue();
        var lockResult = await link.RequestControlAsync("studio-1", "Studio 1", false);
        lockResult.Granted.Should().BeTrue(lockResult.Message);
        (await link.GetStateAsync()).Lock.HolderKind.Should().Be(LockHolderKind.Client);
        // Un studio tient l'antenne : les commandes d'antenne de la telecommande sont refusees, pas l'edition de playlist.
        var refused = await link.CommandAsync(new AirCommandDto("PlayNext"));
        refused.Accepted.Should().BeFalse();
        refused.Message.Should().Contain("Studio 1");
        (await link.PushAsRunAsync(new[] { new AsRunDto("k1", _mediaId, null, ItemKind.Music, "Titre", "Artiste", DateTime.UtcNow.AddMinutes(-3), DateTime.UtcNow, 180_000, "client", "Studio 1", null, 95, 97) })).Should().Be(1);
        (await link.ReleaseControlAsync("studio-1", lockResult.Token!.Value)).Should().BeTrue();
        using (var db = Db())
        {
            var stored = await db.AsRun.SingleAsync(a => a.ClientKey == "k1");
            (stored.ListenersStart, stored.ListenersEnd).Should().Be((95, 97), "auditeurs pousses par le studio (ADR-0031)");
        }

        // Le verrou rendu, le serveur reprend l'antenne a son prochain tour et repasse en AUTO : l'attendre, sinon cette reprise peut defaire le mode pose plus bas.
        for (int i = 0; i < 100 && (await link.GetStateAsync()).Lock.HolderKind != LockHolderKind.Server; i++) await Task.Delay(100);
        await Task.Delay(300);

        // Telecommande : insertion puis commandes acceptees par le serveur (verrou libre).
        var inserted = await link.CommandAsync(new AirCommandDto("Insert", MediaItemId: _mediaId, Position: 2));
        inserted.Accepted.Should().BeTrue(inserted.Message);
        inserted.State!.Playlist.Should().ContainSingle(e => e.MediaItemId == _mediaId);
        var mode = await link.CommandAsync(new AirCommandDto("SetMode", Mode: (int)PlayoutMode.Assist));
        mode.Accepted.Should().BeTrue();
        mode.State!.Mode.Should().Be((int)PlayoutMode.Assist);
        var unknown = await link.CommandAsync(new AirCommandDto("Teleport"));
        unknown.Accepted.Should().BeFalse();
        var notOnAir = await link.CommandAsync(new AirCommandDto("StopEntry", EntryId: 987_654));
        notOnAir.Accepted.Should().BeFalse("STOP de deck : seulement une ligne a l'antenne");
        notOnAir.Message.Should().Contain("antenne");
        var noHour = await link.CommandAsync(new AirCommandDto("LoadNextHour"));
        noHour.Accepted.Should().BeFalse("rien de planifie dans ce test : le serveur le dit au lieu de ne rien faire");
        noHour.Message.Should().Contain("aucune heure");
        var health = await link.HealthAsync();
        health.Status.Should().Be(HealthStatus.Ok);
    }

    [SkippableFact]
    public async Task WebSocket_pushes_the_state_immediately_and_on_change()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        var states = new List<StationStateDto>();
        var first = new TaskCompletionSource<StationStateDto>();
        link.StateReceived += s => { lock (states) states.Add(s); first.TrySetResult(s); };
        link.StartWebSocket();
        var initial = await first.Task.WaitAsync(TimeSpan.FromSeconds(10));
        initial.StationCode.Should().Be("RADIO");
        link.IsWebSocketConnected.Should().BeTrue();
        int before = states.Count;
        await link.CommandAsync(new AirCommandDto("SetMode", Mode: (int)PlayoutMode.Live));
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (sw.Elapsed < TimeSpan.FromSeconds(5)) { lock (states) if (states.Count > before && states[^1].Mode == (int)PlayoutMode.Live) break; await Task.Delay(50); }
        lock (states) states[^1].Mode.Should().Be((int)PlayoutMode.Live, "le changement de mode est pousse");
        link.LastState!.Mode.Should().Be((int)PlayoutMode.Live);
    }

    [SkippableFact]
    public async Task WebSocket_sends_the_sync_versions_on_connect_then_the_domains_changed_elsewhere()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        using var prog = await LoginAsync("prog", "motdepasse6");
        await using var link = new HttpStationLink(julie, "RADIO");
        var syncs = new List<SyncVersionsDto>();
        link.EventReceived += (type, data) =>
        {
            if (type != "sync") return;
            var v = System.Text.Json.JsonSerializer.Deserialize<SyncVersionsDto>(data.GetRawText(), ApiClient.Json);
            if (v is not null) lock (syncs) syncs.Add(v);
        };
        async Task<SyncVersionsDto> NextAsync(int count)
        {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            while (sw.Elapsed < TimeSpan.FromSeconds(10)) { lock (syncs) if (syncs.Count >= count) return syncs[count - 1]; await Task.Delay(25); }
            throw new TimeoutException($"message « sync » n°{count} non recu");
        }
        link.StartWebSocket();
        var full = await NextAsync(1);
        full.Full.Should().BeTrue("versions completes a l'ouverture : le poste compare avec ce qu'il connait");
        full.Versions.Keys.Should().BeEquivalentTo(SyncDomains.All);
        long categories = full.Versions[SyncDomains.Categories];

        // Un programmateur cree une categorie par l'API (un autre poste) : le WebSocket le pousse, regroupe, en moins d'une seconde environ.
        var sw = System.Diagnostics.Stopwatch.StartNew();
        await prog.PostAsync<CategoryDto>("/api/stations/RADIO/categories", new CategoryCreateRequest("SYNC", "Synchronisée"));
        var pushed = await NextAsync(2);
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(3));
        pushed.Full.Should().BeFalse();
        pushed.Versions.Should().ContainKey(SyncDomains.Categories).WhoseValue.Should().Be(categories + 1);
        pushed.Versions.Should().NotContainKey(SyncDomains.Clocks, "seuls les domaines changes partent");
        (await julie.GetAsync<SyncVersionsDto>("/api/stations/RADIO/sync")).Versions[SyncDomains.Categories].Should().Be(categories + 1);
    }

    [SkippableFact]
    public async Task Media_search_file_download_with_range_and_cue_editing()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var julie = await LoginAsync("julie", "motdepasse2");
        var found = await julie.GetAsync<List<MediaItemDto>>("/api/stations/RADIO/media/search?q=chanson&take=3");
        found.Should().HaveCount(3);
        found.Should().OnlyContain(m => m.Artist == "Groupe");

        string local = Path.Combine(_mediaDir, "dl.bin");
        await julie.DownloadMediaAsync(_mediaId, local);
        (await File.ReadAllBytesAsync(local)).Should().Equal(await File.ReadAllBytesAsync(Path.Combine(_mediaDir, "titre.bin")));
        using var http = new HttpClient { BaseAddress = _api!.BaseAddress };
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        http.DefaultRequestHeaders.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue("Bearer", julie.Token);
        var req = new HttpRequestMessage(HttpMethod.Get, $"/api/media/{_mediaId}/file");
        req.Headers.Range = new System.Net.Http.Headers.RangeHeaderValue(1000, 1999);
        var partial = await http.SendAsync(req);
        partial.StatusCode.Should().Be(HttpStatusCode.PartialContent, "le cache local reprend un telechargement interrompu");
        (await partial.Content.ReadAsByteArrayAsync()).Should().HaveCount(1000);

        var cueStore = new ApiCueStore(julie);
        var cue = await cueStore.GetAsync(_mediaId);
        cue!.Title.Should().Be("Titre");
        var saved = await cueStore.SaveAsync(_mediaId, new ManualCuesDto(500, 170_000, 12_000, 160_000, 168_000, null, null, null));
        saved.Effective.CueInMs.Should().Be(500);
        var actBad = () => cueStore.SaveAsync(_mediaId, new ManualCuesDto(170_000, 500, null, null, null, null, null, null));
        (await actBad.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);
        (await cueStore.GetAsync(999_999)).Should().BeNull();

        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var actForbidden = () => new ApiCueStore(visiteur).SaveAsync(_mediaId, new ManualCuesDto(0, null, null, null, null, null, null, null));
        (await actForbidden.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);
    }

    [SkippableFact]
    public async Task Programming_and_cartwall_stores_work_over_the_api()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        using var admin = await LoginAsync("admin", "motdepasse1");
        var scheduling = new Radio.Server.Core.Scheduling.SchedulingService(Db);
        await scheduling.CreateDefaultProgrammingAsync(_stationId);
        var logStore = new ApiLogStore(admin, "RADIO");
        var from = new DateTime(2026, 9, 22, 0, 0, 0, DateTimeKind.Utc);
        var report = await logStore.GenerateAsync(_stationId, from, from.AddHours(2), true);
        report.HoursGenerated.Should().Be(2);
        var hours = await logStore.GetHoursAsync(_stationId, from, from.AddHours(2));
        hours.Should().HaveCount(2);
        var entry = hours[0].Entries[1];
        var after = await logStore.ReplaceEntryAsync(_stationId, entry.Id);
        after.Entries[1].Id.Should().NotBe(entry.Id);
        var removed = await logStore.RemoveEntryAsync(_stationId, after.Entries[2].Id);
        removed.Entries.Should().HaveCount(after.Entries.Count - 1);

        var cartStore = new ApiCartwallStore(admin, "RADIO", Path.Combine(_mediaDir, "cache"));
        var layout = await cartStore.LoadAsync(_stationId);
        layout.Pages[0].Name = "API";
        await cartStore.SaveAsync(_stationId, layout);
        (await cartStore.LoadAsync(_stationId)).Pages[0].Name.Should().Be("API");

        using var julie = await LoginAsync("julie", "motdepasse2");
        var actProg = () => new ApiLogStore(julie, "RADIO").GenerateAsync(_stationId, from, from.AddHours(1), true);
        (await actProg.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden, "generer est reserve au programmateur");
    }

    [SkippableFact]
    public async Task Free_voice_tracks_go_through_the_api_before_a_line_and_over_a_line()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        // Complement ADR-0014 du 2026-10-01 : voix avant une ligne d'une heure planifiee, voix posee pendant une ligne, roles et refus.
        var scheduling = new Radio.Server.Core.Scheduling.SchedulingService(Db);
        await scheduling.CreateDefaultProgrammingAsync(_stationId);
        var from = new DateTime(2026, 10, 5, 8, 0, 0, DateTimeKind.Utc);
        (await scheduling.GenerateAsync(_stationId, from, from.AddHours(1))).HoursGenerated.Should().Be(1);
        var hour = (await scheduling.GetHourAsync(_stationId, from))!;
        var target = hour.Entries[2];
        using var julie = await LoginAsync("julie", "motdepasse2");
        string wav = Path.Combine(_mediaDir, "prise.wav");
        TestAudio.WriteWav(wav, 2, 0.2f);

        async Task<VoiceTrackPlacementDto> Upload(RegisterVoiceTrackRequest req)
        {
            await using var f = File.OpenRead(wav);
            return await julie.PostMultipartAsync<VoiceTrackPlacementDto>("/api/stations/RADIO/voicetracks", System.Text.Json.JsonSerializer.Serialize(req, ApiClient.Json), "prise.wav", f);
        }
        var cues = new CuePointsDto(0, 2000, null, null, 1500, null, 0, 0);

        // Avant la ligne, avec la baisse sous la voix (animateur).
        var before = await Upload(new RegisterVoiceTrackRequest(0, "prise.wav", 2000, cues, null, null, null, null, "", DateTime.UtcNow, "VT : avant",
            LogEntryIdAfter: target.Id, Duck: new VoiceDuckDto(-10, 300, 600)));
        before.Hour!.Entries[2].Kind.Should().Be(ItemKind.Voicetrack);
        before.Hour.Entries[2].Duck.Should().Be(new VoiceDuckDto(-10, 300, 600));
        before.Hour.Entries[3].Id.Should().Be(target.Id);
        before.Hour.EditedBy.Should().Be("julie");

        // Pendant la ligne : le WAV seul, puis la pose (le chemin serveur fait foi).
        var alone = await Upload(new RegisterVoiceTrackRequest(0, "prise.wav", 2000, cues with { SegueMs = null }, null, null, null, null, "", DateTime.UtcNow, "VT : pendant"));
        alone.Hour.Should().BeNull();
        var overlay = new VoiceOverlayDto(alone.Track.MediaItemId, @"C:\poste\prise.wav", "", 0, 0, 2000, 60_000, -12, 400, 800, 1.5);
        var posed = await julie.PutAsync<LogHourDto>($"/api/stations/RADIO/log/entries/{target.Id}/overlay", overlay);
        var line = posed.Entries.Single(e => e.Id == target.Id);
        line.Overlay!.FilePath.Should().Be(alone.Track.FilePath);
        line.Overlay.OffsetMs.Should().Be(60_000);
        line.AirLengthMs.Should().Be(target.AirLengthMs);
        posed.PlannedMs.Should().Be(before.Hour.PlannedMs, "une voix posee n'ajoute aucun temps d'antenne");

        // Lecture seule : refus. Pas un voice track : 400. Heure chargee : 409.
        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var observer = () => visiteur.PutAsync<LogHourDto>($"/api/stations/RADIO/log/entries/{target.Id}/overlay", overlay);
        (await observer.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);
        var notVt = () => julie.PutAsync<LogHourDto>($"/api/stations/RADIO/log/entries/{target.Id}/overlay", overlay with { MediaItemId = _mediaId });
        (await notVt.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);

        var removed = await julie.DeleteAsync<LogHourDto>($"/api/stations/RADIO/log/entries/{target.Id}/overlay");
        removed.Entries.Single(e => e.Id == target.Id).Overlay.Should().BeNull();
        using (var db = Db())
        {
            (await db.LogHours.SingleAsync(h => h.StationId == _stationId && h.HourStartUtc == from)).State = 1;
            await db.SaveChangesAsync();
            (await db.Audit.CountAsync(a => a.Action == "log.overlay" || a.Action == "log.overlay.remove")).Should().Be(2);
        }
        var locked = () => julie.PutAsync<LogHourDto>($"/api/stations/RADIO/log/entries/{target.Id}/overlay", overlay);
        (await locked.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Conflict);

        // Playlist d'antenne : commandes SetOverlay / ClearOverlay (le fichier est resolu sur la mediatheque du serveur).
        var playlist = _service!.Store.Playlist;
        var host = playlist.Append(new PlaylistEntry { Title = "Hôte", Artist = "A", Kind = ItemKind.Music, FilePath = "/m/0.flac", DurationMs = 200_000, Cues = new CuePointsDto(0, 200_000, null, null, 196_000, null, null, 0) });
        var set = await julie.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("SetOverlay", host.Id, Overlay: overlay with { OffsetMs = 30_000 }));
        set.Accepted.Should().BeTrue(set.Message);
        set.State!.Playlist.Single(e => e.Id == host.Id).Overlay!.FilePath.Should().Be(alone.Track.FilePath);
        var clear = await julie.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("ClearOverlay", host.Id));
        clear.Accepted.Should().BeTrue();
        clear.State!.Playlist.Single(e => e.Id == host.Id).Overlay.Should().BeNull();
        var bad = await julie.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("SetOverlay", host.Id, Overlay: overlay with { MediaItemId = _mediaId }));
        bad.Accepted.Should().BeFalse();
        bad.Message.Should().Contain("n'est pas un voice track");
    }

    [SkippableFact]
    public async Task Media_upload_trash_and_restore_go_through_the_api_media_store()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        // Une categorie et sa racine de stockage (ajoutees ici : la programmation par defaut des autres tests ne doit pas les voir).
        int classiquesId;
        string classiquesRoot = Path.Combine(_mediaDir, "classiques");
        Directory.CreateDirectory(classiquesRoot);
        using (var db = Db())
        {
            var classiques = new Category { StationId = _stationId, Code = "CLASSIQUES", Name = "Classiques", Kind = ItemKind.Music };
            db.Categories.Add(classiques);
            await db.SaveChangesAsync();
            classiquesId = classiques.Id;
            db.ScanRoots.Add(new ScanRoot { StationId = _stationId, Path = classiquesRoot, DefaultKind = ItemKind.Music, DefaultCategoryId = classiques.Id });
            await db.SaveChangesAsync();
        }
        string local = Path.Combine(_mediaDir, "Angele - Bruxelles.wav");
        TestAudio.WriteWav(local, 2, 0.3f);

        // Un animateur (Host) ne peut ni ajouter ni jeter.
        using var julie = await LoginAsync("julie", "motdepasse2");
        var hostStore = new ApiMediaStore(julie, "RADIO");
        hostStore.CanUpload.Should().BeFalse();
        var actUpload = () => hostStore.UploadAsync(local, new MediaUploadRequest(classiquesId, "", 0));
        (await actUpload.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);
        var actTrash = () => hostStore.DisableAsync(_mediaId);
        (await actTrash.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        // Le programmateur envoie le fichier en flux, avec la progression (rapports pris de facon synchrone : Progress<T> les reordonne sur le pool).
        using var prog = await LoginAsync("prog", "motdepasse6");
        var store = new ApiMediaStore(prog, "RADIO");
        store.CanUpload.Should().BeTrue();
        var progress = new SyncProgress();
        var result = await store.UploadAsync(local, new MediaUploadRequest(classiquesId, "", 0, KeepFileTags: false, Title: "Bruxelles je t'aime", Artist: "Angèle"), progress);
        result.Created.Should().BeTrue();
        result.StoredPath.Should().Be(Path.Combine(classiquesRoot, "Angele - Bruxelles.wav"));
        File.Exists(result.StoredPath).Should().BeTrue();
        result.Item.Title.Should().Be("Bruxelles je t'aime");
        result.Item.Artist.Should().Be("Angèle");
        result.Item.CategoryId.Should().Be(classiquesId);
        result.Item.DurationMs.Should().BeInRange(1900, 2100, "analyse faite a la reception");
        result.Item.Comment.Should().Contain("Ajouté depuis le poste par prog");
        progress.Steps.Should().NotBeEmpty().And.BeInAscendingOrder();
        progress.Steps[^1].Should().Be(1d);
        (await store.DetailAsync(result.Item.Id))!.FilePath.Should().Be(result.StoredPath);

        // Meme contenu renvoye : pas de doublon.
        var again = await store.UploadAsync(local, new MediaUploadRequest(classiquesId, "encore.wav", 0));
        again.Created.Should().BeFalse();
        again.Item.Id.Should().Be(result.Item.Id);
        again.Warning.Should().Contain("déjà présent");
        Directory.GetFiles(classiquesRoot).Should().ContainSingle();

        // Requetes refusees : categorie inconnue -> 400 explicite.
        var badCat = () => store.UploadAsync(local, new MediaUploadRequest(99_999, "x.wav", 0));
        (await badCat.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);

        // Ancienne corbeille (DELETE, gardee pour les postes de moins de 1.24) : la fiche sort des pages par defaut, revient sous « trash », puis est remise en diffusion.
        long id = result.Item.Id;
        (await store.DisableAsync(id)).Should().BeTrue();
        (await store.DisableAsync(id)).Should().BeFalse("deja a la corbeille");
        File.Exists(result.StoredPath).Should().BeTrue("DELETE ne supprime jamais le fichier");
        (await store.PageAsync(new MediaQueryDto(CategoryId: classiquesId))).Items.Should().BeEmpty();
        (await store.PageAsync(new MediaQueryDto(Filter: "trash"))).Items.Should().ContainSingle(i => i.Id == id);
        (await store.TreeAsync()).Nodes.Should().Contain(n => n.Key == "trash" && n.Count == 1);
        (await store.RestoreAsync(id)).Should().BeTrue();
        (await store.RestoreAsync(id)).Should().BeFalse("deja actif");
        (await store.PageAsync(new MediaQueryDto(CategoryId: classiquesId))).Items.Should().ContainSingle(i => i.Id == id);
        var actWrongStation = () => store.DisableAsync(999_999);
        (await actWrongStation.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.NotFound);

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(a => a.Action == "media.upload" && a.User == "prog" && a.Success && a.Details!.Contains("créé"));
        audit.Should().Contain(a => a.Action == "media.upload" && a.User == "prog" && !a.Success, "la categorie inconnue est tracee comme refus");
        audit.Should().Contain(a => a.Action == "media.trash" && a.User == "prog" && a.Success);
        audit.Should().Contain(a => a.Action == "media.restore" && a.User == "prog" && a.Success);
    }

    [SkippableFact]
    public async Task Media_delete_previews_then_deletes_for_good_and_an_older_poste_still_only_puts_items_out_of_rotation()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        string root = Path.Combine(_mediaDir, "suppression");
        Directory.CreateDirectory(root);
        string pathA = Path.Combine(root, "a.mp3"), pathB = Path.Combine(root, "b.mp3");
        long a, b;
        using (var db = Db())
        {
            db.ScanRoots.Add(new ScanRoot { StationId = _stationId, Path = root });
            var ma = new MediaItem { StationId = _stationId, Title = "Effacé", Artist = "Groupe A", FilePath = pathA, FilePathHash = RadioDbContext.HashPath(pathA), DurationMs = 100_000, SearchText = "groupe a efface" };
            var mb = new MediaItem { StationId = _stationId, Title = "Gardé", Artist = "Groupe B", FilePath = pathB, FilePathHash = RadioDbContext.HashPath(pathB), DurationMs = 100_000, SearchText = "groupe b garde" };
            db.MediaItems.AddRange(ma, mb);
            await db.SaveChangesAsync();
            a = ma.Id; b = mb.Id;
        }
        await File.WriteAllBytesAsync(pathA, new byte[] { 1, 2, 3 });
        await File.WriteAllBytesAsync(pathB, new byte[] { 4, 5, 6 });
        const string route = "/api/stations/RADIO/media/delete";

        // Un animateur n'a pas le droit de supprimer.
        using var julie = await LoginAsync("julie", "motdepasse2");
        var refused = () => julie.PostAsync<MediaDeleteResultDto>(route, new MediaDeleteRequest(new[] { a }, Confirmed: true));
        (await refused.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        // Le programmateur : apercu sans ecriture, puis la demande confirmee supprime la fiche et le fichier.
        using var prog = await LoginAsync("prog", "motdepasse6");
        var preview = await prog.PostAsync<MediaDeleteResultDto>(route, new MediaDeleteRequest(new[] { a }));
        preview.Applied.Should().BeFalse();
        preview.ConfirmQuestion.Should().Be("Supprimer « Groupe A — Effacé » ?");
        File.Exists(pathA).Should().BeTrue();
        var done = await prog.PostAsync<MediaDeleteResultDto>(route, new MediaDeleteRequest(new[] { a }, Confirmed: true));
        done.Applied.Should().BeTrue();
        done.Deleted.Should().ContainSingle().Which.File.Should().Be(MediaFileOutcome.Deleted);
        File.Exists(pathA).Should().BeFalse();
        var gone = () => prog.GetAsync<MediaDetailDto>($"/api/media/{a}/detail");
        (await gone.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.NotFound);
        var empty = () => prog.PostAsync<MediaDeleteResultDto>(route, new MediaDeleteRequest(Array.Empty<long>(), Confirmed: true));
        (await empty.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);

        // Un poste de contrat 1.23 qui « supprime » garde son ancien geste, reversible : la fiche passe hors diffusion, le fichier reste.
        using var oldPoste = new HttpClient { BaseAddress = _api!.BaseAddress };
        oldPoste.DefaultRequestHeaders.Add("X-Radio-Contract", "1.23");
        oldPoste.DefaultRequestHeaders.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue("Bearer", prog.Token);
        var answer = await oldPoste.DeleteAsync($"/api/stations/RADIO/media/{b}");
        answer.StatusCode.Should().Be(HttpStatusCode.OK);
        (await answer.Content.ReadFromJsonAsync<bool>()).Should().BeTrue();
        File.Exists(pathB).Should().BeTrue("un ancien poste ne declenche jamais de suppression definitive");
        using (var db = Db())
        {
            var kept = await db.MediaItems.AsNoTracking().SingleAsync(m => m.Id == b);
            kept.IsEnabled.Should().BeFalse();
        }
        (await oldPoste.PostAsJsonAsync($"/api/stations/RADIO/media/{b}/restore", new { })).StatusCode.Should().Be(HttpStatusCode.OK);
        using (var db = Db()) (await db.MediaItems.AsNoTracking().SingleAsync(m => m.Id == b)).IsEnabled.Should().BeTrue("remis en diffusion");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(x => x.Action == "media.delete" && x.User == "prog" && x.Success && x.Details!.Contains("Groupe A — Effacé") && x.Details.Contains(pathA));
        audit.Should().Contain(x => x.Action == "media.trash" && x.Details!.Contains("Groupe B") && x.Details.Contains("1.23"));
    }

    [SkippableFact]
    public async Task Clear_played_and_clear_pending_commands_follow_roles_and_are_audited()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        // Historique et suite fabriques directement dans la playlist du serveur (meme processus) : deux lignes passees, une a venir.
        var playlist = _service!.Store.Playlist;
        var now = DateTime.UtcNow;
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        playlist.Append(new PlaylistEntry { Title = "Passé 1", Artist = "A", FilePath = "/m/p1.flac", DurationMs = 180_000, Cues = cues, Status = EntryStatus.Played, StartedAtUtc = now.AddMinutes(-6), EndedAtUtc = now.AddMinutes(-3) });
        playlist.Append(new PlaylistEntry { Title = "Passé 2", Artist = "A", FilePath = "/m/p2.flac", DurationMs = 180_000, Cues = cues, Status = EntryStatus.Skipped, EndedAtUtc = now.AddMinutes(-1) });
        playlist.Append(new PlaylistEntry { Title = "À venir", Artist = "A", FilePath = "/m/q.flac", DurationMs = 180_000, Cues = cues });

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        var cleared = await link.CommandAsync(new AirCommandDto("ClearPlayed"));
        cleared.Accepted.Should().BeTrue(cleared.Message);
        cleared.Message.Should().Contain("2 élément(s) joué(s) retiré(s)");
        cleared.State!.Playlist.Should().OnlyContain(e => e.Status < 3, "seules les lignes passees partent");
        cleared.State.Playlist.Should().ContainSingle(e => e.Title == "À venir");

        // Vider la playlist engage la grille : reserve au programmateur, l'animateur est refuse et le refus est trace.
        var actHost = () => julie.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("ClearPending"));
        (await actHost.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        using var prog = await LoginAsync("prog", "motdepasse6");
        await using var progLink = new HttpStationLink(prog, "RADIO");
        var emptied = await progLink.CommandAsync(new AirCommandDto("ClearPending"));
        emptied.Accepted.Should().BeTrue(emptied.Message);
        emptied.Message.Should().Contain("catégorie de secours", "la station est en AUTO : l'anti-silence prendra le relais");
        emptied.State!.Playlist.Should().NotContain(e => e.Status < 3);
        (await progLink.CommandAsync(new AirCommandDto("ClearPending"))).Message.Should().Contain("plus rien à venir");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(a => a.Action == "air.ClearPlayed" && a.User == "julie" && a.Success);
        audit.Should().Contain(a => a.Action == "air.ClearPending" && a.User == "julie" && !a.Success);
        audit.Should().Contain(a => a.Action == "air.ClearPending" && a.User == "prog" && a.Success);
    }

    [SkippableFact]
    public async Task Live_edits_of_the_air_playlist_are_guarded_and_audited_by_name()
    {
        // Gardes du direct (complement ADR-0008 du 2026-11-15) : heure fixe immobile, ecran jamais coupe, retrait lointain permis,
        // audit qui nomme la ligne (et l'ecran et la campagne d'un spot).
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        PlaylistEntry Line(string title, ItemKind kind = ItemKind.Music, string? screen = null, string? note = null, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null)
            => new() { Title = title, Artist = "Artiste", Kind = kind, FilePath = "/m/" + title + ".flac", DurationMs = 180_000, Cues = cues, Screen = screen, Note = note, Timing = timing, FixedTimeUtc = fixedAt };
        var a = playlist.Append(Line("Titre A"));
        var top = playlist.Append(Line("Top horaire", timing: EntryTiming.Hard, fixedAt: DateTime.UtcNow.AddHours(2)));
        var spot1 = playlist.Append(Line("Spot Un", ItemKind.Ad, "Écran pub H15", "PUB · Campagne Exemple"));
        var spot2 = playlist.Append(Line("Spot Deux", ItemKind.Ad, "Écran pub H15", "PUB · Autre campagne"));
        var b = playlist.Append(Line("Titre B"));
        var far = playlist.Append(Line("Titre lointain"));
        List<string> Titles() => playlist.Snapshot().Select(e => e.Title).ToList();

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");

        // Automation arretee : les heures fixes ne sont pas tirees, la place du top n'est pas gardee ici (voir le test suivant, automation en marche).
        Titles().Should().Equal("Titre A", "Top horaire", "Spot Un", "Spot Deux", "Titre B", "Titre lointain");

        // B remonte entre les deux spots : ramene avant l'ecran, jamais au milieu.
        var snapped = await link.CommandAsync(new AirCommandDto("Move", b.Id, Index: 3));
        snapped.Accepted.Should().BeTrue(snapped.Message);
        snapped.Message.Should().Be("ramené au bord de l'écran « Écran pub H15 » : un écran ne se coupe pas");
        Titles().Should().Equal("Titre A", "Top horaire", "Titre B", "Spot Un", "Spot Deux", "Titre lointain");

        (await link.CommandAsync(new AirCommandDto("Remove", far.Id))).Accepted.Should().BeTrue("non-régression : une ligne lointaine se retire");
        (await link.CommandAsync(new AirCommandDto("Remove", spot1.Id))).Accepted.Should().BeTrue();
        (await link.CommandAsync(new AirCommandDto("Insert", Index: 1, MediaItemId: _mediaId))).Accepted.Should().BeTrue();
        Titles().Should().Equal("Titre A", "Titre", "Top horaire", "Titre B", "Spot Deux");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(x => x.Action == "air.Remove" && x.Success
            && x.Details == $"Retrait de « Spot Un » de Artiste (spot) · écran « Écran pub H15 » · campagne « Campagne Exemple » · ligne n° {spot1.Id}");
        audit.Should().Contain(x => x.Action == "air.Remove" && x.Success && x.Details == $"Retrait de « Titre lointain » de Artiste (musique) · ligne n° {far.Id}");
        audit.Should().Contain(x => x.Action == "air.Move" && x.Success
            && x.Details == $"Déplacement de « Titre B » de Artiste (musique) · ligne n° {b.Id}, avant « Spot Un » — ramené au bord de l'écran « Écran pub H15 » : un écran ne se coupe pas");
        audit.Should().Contain(x => x.Action == "air.Insert" && x.Success && x.Details!.StartsWith("Insertion de « Titre » de Artiste (musique) · ligne n° ") && x.Details.EndsWith(", avant « Top horaire »"));
    }

    /// <summary>
    /// Insertion depuis un poste (complement ADR-0008 du 2026-11-15, gardes de l'insertion) : au milieu d'un ecran, elle passe apres l'ecran ;
    /// devant l'ecran ou loin, l'index demande est garde ; l'audit dit le recalage.
    /// </summary>
    [SkippableFact]
    public async Task Recycling_never_drops_the_copy_between_two_spots_of_a_started_screen()
    {
        // Recycle = insertion d'un operateur au premier rang a venir (complement ADR-0008 du 2026-11-15) : Spot Un joue, Spot Deux attend,
        // la copie passe apres l'ecran.
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        var old = playlist.Append(new PlaylistEntry { Title = "Ancien", Artist = "Artiste", FilePath = "/m/ancien.flac", DurationMs = 180_000, Cues = cues, Status = EntryStatus.Played });
        playlist.Append(new PlaylistEntry { Title = "Spot Un", Artist = "Artiste", Kind = ItemKind.Ad, FilePath = "/m/s1.flac", DurationMs = 30_000, Cues = cues, Screen = "Écran pub H15", Status = EntryStatus.Playing });
        playlist.Append(new PlaylistEntry { Title = "Spot Deux", Artist = "Artiste", Kind = ItemKind.Ad, FilePath = "/m/s2.flac", DurationMs = 30_000, Cues = cues, Screen = "Écran pub H15" });
        playlist.Append(new PlaylistEntry { Title = "Titre B", Artist = "Artiste", FilePath = "/m/b.flac", DurationMs = 180_000, Cues = cues });

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        var recycled = await link.CommandAsync(new AirCommandDto("Recycle", old.Id));
        recycled.Accepted.Should().BeTrue(recycled.Message);
        recycled.Message.Should().Be("placé après l'écran « Écran pub H15 » : un écran ne se coupe pas");
        playlist.Snapshot().Select(e => e.Title).Should().Equal("Ancien", "Spot Un", "Spot Deux", "Ancien", "Titre B");
        long copyId = playlist.Snapshot()[3].Id;
        (await link.CommandAsync(new AirCommandDto("Recycle", old.Id + 2))).Message.Should().Be("seul un élément déjà joué peut être recyclé");

        // L'audit nomme la ligne recyclee et dit ou la copie est allee (complement ADR-0008 du 2026-11-16).
        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(x => x.Action == "air.Recycle" && x.Success
            && x.Details == $"Recyclage de « Ancien » de Artiste (musique) · ligne n° {old.Id}, copie ligne n° {copyId}, avant « Titre B » — placé après l'écran « Écran pub H15 » : un écran ne se coupe pas");
        audit.Should().Contain(x => x.Action == "air.Recycle" && !x.Success && x.Details!.StartsWith($"Recyclage de « Spot Deux »") && x.Details.EndsWith("— refusé : seul un élément déjà joué peut être recyclé"));
    }

    [SkippableFact]
    public async Task A_voice_track_is_refused_in_the_middle_of_a_screen_and_posed_in_front_of_it()
    {
        // Voix posee par un operateur dans la playlist d'antenne (complement ADR-0008 du 2026-11-16) : liee a sa voisine, elle n'est pas
        // recalee ; au milieu d'un ecran, refus (409) avec sa raison, rien d'insere ; devant l'ecran, posee.
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        playlist.Append(new PlaylistEntry { Title = "Titre A", Artist = "Artiste", FilePath = "/m/a.flac", DurationMs = 180_000, Cues = cues });
        var spot1 = playlist.Append(new PlaylistEntry { Title = "Spot Un", Artist = "Artiste", Kind = ItemKind.Ad, FilePath = "/m/s1.flac", DurationMs = 30_000, Cues = cues, Screen = "Écran pub H15" });
        var spot2 = playlist.Append(new PlaylistEntry { Title = "Spot Deux", Artist = "Artiste", Kind = ItemKind.Ad, FilePath = "/m/s2.flac", DurationMs = 30_000, Cues = cues, Screen = "Écran pub H15" });
        using var julie = await LoginAsync("julie", "motdepasse2");
        string wav = Path.Combine(_mediaDir, "voix.wav");
        TestAudio.WriteWav(wav, 2, 0.2f);
        var vtCues = new CuePointsDto(0, 2000, null, null, 1500, null, 0, 0);
        async Task<VoiceTrackPlacementDto> Upload(RegisterVoiceTrackRequest req)
        {
            await using var f = File.OpenRead(wav);
            return await julie.PostMultipartAsync<VoiceTrackPlacementDto>("/api/stations/RADIO/voicetracks", System.Text.Json.JsonSerializer.Serialize(req, ApiClient.Json), "voix.wav", f);
        }
        List<string> Titles() => playlist.Snapshot().Select(e => e.Title).ToList();

        var beforeSpot2 = () => Upload(new RegisterVoiceTrackRequest(0, "voix.wav", 2000, vtCues, null, null, null, null, "", DateTime.UtcNow, "VT : avant Spot Deux", PlaylistEntryIdAfter: spot2.Id));
        var refused = (await beforeSpot2.Should().ThrowAsync<ApiException>()).Which;
        refused.Status.Should().Be(HttpStatusCode.Conflict);
        refused.Error!.Detail.Should().Be("Le voice track tomberait au milieu de l'écran « Écran pub H15 » : un écran ne se coupe pas.");
        var afterSpot1 = () => Upload(new RegisterVoiceTrackRequest(0, "voix.wav", 2000, vtCues, null, null, null, spot1.Id, "", DateTime.UtcNow, "VT : après Spot Un"));
        (await afterSpot1.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Conflict);
        Titles().Should().Equal("Titre A", "Spot Un", "Spot Deux");

        await Upload(new RegisterVoiceTrackRequest(0, "voix.wav", 2000, vtCues, null, null, null, null, "", DateTime.UtcNow, "VT : avant l'écran", PlaylistEntryIdAfter: spot1.Id));
        Titles().Should().Equal("Titre A", "VT : avant l'écran", "Spot Un", "Spot Deux");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(x => x.Action == "vt.register" && !x.Success && x.Details == "VT : avant Spot Deux — refusé : Le voice track tomberait au milieu de l'écran « Écran pub H15 » : un écran ne se coupe pas.");
    }

    [SkippableFact]
    public async Task An_insertion_never_splits_a_screen_and_the_audit_says_where_it_went()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        PlaylistEntry Line(string title, ItemKind kind = ItemKind.Music, string? screen = null)
            => new() { Title = title, Artist = "Artiste", Kind = kind, FilePath = "/m/" + title + ".flac", DurationMs = 180_000, Cues = cues, Screen = screen };
        playlist.Append(Line("Titre A"));
        playlist.Append(Line("Spot Un", ItemKind.Ad, "Écran pub H15"));
        playlist.Append(Line("Spot Deux", ItemKind.Ad, "Écran pub H15"));
        playlist.Append(Line("Titre B"));
        List<string> Titles() => playlist.Snapshot().Select(e => e.Title).ToList();

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        var split = await link.CommandAsync(new AirCommandDto("Insert", Index: 2, MediaItemId: _mediaId));
        split.Accepted.Should().BeTrue(split.Message);
        split.Message.Should().Be("placé après l'écran « Écran pub H15 » : un écran ne se coupe pas");
        Titles().Should().Equal("Titre A", "Spot Un", "Spot Deux", "Titre", "Titre B");

        var before = await link.CommandAsync(new AirCommandDto("Insert", Index: 1, MediaItemId: _mediaId));
        before.Message.Should().BeNull("devant l'écran, la place demandée est libre");
        var far = await link.CommandAsync(new AirCommandDto("Insert", Index: 6, MediaItemId: _mediaId));
        far.Message.Should().BeNull("non-régression : une insertion lointaine ne bouge pas");
        Titles().Should().Equal("Titre A", "Titre", "Spot Un", "Spot Deux", "Titre", "Titre B", "Titre");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(x => x.Action == "air.Insert" && x.Success && x.Details!.StartsWith("Insertion de « Titre » de Artiste (musique) · ligne n° ")
            && x.Details.EndsWith(", avant « Titre B » — placé après l'écran « Écran pub H15 » : un écran ne se coupe pas"));
    }

    /// <summary>
    /// Gardes de temps du direct sur la vraie automation du serveur (temps reel, fichiers WAV decodes par FFmpeg) : le suivant qui part dans
    /// moins de 20 s ne se retire, ne se saute ni ne se laisse doubler ; engage (arme derriere un fondu), non plus ; une ligne lointaine se retire.
    /// </summary>
    [SkippableFact]
    public async Task Live_edits_are_refused_on_a_line_that_leaves_within_20_s_or_is_committed_on_the_real_automation()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var engine = _service.Engine;
        PlaylistEntry Wav(string title)
        {
            string path = Path.Combine(_mediaDir, title + ".wav");
            TestAudio.WriteWav(path, 16, 0.3f);
            return new PlaylistEntry { Title = title, Artist = "Artiste", FilePath = path, DurationMs = 16_000, Cues = new CuePointsDto(0, 16_000, null, null, null, null, null, 0), FadeOutMs = 0 };
        }
        for (int i = 1; i <= 6; i++) playlist.Append(Wav("Titre " + i));
        var top = Wav("Top horaire");
        top.Timing = EntryTiming.Hard;
        top.FixedTimeUtc = DateTime.UtcNow.AddHours(2);
        top = playlist.Append(top);

        // L'automation du serveur repart (la reprise du demarrage du service peut etre encore en file : elle lance la premiere ligne).
        engine.Mode = PlayoutMode.Auto;
        engine.Start();
        var sw = System.Diagnostics.Stopwatch.StartNew();
        bool kicked = false;
        while (engine.Current is null)
        {
            if (!kicked && sw.Elapsed > TimeSpan.FromSeconds(2)) { engine.PlayNext(); kicked = true; }
            sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(10), "une ligne doit partir");
            await Task.Delay(20);
        }
        await Task.Delay(300); // depart stable
        var cur = engine.Current!;
        var pending = playlist.Snapshot().Where(e => e.IsPending).ToList();
        engine.CurrentRemaining.Should().BeLessThan(TimeSpan.FromSeconds(17));
        var next = pending[0];   // part dans moins de 16 s
        var far = pending[2];    // part dans plus de 32 s
        var later = pending[3];

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        var remove = await link.CommandAsync(new AirCommandDto("Remove", next.Id));
        remove.Accepted.Should().BeFalse();
        remove.Message.Should().Be($"« {next.Title} » part dans moins de 20 secondes : il ne peut plus être retiré.");
        var skip = await link.CommandAsync(new AirCommandDto("SkipNext"));
        skip.Accepted.Should().BeFalse();
        skip.Message.Should().Be($"« {next.Title} » part dans moins de 20 secondes : il ne peut plus être sauté.");
        var makeNext = await link.CommandAsync(new AirCommandDto("MakeNext", later.Id));
        makeNext.Accepted.Should().BeFalse();
        makeNext.Message.Should().Be($"« {next.Title} » part dans moins de 20 secondes : plus rien ne peut passer avant lui.");
        (await link.CommandAsync(new AirCommandDto("Remove", far.Id))).Accepted.Should().BeTrue("elle part dans plus de 30 s");
        var hardMove = await link.CommandAsync(new AirCommandDto("Move", top.Id, Index: 0));
        hardMove.Accepted.Should().BeFalse("l'AUTO tire les heures fixes");
        hardMove.Message.Should().Be("« Top horaire » est calé à heure fixe : c'est son heure qui décide de sa place, il ne se déplace pas.");

        // Insertion au premier rang a venir : jamais devant le suivant qui part, recalee juste apres lui.
        int nextIndex = playlist.Snapshot().ToList().FindIndex(e => e.Id == next.Id);
        var insert = await link.CommandAsync(new AirCommandDto("Insert", Index: nextIndex, MediaItemId: _mediaId));
        insert.Accepted.Should().BeTrue(insert.Message);
        insert.Message.Should().Be($"placé après « {next.Title} », qui part dans moins de 20 secondes");
        var afterInsert = playlist.Snapshot().ToList();
        afterInsert[afterInsert.FindIndex(e => e.Id == next.Id) + 1].MediaItemId.Should().Be(_mediaId);

        // Voix posee devant le suivant qui part (complement ADR-0008 du 2026-11-16) : liee a lui, elle n'est pas recalee, elle est refusee.
        string vtWav = Path.Combine(_mediaDir, "voix.wav");
        TestAudio.WriteWav(vtWav, 2, 0.2f);
        var voiceBeforeNext = async () =>
        {
            await using var f = File.OpenRead(vtWav);
            var req = new RegisterVoiceTrackRequest(0, "voix.wav", 2000, new CuePointsDto(0, 2000, null, null, 1500, null, 0, 0), null, null, null, null, "", DateTime.UtcNow, "VT : avant le suivant",
                PlaylistEntryIdAfter: next.Id);
            return await julie.PostMultipartAsync<VoiceTrackPlacementDto>("/api/stations/RADIO/voicetracks", System.Text.Json.JsonSerializer.Serialize(req, ApiClient.Json), "voix.wav", f);
        };
        var voiceRefused = (await voiceBeforeNext.Should().ThrowAsync<ApiException>()).Which;
        voiceRefused.Status.Should().Be(HttpStatusCode.Conflict);
        voiceRefused.Error!.Detail.Should().Be($"« {next.Title} » part dans moins de 20 secondes : plus rien ne peut passer avant lui, le voice track n'est pas posé.");
        playlist.Snapshot().Should().NotContain(e => e.Kind == ItemKind.Voicetrack);

        // La ligne a l'antenne en fondu, le suivant arme derriere elle : engage.
        engine.FadeEntry(cur.Id, TimeSpan.FromSeconds(12));
        sw.Restart();
        while (!engine.IsCommitted(next.Id))
        {
            sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(5), "le suivant doit être armé derrière le fondu");
            await Task.Delay(10);
        }
        var removeCommitted = await link.CommandAsync(new AirCommandDto("Remove", next.Id));
        removeCommitted.Message.Should().Be($"« {next.Title} » est déjà en train de partir à l'antenne : il ne peut plus être retiré.");
        var nextCommitted = await link.CommandAsync(new AirCommandDto("MakeNext", later.Id));
        nextCommitted.Message.Should().Be($"« {next.Title} » est déjà en train de partir à l'antenne : plus rien ne peut passer avant lui.");
        var ids = playlist.Snapshot().Select(e => e.Id).ToList();
        ids.Should().Contain(next.Id).And.NotContain(far.Id);
        ids.IndexOf(later.Id).Should().BeGreaterThan(ids.IndexOf(next.Id), "rien n'est passé devant le suivant");
        engine.Stop();

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(x => x.Action == "air.Remove" && !x.Success
            && x.Details == $"Retrait de « {next.Title} » de Artiste (musique) · ligne n° {next.Id} — refusé : « {next.Title} » part dans moins de 20 secondes : il ne peut plus être retiré.");
        audit.Should().Contain(x => x.Action == "air.SkipNext" && !x.Success && x.Details!.StartsWith($"Saut du suivant : « {next.Title} »"));
        audit.Should().Contain(x => x.Action == "air.MakeNext" && !x.Success && x.Details!.Contains("est déjà en train de partir"));
        audit.Should().Contain(x => x.Action == "air.Remove" && x.Success && x.Details == $"Retrait de « {far.Title} » de Artiste (musique) · ligne n° {far.Id}");
        audit.Should().Contain(x => x.Action == "air.Move" && !x.Success
            && x.Details == $"Déplacement de « Top horaire » de Artiste (musique) · ligne n° {top.Id}, vers la position 1 — refusé : « Top horaire » est calé à heure fixe : c'est son heure qui décide de sa place, il ne se déplace pas.");
    }

    [SkippableFact]
    public async Task Remove_hour_takes_only_the_upcoming_lines_of_that_hour_is_for_the_programmer_and_is_audited()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var hour = new DateTime(2026, 11, 5, 22, 0, 0, DateTimeKind.Utc);
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        PlaylistEntry Line(string title, DateTime? logHour, EntryStatus status = EntryStatus.Queued) =>
            new() { Title = title, Artist = "A", FilePath = "/m/" + title + ".flac", DurationMs = 180_000, Cues = cues, LogHourUtc = logHour, Status = status };
        playlist.Append(Line("Déjà jouée", hour, EntryStatus.Played));
        playlist.Append(Line("Heure 1", hour));
        playlist.Append(Line("À la main", null));
        playlist.Append(Line("Heure 2", hour));
        playlist.Append(Line("Heure suivante", hour.AddHours(1)));

        using var julie = await LoginAsync("julie", "motdepasse2");
        var actHost = () => julie.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("RemoveHour", HourUtc: hour));
        (await actHost.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        using var prog = await LoginAsync("prog", "motdepasse6");
        await using var link = new HttpStationLink(prog, "RADIO");
        (await link.CommandAsync(new AirCommandDto("RemoveHour"))).Message.Should().Be("heure manquante");
        var removed = await link.CommandAsync(new AirCommandDto("RemoveHour", HourUtc: hour));
        removed.Accepted.Should().BeTrue(removed.Message);
        removed.Message.Should().Contain("2 élément(s)").And.Contain("ne reviendra pas d'elle-même");
        var titles = playlist.Snapshot().Select(e => e.Title).ToList();
        titles.Should().Contain(new[] { "Déjà jouée", "À la main", "Heure suivante" }, "l'historique et les autres lignes restent");
        titles.Should().NotContain(new[] { "Heure 1", "Heure 2" });
        var again = await link.CommandAsync(new AirCommandDto("RemoveHour", HourUtc: hour));
        again.Accepted.Should().BeFalse();
        again.Message.Should().Contain("aucune ligne à venir");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(a => a.Action == "air.RemoveHour" && a.User == "julie" && !a.Success);
        audit.Should().Contain(a => a.Action == "air.RemoveHour" && a.User == "prog" && a.Success);
    }

    /// <summary>
    /// « Régénérer la suite » (contrat 1.26) : deux droits, generer et charger les heures (l'animateur est refuse, un compte qui ne peut que
    /// generer aussi, avec le droit manquant), apercu sans ecriture ni trace, confirmation qui remplace dans la playlist du serveur et s'ecrit au journal (refus
    /// compris), refus ecrit quand un studio tient l'antenne ou quand l'apercu confirme n'est plus le bon. Le chargeur est celui de la station (un seul verrou).
    /// </summary>
    [SkippableFact]
    public async Task Regenerating_a_loaded_hour_needs_both_rights_is_audited_and_refused_while_a_studio_holds_the_air()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(2); // jamais a quelques secondes de son top
        string route = $"/api/stations/RADIO/log/hours/{hour:O}/regenerate-loaded";

        using var julie = await LoginAsync("julie", "motdepasse2");
        var actHost = () => julie.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(true));
        (await actHost.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden, "l'animateur ne génère pas");
        await new UserService(Db).UpsertAsync(new UserUpsertRequest("gen", "Génère seulement", "motdepasse7", UserRole.Observer, true, new[] { "RADIO" },
            Rules: new[] { new PermissionRuleDto(Perm.ProgrammationVoir, "RADIO"), new PermissionRuleDto(Perm.ProgrammationGenerer, "RADIO") }));
        using var gen = await LoginAsync("gen", "motdepasse7");
        var actGen = () => gen.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(false));
        var refusedGen = (await actGen.Should().ThrowAsync<ApiException>()).Which;
        refusedGen.Status.Should().Be(HttpStatusCode.Forbidden, "la suite entre dans la playlist d'antenne : il faut aussi charger les heures");
        refusedGen.Error!.Permission.Should().Be(Perm.AntenneHeures);

        using var prog = await LoginAsync("prog", "motdepasse6");
        (await prog.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(false))).Refusal.Should().Contain("pas encore générée");

        // L'heure generee puis chargee dans la playlist du serveur, par le chargeur de la station.
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, hour, hour.AddHours(1), new GenerationOptions(Seed: 1));
        (await _loader!.LoadDueHoursAsync(_stationId, _service!.Store, hour.AddMinutes(-5), TimeSpan.FromMinutes(10))).Should().BeGreaterThan(0);
        var lines = _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).ToList();

        var preview = await prog.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(false));
        preview.Refusal.Should().BeNull();
        preview.Applied.Should().BeFalse();
        preview.Replaced.Select(r => r.PlaylistEntryId!.Value).Should().Equal(lines, "rien n'est encore passé de cette heure : elle se tire en entier");
        preview.UntilUtc.Should().BeNull("jusqu'à la fin de l'heure");
        preview.ConfirmQuestion.Should().StartWith("Régénérer la suite de l'heure");
        preview.PreviewToken.Should().NotBeNullOrEmpty();
        _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).Should().Equal(lines, "l'aperçu ne touche à rien");

        // Un studio tient l'antenne : sa playlist est sur son poste, le serveur refuse et le dit.
        await using (var link = new HttpStationLink(julie, "RADIO"))
        {
            var held = await link.RequestControlAsync("studio-1", "Studio 1", false);
            held.Granted.Should().BeTrue(held.Message);
            var refused = await prog.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(true, preview.PreviewToken));
            refused.Applied.Should().BeFalse();
            refused.Refusal.Should().Contain("Studio 1").And.Contain("Rendez l'antenne au serveur");
            (await link.ReleaseControlAsync("studio-1", held.Token!.Value)).Should().BeTrue();
        }
        _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).Should().Equal(lines);

        // Un apercu qui n'est plus le bon (une autre lecture de la playlist) : rien ne bouge.
        var stale = await prog.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(true, "apercu-perime"));
        stale.Applied.Should().BeFalse();
        stale.Refusal.Should().Be(LoadedHourRegeneration.PreviewChanged);

        var applied = await prog.PostAsync<LoadedHourRegenerationDto>(route, new LoadedHourRegenerationRequest(true, preview.PreviewToken));
        applied.Applied.Should().BeTrue(applied.Refusal);
        applied.Added.Should().NotBeEmpty();
        _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).Should().Equal(applied.Added.Select(a => a.PlaylistEntryId!.Value));
        (await svc.GetHourAsync(_stationId, hour))!.EditedBy.Should().Be("prog");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Where(a => a.Action == "log.regenerate-loaded").Should().HaveCount(3, "l'aperçu n'écrit rien au journal ; les deux refus et la régénération y sont");
        audit.Should().Contain(a => a.Action == "log.regenerate-loaded" && a.User == "prog" && !a.Success && a.Details!.Contains("Studio 1"));
        audit.Should().Contain(a => a.Action == "log.regenerate-loaded" && a.User == "prog" && !a.Success && a.Details!.Contains("aperçu"));
        audit.Should().Contain(a => a.Action == "log.regenerate-loaded" && a.User == "prog" && a.Success);
    }

    /// <summary>
    /// Log d'une heure chargee et « Recharger l'heure » (contrat 1.34) : les routes du log modifient une heure chargee sans toucher a la
    /// playlist ; le rechargement demande antenne.heures (l'observateur est refuse), son apercu n'ecrit rien ni ne se trace, sa confirmation rapproche la
    /// playlist du serveur et s'ecrit au journal en nommant ce qui sort ; refus ecrit et trace quand un studio tient l'antenne.
    /// </summary>
    [SkippableFact]
    public async Task The_log_of_a_loaded_hour_is_editable_and_reloading_it_needs_the_hours_right_and_is_audited()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var now = DateTime.UtcNow;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(2);
        string route = $"/api/stations/RADIO/log/hours/{hour:O}/reload";
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, hour, hour.AddHours(1), new GenerationOptions(Seed: 1));
        (await _loader!.LoadDueHoursAsync(_stationId, _service!.Store, hour.AddMinutes(-5), TimeSpan.FromMinutes(10))).Should().BeGreaterThan(0);
        var lines = _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).ToList();
        var rows = (await svc.GetHourAsync(_stationId, hour))!.Entries;
        long gone;
        using (var db = Db()) gone = db.LogEntries.Single(e => e.Id == rows[3].Id).PlaylistEntryId!.Value;

        using var prog = await LoginAsync("prog", "motdepasse6");
        var edited = await prog.DeleteAsync<LogHourDto>($"/api/stations/RADIO/log/entries/{rows[3].Id}");
        edited.State.Should().Be(1);
        LoadedHourReload.ChangedSinceLoad(edited).Should().BeTrue();
        _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).Should().Equal(lines, "la playlist ne bouge pas sans « Recharger »");

        using var visiteur = await LoginAsync("visiteur", "motdepasse3");
        var actObserver = () => visiteur.PostAsync<LoadedHourReloadDto>(route, new LoadedHourReloadRequest());
        (await actObserver.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden);

        var preview = await prog.PostAsync<LoadedHourReloadDto>(route, new LoadedHourReloadRequest());
        preview.Refusal.Should().BeNull();
        preview.Removed.Should().ContainSingle();
        preview.ConfirmQuestion.Should().StartWith("Recharger l'heure");

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using (var link = new HttpStationLink(julie, "RADIO"))
        {
            var held = await link.RequestControlAsync("studio-1", "Studio 1", false);
            held.Granted.Should().BeTrue(held.Message);
            var refused = await prog.PostAsync<LoadedHourReloadDto>(route, new LoadedHourReloadRequest(true, preview.PreviewToken));
            refused.Applied.Should().BeFalse();
            refused.Refusal.Should().Contain("Studio 1");
            (await link.ReleaseControlAsync("studio-1", held.Token!.Value)).Should().BeTrue();
        }

        var applied = await prog.PostAsync<LoadedHourReloadDto>(route, new LoadedHourReloadRequest(true, preview.PreviewToken));
        applied.Applied.Should().BeTrue(applied.Refusal);
        _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Id).Should().Equal(lines.Where(id => id != gone), "seule la ligne retirée du log sort");
        LoadedHourReload.ChangedSinceLoad((await svc.GetHourAsync(_stationId, hour))!).Should().BeFalse();

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = (await admin.GetAsync<List<AuditEntryDto>>("/api/audit")).Where(a => a.Action == "log.reload").ToList();
        audit.Should().HaveCount(2, "l'aperçu n'écrit rien au journal ; le refus et le rechargement y sont");
        audit.Should().Contain(a => a.User == "prog" && !a.Success && a.Details!.Contains("Studio 1"));
        audit.Should().Contain(a => a.User == "prog" && a.Success && a.Details!.Contains("1 sorti(s)") && a.Details.Contains($"« {rows[3].Title} »") && a.Details.Contains($"ligne n° {gone}"));
    }

    [SkippableFact]
    public async Task Load_hour_is_for_the_programmer_needs_an_hour_and_says_why_it_is_refused()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var hour = new DateTime(DateTime.UtcNow.Year, DateTime.UtcNow.Month, DateTime.UtcNow.Day, DateTime.UtcNow.Hour, 0, 0, DateTimeKind.Utc).AddDays(3);
        using var julie = await LoginAsync("julie", "motdepasse2");
        var actHost = () => julie.PostAsync<AirCommandResultDto>("/api/stations/RADIO/air/commands", new AirCommandDto("LoadHour", HourUtc: hour));
        (await actHost.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Forbidden, "charger une heure choisie engage la grille");

        using var prog = await LoginAsync("prog", "motdepasse6");
        await using var link = new HttpStationLink(prog, "RADIO");
        (await link.CommandAsync(new AirCommandDto("LoadHour"))).Message.Should().Be("heure manquante");
        // Serveur de test sans chargement automatique : refus explique (les cas du chargeur sont dans SchedulingServiceTests).
        var refused = await link.CommandAsync(new AirCommandDto("LoadHour", HourUtc: hour, AtCurrentTime: true));
        refused.Accepted.Should().BeFalse();
        refused.Message.Should().Contain("chargement automatique désactivé");

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        audit.Should().Contain(a => a.Action == "air.LoadHour" && a.User == "julie" && !a.Success);
        audit.Should().Contain(a => a.Action == "air.LoadHour" && a.User == "prog" && !a.Success);
    }

    /// <summary>
    /// Verrou de transport en AUTO (complement ADR-0008 du 2026-10) : PlayNext, Fade, Stop, StopEntry, FadeEntry, Pause, Unpause, Resume et PlayNow
    /// sont refuses par le serveur quand la station est en AUTO (un poste d'une ancienne version ou un appel direct a l'API est protege aussi),
    /// avec la phrase du verrou, et chaque refus est audite ; ASSIST et LIVE les acceptent. Le reste (mode, edition de playlist) passe en AUTO.
    /// L'automation du serveur est arretee dans ces tests : les commandes acceptees sont mises en file, la playlist ne bouge pas.
    /// </summary>
    [SkippableFact]
    public async Task Transport_commands_are_refused_in_auto_accepted_in_assist_or_live_and_every_refusal_is_audited()
    {
        Skip.If(_api is null, "ffmpeg introuvable");
        var playlist = _service!.Store.Playlist;
        var cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0);
        var onAir = playlist.Append(new PlaylistEntry { Title = "À l'antenne", Artist = "A", FilePath = "/m/a.flac", DurationMs = 180_000, Cues = cues, Status = EntryStatus.Playing, StartedAtUtc = DateTime.UtcNow.AddMinutes(-1) });
        var queued = playlist.Append(new PlaylistEntry { Title = "Suivant", Artist = "B", FilePath = "/m/b.flac", DurationMs = 180_000, Cues = cues });
        var later = playlist.Append(new PlaylistEntry { Title = "Après", Artist = "C", FilePath = "/m/c.flac", DurationMs = 180_000, Cues = cues });

        using var julie = await LoginAsync("julie", "motdepasse2");
        await using var link = new HttpStationLink(julie, "RADIO");
        (await link.GetStateAsync()).Mode.Should().Be((int)PlayoutMode.Auto);
        AirCommandDto[] Transport() => new[]
        {
            new AirCommandDto("PlayNext"), new AirCommandDto("Fade"), new AirCommandDto("Stop"), new AirCommandDto("StopEntry", EntryId: onAir.Id),
            new AirCommandDto("FadeEntry", EntryId: onAir.Id), new AirCommandDto("Pause"), new AirCommandDto("Unpause"), new AirCommandDto("Resume"),
            new AirCommandDto("PlayNow", EntryId: later.Id),
        };
        foreach (var cmd in Transport())
        {
            var refused = await link.CommandAsync(cmd);
            refused.Accepted.Should().BeFalse($"{cmd.Kind} refusé en AUTO");
            refused.Message.Should().Be(AutoTransportLock.Refusal);
        }
        playlist.With(l => l.FindIndex(e => e.Id == later.Id)).Should().Be(2, "ON refusé : la ligne n'est pas passée en suivant");

        // En AUTO, l'édition de playlist et le changement de mode passent.
        (await link.CommandAsync(new AirCommandDto("MakeNext", EntryId: later.Id))).Accepted.Should().BeTrue("Jouer ensuite reste permis");
        (await link.CommandAsync(new AirCommandDto("MakeNext", EntryId: queued.Id))).Accepted.Should().BeTrue();
        (await link.CommandAsync(new AirCommandDto("ClearPlayed"))).Accepted.Should().BeTrue();

        foreach (var mode in new[] { PlayoutMode.Assist, PlayoutMode.Live })
        {
            (await link.CommandAsync(new AirCommandDto("SetMode", Mode: (int)mode))).Accepted.Should().BeTrue();
            foreach (var cmd in Transport())
            {
                var accepted = await link.CommandAsync(cmd);
                accepted.Accepted.Should().BeTrue($"{cmd.Kind} accepté en {mode} : {accepted.Message}");
            }
        }

        using var admin = await LoginAsync("admin", "motdepasse1");
        var audit = await admin.GetAsync<List<AuditEntryDto>>("/api/audit");
        foreach (var kind in AutoTransportLock.Commands)
            audit.Should().Contain(a => a.Action == "air." + kind && a.User == "julie" && !a.Success, $"le refus de {kind} en AUTO est trace");
        audit.Where(a => a.Action == "air.PlayNext").Should().ContainSingle("PLAY NEXT accepté n'est pas audité (trop fréquent), refusé il l'est").Which.Success.Should().BeFalse();
        audit.Should().Contain(a => a.Action == "air.Stop" && a.Success, "STOP accepté reste audité comme avant");
    }

    private sealed class SyncProgress : IProgress<double>
    {
        public List<double> Steps { get; } = new();
        public void Report(double value) { lock (Steps) Steps.Add(value); }
    }
}
