using System.Net;
using System.Net.WebSockets;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api.Hosting;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Hebergement de plusieurs stations dans un processus (ADR-0049, contrat 1.15) : deux stations reelles (moteur audio, service d'antenne,
/// encodeurs ffmpeg vers l'Icecast de diagnostic) derriere une seule API ; routes, WebSocket, verrou, encodeurs et generation par station ;
/// demarrage a chaud par l'API et par un autre processus, arret, suppression, limite, station en erreur sans effet sur l'autre.
/// </summary>
public sealed class MultiStationHostingTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private HostingTestBed _bed = null!;

    public Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        return Task.CompletedTask;
    }

    public async Task DisposeAsync()
    {
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    private RadioDbContext Db() => _database.Db();

    private async Task<int> StationIdAsync(string code)
    {
        using var db = Db();
        return (await db.Stations.AsNoTracking().SingleAsync(s => s.Code == code)).Id;
    }

    [SkippableFact]
    public async Task Two_stations_share_one_process_with_their_own_routes_websockets_locks_encoders_and_streams()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO", "AUTRE");
        // RADIO est la station deja installee : sa racine est la mediatheque elle-meme et ne doit pas bouger.
        using (var db = Db())
        {
            db.ScanRoots.Add(new ScanRoot { StationId = (await db.Stations.SingleAsync(s => s.Code == "RADIO")).Id, Path = _bed.MediaRoot });
            await db.SaveChangesAsync();
        }
        await _bed.StartAsync();
        using var admin = await _bed.LoginAsync();

        // Liste des stations (contrat 1.15) : hebergement, etat et adresse du flux.
        var stations = await admin.GetAsync<List<StationSummaryDto>>("/api/stations");
        stations.Should().HaveCount(2).And.OnlyContain(s => s.Hosted == true && s.State == StationHostingStates.OnAir);
        stations.Single(s => s.Code == "RADIO").StreamUrl.Should().Be("https://flux.example.org/radio");
        stations.Single(s => s.Code == "AUTRE").StreamUrl.Should().Be("https://flux.example.org/autre");

        // Routes : chaque code va vers son propre service d'antenne.
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).StationCode.Should().Be("RADIO");
        (await admin.GetAsync<StationStateDto>("/api/stations/AUTRE/state")).StationCode.Should().Be("AUTRE");
        foreach (var code in new[] { "RADIO", "AUTRE" })
            await HostingTestBed.EventuallyAsync(async () => (await admin.GetAsync<StationStateDto>($"/api/stations/{code}/state")).ServerOnAir, $"{code} prend l'antenne");

        // WebSocket : un hub par station, chacun pousse l'etat de sa station.
        using (var wsRadio = await _bed.OpenSocketAsync(admin, "RADIO"))
        using (var wsAutre = await _bed.OpenSocketAsync(admin, "AUTRE"))
        {
            (await HostingTestBed.ReceiveAsync(wsRadio)).Should().Contain("\"type\":\"state\"").And.Contain("\"stationCode\":\"RADIO\"");
            (await HostingTestBed.ReceiveAsync(wsAutre)).Should().Contain("\"type\":\"state\"").And.Contain("\"stationCode\":\"AUTRE\"");
        }

        // Verrou : un studio prend RADIO ; AUTRE reste au serveur.
        var granted = await admin.PostAsync<LockResult>("/api/stations/RADIO/control/request", new { clientId = "studio-1", clientName = "Studio 1", force = false });
        granted.Granted.Should().BeTrue();
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).Lock.HolderKind.Should().Be(LockHolderKind.Client);
        (await admin.GetAsync<StationStateDto>("/api/stations/AUTRE/state")).Lock.HolderKind.Should().Be(LockHolderKind.Server);

        // Encodeurs : sortie « web » creee pour chacune vers /<code>, et chacune diffuse sur son point de montage.
        using (var db = Db())
        {
            var profiles = await db.EncoderProfiles.AsNoTracking().ToListAsync();
            profiles.Should().HaveCount(2).And.OnlyContain(p => p.Name == "web" && p.Codec == StreamCodec.Mp3 && p.BitrateKbps == 128 && p.Port == _bed.Icecast.Port);
            profiles.Select(p => p.Mount).Should().BeEquivalentTo("/radio", "/autre");
        }
        await HostingTestBed.EventuallyAsync(() => _bed.Icecast.LiveMounts.Contains("/radio") && _bed.Icecast.LiveMounts.Contains("/autre"), "les deux flux sont connectes");
        (await admin.GetAsync<List<EncoderStatusDto>>("/api/stations/AUTRE/encoders/status")).Should().ContainSingle(e => e.Name == "web");

        // Sante du processus : mode « all », les deux stations.
        var health = await admin.HealthAsync();
        health.HostingMode.Should().Be("all");
        health.HostedStations.Should().BeEquivalentTo("RADIO", "AUTRE");
        health.Station.Should().BeNull("plusieurs stations : pas de station unique");

        // Fichiers : la station deja installee garde sa racine ; la nouvelle recoit la sienne sous la mediatheque.
        using (var db = Db())
        {
            int radio = await StationIdAsync("RADIO"), autre = await StationIdAsync("AUTRE");
            (await db.ScanRoots.AsNoTracking().Where(r => r.StationId == radio).Select(r => r.Path).ToListAsync()).Should().Equal(_bed.MediaRoot);
            (await db.ScanRoots.AsNoTracking().Where(r => r.StationId == autre).Select(r => r.Path).ToListAsync()).Should().Equal(Path.Combine(_bed.MediaRoot, "AUTRE"));
        }
        Directory.Exists(Path.Combine(_bed.MediaRoot, "AUTRE")).Should().BeTrue();
    }

    [SkippableFact]
    public async Task Generation_runs_per_station_in_the_same_process()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO", "AUTRE");
        foreach (var code in new[] { "RADIO", "AUTRE" }) await new SchedulingService(Db).CreateDefaultProgrammingAsync(await StationIdAsync(code));
        await _bed.StartAsync();
        using var admin = await _bed.LoginAsync();
        var from = DateTime.UtcNow.Date.AddDays(2);
        var to = from.AddHours(3);
        var reports = await Task.WhenAll(new[] { "RADIO", "AUTRE" }.Select(code =>
            admin.PostAsync<GenerationReportDto>($"/api/stations/{code}/log/generate", new GenerationRequestDto(from, to, true))));
        reports.Should().OnlyContain(r => r.HoursGenerated == 3, "une generation a la fois par station, mais les deux stations en meme temps");
        using var db = Db();
        foreach (var code in new[] { "RADIO", "AUTRE" })
        {
            int id = await StationIdAsync(code);
            (await db.LogHours.AsNoTracking().CountAsync(h => h.StationId == id && h.HourStartUtc >= from && h.HourStartUtc < to && h.LogListId == 0)).Should().Be(3, code);
        }
    }

    [SkippableFact]
    public async Task A_station_created_by_the_api_or_by_another_process_starts_hot()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO");
        await _bed.StartAsync();
        using var admin = await _bed.LoginAsync();

        // Par l'API : creee, elle demarre aussitot.
        var created = await admin.PostAsync<StationHostingDto>("/api/stations", new StationCreateRequest("AUTRE", "Autre radio", "Europe/Brussels"));
        created.Code.Should().Be("AUTRE");
        created.State.Should().BeOneOf(StationHostingStates.Starting, StationHostingStates.OnAir);
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "AUTRE")).State == StationHostingStates.OnAir, "AUTRE demarre a chaud");
        (await admin.GetAsync<StationStateDto>("/api/stations/AUTRE/state")).StationCode.Should().Be("AUTRE");

        // Par un autre processus (ligne de commande « station add ») : pas de signal en memoire, la relecture de la table la trouve.
        using (var other = new RadioDbContext(_database.Options))
        {
            other.Stations.Add(new Station { Code = "TEST", Name = "Station de test", TimeZone = "Europe/Paris" });
            await other.SaveChangesAsync();
        }
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "TEST")).State == StationHostingStates.OnAir, "TEST vue en quelques secondes", seconds: 15);
        (await admin.GetAsync<StationStateDto>("/api/stations/TEST/state")).StationCode.Should().Be("TEST");
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).StationCode.Should().Be("RADIO", "la premiere station n'a pas bouge");

        // Une creation refusee (doublon) : 409, rien ne demarre.
        var dup = () => admin.PostAsync<StationHostingDto>("/api/stations", new StationCreateRequest("autre"));
        (await dup.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Conflict);
    }

    [SkippableFact]
    public async Task Disabling_stops_cleanly_enabling_restarts_and_deleting_removes_without_touching_the_other()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO", "AUTRE");
        await _bed.StartAsync();
        using var admin = await _bed.LoginAsync();
        int autreId = await StationIdAsync("AUTRE");
        foreach (var code in new[] { "RADIO", "AUTRE" })
            await HostingTestBed.EventuallyAsync(async () => (await admin.GetAsync<StationStateDto>($"/api/stations/{code}/state")).ServerOnAir, $"{code} a l'antenne");
        await HostingTestBed.EventuallyAsync(() => _bed.Icecast.LiveMounts.Contains("/autre"), "flux AUTRE connecte");
        using var ws = await _bed.OpenSocketAsync(admin, "AUTRE");
        (await HostingTestBed.ReceiveAsync(ws)).Should().Contain("\"type\":\"state\"");

        // Desactivee : WebSocket ferme (1001 station_not_hosted), verrou rendu, flux ferme ; l'autre continue.
        var disabled = await admin.PutAsync<StationHostingDto>("/api/stations/AUTRE", new StationUpdateRequest(IsEnabled: false));
        disabled.IsEnabled.Should().BeFalse();
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "AUTRE")).State == StationHostingStates.Stopped, "AUTRE s'arrete");
        // Les messages deja en file (versions, etat) partent, puis la fermeture.
        int drained = 0;
        while (await HostingTestBed.ReceiveAsync(ws) is not null) (++drained).Should().BeLessThan(100, "le serveur ferme le WebSocket de la station arretee");
        ws.CloseStatus.Should().Be(WebSocketCloseStatus.EndpointUnavailable);
        ws.CloseStatusDescription.Should().Be(ApiErrorCodes.StationNotHosted);
        (await new AirLockService(Db).GetAsync(autreId)).IsHeldAt(DateTime.UtcNow).Should().BeFalse("verrou d'antenne rendu");
        await HostingTestBed.EventuallyAsync(() => !_bed.Icecast.LiveMounts.Contains("/autre"), "encodeur ferme");
        await HostingTestBed.EventuallyAsync(() => _bed.Icecast.LiveMounts.Contains("/radio"), "l'autre station continue");
        (await _bed.HostingOfAsync(admin, "AUTRE")).StateReason.Should().Be("station désactivée");

        // Station arretee : 404 avec le code stable, que le poste distingue d'une panne.
        var notHosted = () => admin.GetAsync<StationStateDto>("/api/stations/AUTRE/state");
        var error = (await notHosted.Should().ThrowAsync<ApiException>()).Which;
        error.Status.Should().Be(HttpStatusCode.NotFound);
        error.Error!.Code.Should().Be(ApiErrorCodes.StationNotHosted);
        error.Error.Detail.Should().Contain("arrêtée").And.Contain("désactivée");
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).ServerOnAir.Should().BeTrue("RADIO n'a pas ete touchee");

        // Reactivee : elle redemarre a chaud.
        await admin.PutAsync<StationHostingDto>("/api/stations/AUTRE", new StationUpdateRequest(IsEnabled: true));
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "AUTRE")).State == StationHostingStates.OnAir, "AUTRE redemarre");
        await HostingTestBed.EventuallyAsync(() => _bed.Icecast.LiveMounts.Contains("/autre"), "flux AUTRE reconnecte");

        // Supprimee : confirmation exigee, puis arret et disparition ; RADIO ne bouge pas.
        var unconfirmed = () => admin.DeleteAsync<bool>("/api/stations/AUTRE");
        (await unconfirmed.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.BadRequest);
        (await admin.DeleteAsync<bool>("/api/stations/AUTRE?confirm=AUTRE")).Should().BeTrue();
        using (var db = Db())
        {
            (await db.Stations.AnyAsync(s => s.Code == "AUTRE")).Should().BeFalse();
            (await db.EncoderProfiles.AnyAsync(p => p.StationId == autreId)).Should().BeFalse();
            (await db.AirLocks.AnyAsync(l => l.StationId == autreId)).Should().BeFalse();
        }
        (await admin.GetAsync<HostingDto>("/api/hosting")).Stations.Select(s => s.Code).Should().Equal("RADIO");
        (await admin.GetAsync<List<StationSummaryDto>>("/api/stations")).Select(s => s.Code).Should().Equal("RADIO");
        (await admin.GetAsync<StationStateDto>("/api/stations/RADIO/state")).ServerOnAir.Should().BeTrue();
        _bed.Manager!.Hosts.Select(h => h.StationCode).Should().Equal("RADIO");
    }

    [SkippableFact]
    public async Task Beyond_the_limit_a_station_waits_with_the_reason_and_starts_when_a_place_frees_up()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO", "AUTRE", "TEST");
        await _bed.StartAsync(maxStations: 2);
        using var admin = await _bed.LoginAsync();
        var hosting = await admin.GetAsync<HostingDto>("/api/hosting");
        hosting.MaxStations.Should().Be(2);
        hosting.HostedCount.Should().Be(2);
        var test = hosting.Stations.Single(s => s.Code == "TEST");
        test.State.Should().Be(StationHostingStates.Pending);
        test.Hosted.Should().BeFalse();
        test.StateReason.Should().Contain("limite de 2").And.Contain("RADIO_MAX_STATIONS");
        (await admin.GetAsync<List<StationSummaryDto>>("/api/stations")).Single(s => s.Code == "TEST").State.Should().Be(StationHostingStates.Pending);

        await admin.PutAsync<StationHostingDto>("/api/stations/RADIO", new StationUpdateRequest(IsEnabled: false));
        await HostingTestBed.EventuallyAsync(async () => (await _bed.HostingOfAsync(admin, "TEST")).State == StationHostingStates.OnAir, "TEST prend la place liberee");
        (await _bed.HostingOfAsync(admin, "RADIO")).State.Should().Be(StationHostingStates.Stopped);
        _bed.Manager!.Hosts.Select(h => h.StationCode).Should().BeEquivalentTo("AUTRE", "TEST");
    }

    [SkippableFact]
    public async Task A_station_that_fails_to_start_stays_in_error_without_touching_the_other_until_retried()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO", "PANNE");
        _bed.FailingCode = "PANNE";
        await _bed.StartAsync();
        using var admin = await _bed.LoginAsync();
        var panne = await _bed.HostingOfAsync(admin, "PANNE");
        panne.State.Should().Be(StationHostingStates.Error);
        panne.StateReason.Should().Be("démarrage en échec : dossier de la station inaccessible (essai)");
        (await _bed.HostingOfAsync(admin, "RADIO")).State.Should().Be(StationHostingStates.OnAir);
        var act = () => admin.GetAsync<StationStateDto>("/api/stations/PANNE/state");
        var error = (await act.Should().ThrowAsync<ApiException>()).Which;
        error.Error!.Code.Should().Be(ApiErrorCodes.StationNotHosted);
        error.Error.Detail.Should().Contain("en erreur");

        // Pas de nouvel essai tout seul : plusieurs relectures plus tard, toujours en erreur.
        int before = _bed.Manager!.Reconciliations;
        await HostingTestBed.EventuallyAsync(() => _bed.Manager.Reconciliations >= before + 3, "relectures periodiques");
        (await _bed.HostingOfAsync(admin, "PANNE")).State.Should().Be(StationHostingStates.Error);

        // Nouvel essai par l'administration, cause levee : a l'antenne. Un essai sur une station a l'antenne est refuse (409).
        var stillFailing = await admin.PostAsync<StationHostingDto>("/api/stations/PANNE/retry", null);
        stillFailing.State.Should().Be(StationHostingStates.Error);
        _bed.FailingCode = null;
        var retried = await admin.PostAsync<StationHostingDto>("/api/stations/PANNE/retry", null);
        retried.State.Should().Be(StationHostingStates.OnAir);
        retried.Hosted.Should().BeTrue();
        var again = () => admin.PostAsync<StationHostingDto>("/api/stations/PANNE/retry", null);
        (await again.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Conflict);
        using var db = Db();
        (await db.Audit.AsNoTracking().CountAsync(a => a.Action == "station.retry")).Should().Be(3);
    }

    [SkippableFact]
    public async Task List_mode_hosts_only_the_listed_stations()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await _bed.SeedAsync("RADIO", "AUTRE");
        await _bed.StartAsync(mode: "list", codes: new[] { "AUTRE" });
        using var admin = await _bed.LoginAsync();
        var hosting = await admin.GetAsync<HostingDto>("/api/hosting");
        hosting.Mode.Should().Be("list");
        hosting.Stations.Single(s => s.Code == "AUTRE").State.Should().Be(StationHostingStates.OnAir);
        var radio = hosting.Stations.Single(s => s.Code == "RADIO");
        radio.State.Should().Be(StationHostingStates.Stopped);
        radio.StateReason.Should().Contain("RADIO_STATIONS=AUTRE");
        var retry = () => admin.PostAsync<StationHostingDto>("/api/stations/RADIO/retry", null);
        (await retry.Should().ThrowAsync<ApiException>()).Which.Status.Should().Be(HttpStatusCode.Conflict);
    }

    [Fact]
    public void Hosting_options_are_read_from_radio_stations()
    {
        StationHostingOptions.Parse(null, null).Should().BeNull("sans RADIO_STATIONS : une station");
        StationHostingOptions.Parse(" ", "4").Should().BeNull();
        var all = StationHostingOptions.Parse("*", null)!;
        all.Mode.Should().Be("all");
        all.MaxStations.Should().Be(10);
        StationHostingOptions.Parse("all", "3")!.MaxStations.Should().Be(3);
        var list = StationHostingOptions.Parse("RADIO, autre;radio", null)!;
        list.Mode.Should().Be("list");
        list.Codes.Should().Equal("RADIO", "autre");
        var bad = () => StationHostingOptions.Parse("*", "0");
        bad.Should().Throw<ArgumentException>();
    }
}
