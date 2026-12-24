using System.Collections.Concurrent;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Core.Alerts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Tests.Hosting;
using Xunit;

namespace Radio.Server.Tests.Alerts;

/// <summary>
/// Ce qui alimente les alertes (ADR-0053), avec de vraies stations (<see cref="HostingTestBed"/> : moteur a horloge logicielle, ffmpeg, Icecast de diagnostic) : silence, sortie, station en
/// erreur et reprise, station arretee, fichier illisible, seuls les changements d'etat font un signal. Puis la chaine entiere jusqu'au faux Discord.
/// </summary>
public sealed class StationAlertWatcherTests : IAsyncLifetime
{
    private static readonly TimeSpan Quick = TimeSpan.FromMilliseconds(100);
    private readonly TestDatabase _database = new();
    private readonly ConcurrentQueue<AlertSignal> _signals = new();
    private HostingTestBed _bed = null!;
    private StationHostManager? _manager;
    private StationAlertWatcher? _watcher;

    public async Task InitializeAsync()
    {
        _bed = new HostingTestBed(_database);
        if (_bed.Available) await _bed.SeedAsync("RADIO", "AUTRE");
    }

    public async Task DisposeAsync()
    {
        if (_watcher is not null) await _watcher.DisposeAsync();
        if (_manager is not null) await _manager.DisposeAsync();
        await _bed.DisposeAsync();
        _database.Dispose();
    }

    private async Task StartAsync(params string[] codes)
    {
        var options = _bed.Options() with { SilenceSeconds = 1 };
        _manager = new StationHostManager(_database.Db, async (row, ct) =>
            {
                if (string.Equals(row.Code, _bed.FailingCode, StringComparison.OrdinalIgnoreCase)) throw new InvalidOperationException("dossier /srv/interne/secret inaccessible (essai)");
                return await StationHost.StartAsync(row, options, _database.Db, null, ct);
            },
            new StationHostingOptions { Mode = "list", Codes = codes, PollInterval = TimeSpan.FromMilliseconds(200) });
        await _manager.StartAsync();
        _watcher = new StationAlertWatcher(_manager, _database.Db, _signals.Enqueue, Quick, Quick, Quick, archive: _archiveStatus);
        await _watcher.StartAsync();
    }

    private Func<string, Radio.Server.Core.Airchecks.AircheckArchiveStatus?>? _archiveStatus;

    private IEnumerable<AlertSignal> Of(AlertEventDefinition ev, string code = "RADIO") => _signals.Where(s => s.Event == ev && s.StationCode == code);

    private Task SeenAsync(AlertEventDefinition ev, AlertPhase phase, string code = "RADIO", int seconds = 30)
        => HostingTestBed.EventuallyAsync(() => Of(ev, code).Any(s => s.Phase == phase), $"{ev.Key} {phase} pour {code}", seconds);

    [SkippableFact]
    public async Task A_silence_with_the_server_on_air_is_signalled_once()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await StartAsync("RADIO");
        await SeenAsync(AlertEvents.Silence, AlertPhase.Problem);
        var problem = Of(AlertEvents.Silence).First();
        problem.Detail.Should().Be("Plus aucun son à l'antenne.");
        problem.SinceUtc.Should().NotBeNull();
        await Task.Delay(500);
        Of(AlertEvents.Silence).Should().HaveCount(1, "seul un changement d'état fait un signal");
    }

    /// <summary>Incident reel : plus de source pour le secours, et rien ne le disait. Sans adresse dans le texte qui part vers Discord, seulement pour une station couverte, avec sa fin.</summary>
    [SkippableFact]
    public async Task A_covered_station_that_loses_its_local_output_is_signalled_then_its_recovery()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        var options = _bed.Options();
        _manager = new StationHostManager(_database.Db, (row, ct) => StationHost.StartAsync(row, options, _database.Db, null, ct),
            new StationHostingOptions { Mode = "list", Codes = new[] { "RADIO", "AUTRE" }, PollInterval = TimeSpan.FromMilliseconds(200) });
        await _manager.StartAsync();
        _watcher = new StationAlertWatcher(_manager, _database.Db, _signals.Enqueue, Quick, Quick, Quick,
            secours: new Radio.Server.Core.Secours.SecoursWatch(_database.Db, Radio.Server.Core.Secours.SecoursCoverage.Parse("RADIO"), options.Icecast), secoursPeriod: Quick);
        await _watcher.StartAsync();
        await HostingTestBed.EventuallyAsync(() => _manager.Get("RADIO")?.Encoders?.Statuses.Count > 0, "sortie locale de RADIO", 30);
        await Task.Delay(500);
        Of(AlertEvents.SecoursInactive).Should().BeEmpty("la sortie locale est la");

        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, false));
        await SeenAsync(AlertEvents.SecoursInactive, AlertPhase.Problem);
        var problem = Of(AlertEvents.SecoursInactive).Single();
        problem.Detail.Should().Contain("vers /radio est désactivée").And.Contain("flux de secours").And.NotContain("127.0.0.1").And.NotContain("hackme");
        await Task.Delay(300);
        Of(AlertEvents.SecoursInactive).Should().HaveCount(1, "seul un changement d'état fait un signal");
        Of(AlertEvents.SecoursInactive, "AUTRE").Should().BeEmpty("AUTRE n'est pas couverte, meme sans sortie active");

        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, true));
        await SeenAsync(AlertEvents.SecoursInactive, AlertPhase.Resolved);

        // Station desactivee : arretee, son secours aussi : le suivi se clot sans message, meme si sa sortie est coupee.
        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, false));
        await HostingTestBed.EventuallyAsync(() => Of(AlertEvents.SecoursInactive).Count() == 3, "de nouveau sans source");
        using (var db = _database.Db()) await db.Stations.Where(s => s.Code == "RADIO").ExecuteUpdateAsync(u => u.SetProperty(s => s.IsEnabled, false));
        await SeenAsync(AlertEvents.SecoursInactive, AlertPhase.Cancelled);
        Of(AlertEvents.SecoursInactive).Count(s => s.Phase == AlertPhase.Resolved).Should().Be(1, "elle n'est pas revenue : aucune fin annoncee");
    }

    /// <summary>Stockage S3 des piges (ADR-0057) : retard, disque bas, heures disparues font un seul evenement, seuls les changements font un signal, la fin part quand tout est revenu.</summary>
    [SkippableFact]
    public async Task A_late_s3_upload_is_one_event_with_its_end_and_nothing_while_it_lasts()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        var ok = new Radio.Server.Core.Airchecks.AircheckArchiveStatus("RADIO", true, true, 0, 0, null, null, null, null, null, 1L << 40, 0, 0, 0, false, false, null, 0, 0, 0, null);
        var status = ok;
        _archiveStatus = code => code == "RADIO" ? status : null;
        await StartAsync("RADIO");
        await Task.Delay(300);
        Of(AlertEvents.AircheckArchive).Should().BeEmpty("tout va bien");

        status = ok with { Late = true, PendingFiles = 3, Problem = "3 fichier(s) de piges en attente d'envoi sur S3, depuis 2 h 10 min : Service S3 injoignable (réseau)." };
        await SeenAsync(AlertEvents.AircheckArchive, AlertPhase.Problem);
        Of(AlertEvents.AircheckArchive).Single().Detail.Should().Contain("3 fichier(s)").And.Contain("injoignable");
        status = status with { LowDisk = true, FreeBytes = 3L * 1024 * 1024 * 1024 };
        await HostingTestBed.EventuallyAsync(() => Of(AlertEvents.AircheckArchive).Count() == 2, "le disque baisse : un autre sujet du meme evenement");
        Of(AlertEvents.AircheckArchive).Last().Subject.Should().Be("disque");
        Of(AlertEvents.AircheckArchive).Last().Detail.Should().Contain("3 Go libres");
        await Task.Delay(300);
        Of(AlertEvents.AircheckArchive).Should().HaveCount(2, "pas de repetition tant que rien ne change");

        status = ok;
        await HostingTestBed.EventuallyAsync(() => Of(AlertEvents.AircheckArchive).Count(s => s.Phase == AlertPhase.Resolved) == 2, "fin des deux sujets");

        status = ok with { MissingHours = 4 };
        await HostingTestBed.EventuallyAsync(() => Of(AlertEvents.AircheckArchive).Any(s => s.Subject == "absentes" && s.Detail!.Contains("4 heure(s)")), "heures disparues du bucket");
    }

    [SkippableFact]
    public async Task Without_covered_stations_the_watcher_reads_nothing_about_the_secours()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await StartAsync("RADIO");
        using (var db = _database.Db()) await db.EncoderProfiles.ExecuteUpdateAsync(u => u.SetProperty(p => p.IsEnabled, false));
        await Task.Delay(500);
        Of(AlertEvents.SecoursInactive).Should().BeEmpty("le flux de secours n'est pas deploye");
    }

    [SkippableFact]
    public async Task A_station_that_does_not_start_is_signalled_with_its_reason_then_its_recovery()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        _bed.FailingCode = "AUTRE";
        await StartAsync("RADIO", "AUTRE");
        await SeenAsync(AlertEvents.StationDown, AlertPhase.Problem, "AUTRE");
        var problem = Of(AlertEvents.StationDown, "AUTRE").First();
        problem.Detail.Should().Contain("ne démarre pas");
        AlertText.Clean(problem.Detail).Should().NotContain("/srv/interne", "le chemin ne sort pas du serveur");

        _bed.FailingCode = null;
        await _manager!.RetryAsync("AUTRE");
        await SeenAsync(AlertEvents.StationDown, AlertPhase.Resolved, "AUTRE");
    }

    [SkippableFact]
    public async Task A_station_disabled_then_enabled_is_stopped_then_restarted_and_its_other_problems_close_quietly()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await StartAsync("RADIO", "AUTRE");
        await SeenAsync(AlertEvents.Silence, AlertPhase.Problem); // antenne vide : silence en cours

        using (var db = _database.Db()) await db.Stations.Where(s => s.Code == "RADIO").ExecuteUpdateAsync(u => u.SetProperty(s => s.IsEnabled, false));
        _manager!.Refresh();
        await SeenAsync(AlertEvents.StationStopped, AlertPhase.Problem);
        Of(AlertEvents.StationStopped).First().Detail.Should().Contain("désactivée");
        Of(AlertEvents.Silence).Should().Contain(s => s.Phase == AlertPhase.Cancelled, "son silence ne « revient » pas : il n'a plus de sens");
        Of(AlertEvents.Silence).Should().NotContain(s => s.Phase == AlertPhase.Resolved);

        using (var db = _database.Db()) await db.Stations.Where(s => s.Code == "RADIO").ExecuteUpdateAsync(u => u.SetProperty(s => s.IsEnabled, true));
        _manager.Refresh();
        await SeenAsync(AlertEvents.StationStopped, AlertPhase.Resolved);
    }

    [SkippableFact]
    public async Task An_output_that_loses_its_server_is_signalled_without_its_address()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await StartAsync("RADIO");
        await HostingTestBed.EventuallyAsync(() => _manager!.Get("RADIO")?.Encoders?.Statuses.Any(s => s.State == EncoderState.Streaming) == true, "sortie connectée", 30);
        _bed.Icecast.Dispose(); // le serveur de flux tombe
        await SeenAsync(AlertEvents.OutputDown, AlertPhase.Problem, "RADIO", 40);
        var problem = Of(AlertEvents.OutputDown).First();
        problem.Subject.Should().NotBeEmpty("le nom de la sortie");
        problem.Detail.Should().Contain(problem.Subject).And.NotContain("127.0.0.1").And.NotContain("hackme");
    }

    [SkippableFact]
    public async Task Only_what_the_server_saw_counts_as_an_unreadable_file_and_the_path_stays_home()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await StartAsync("RADIO");
        await HostingTestBed.EventuallyAsync(() => _manager!.Get("RADIO") is not null, "station à l'antenne");
        var service = _manager!.Get("RADIO")!.Service;
        service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "fichier", "Fichier illisible : /srv/audio/secret/titre.mp3", 1, "server"));
        service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "fichier", "texte libre d'un poste", 2, "client:julie"));
        service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "playlist", "autre genre d'incident", 3, "server"));
        var one = Of(AlertEvents.UnreadableFile).Should().ContainSingle().Subject;
        one.Phase.Should().Be(AlertPhase.Occurred);
        AlertText.Clean(one.Detail).Should().Be("Fichier illisible : titre.mp3");
    }

    [SkippableFact]
    public async Task Generation_failures_and_a_short_horizon_become_alerts_with_their_end()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await StartAsync("RADIO");
        await HostingTestBed.EventuallyAsync(() => _manager!.Get("RADIO") is not null, "station à l'antenne");
        var hosted = _manager!.Get("RADIO")!;
        int stationId = hosted.StationId;
        var clock = new Radio.Automation.ManualClock(new DateTime(2026, 9, 21, 1, 0, 0, DateTimeKind.Utc));
        var auto = new AutoGenerationService(stationId, "RADIO", GridResolver.FindTimeZone("Europe/Paris"), _database.Db, new SchedulingService(_database.Db), clock);
        var runtime = new StationRuntime { Service = hosted.Service, ActionHost = hosted.ActionHost, AutoGeneration = auto };
        await _watcher!.OnStoppingAsync(hosted);
        await _watcher.OnStartedAsync(runtime);
        var settings = new AutoGenerateSettings(true, new TimeOnly(3, 30), 1, 7);

        var (lease, _) = await GenerationLock.TryAcquireAsync(_database.Db, stationId, "un collègue", DateTime.UtcNow);
        await auto.RunAsync("essai", settings);
        var failed = Of(AlertEvents.GenerationFailed).Should().ContainSingle().Subject;
        failed.Phase.Should().Be(AlertPhase.Problem);
        failed.Detail.Should().Contain("une autre génération est en cours").And.NotContain("un collègue", "le nom d'un poste reste au journal");

        await lease!.DisposeAsync();
        await auto.RunAsync("essai", settings);
        Of(AlertEvents.GenerationFailed).Should().HaveCount(2);
        Of(AlertEvents.GenerationFailed).Last().Phase.Should().Be(AlertPhase.Resolved);
        var low = Of(AlertEvents.LowHorizon).Should().ContainSingle("rien de planifié sur cette station : horizon sous le seuil").Subject;
        low.Detail.Should().Contain("seuil 7 j");

        await auto.RunAsync("essai", new AutoGenerateSettings(true, new TimeOnly(3, 30), 1, 0));
        Of(AlertEvents.LowHorizon).Last().Phase.Should().Be(AlertPhase.Resolved, "seuil abaissé : l'horizon suffit");

        await _watcher.OnStoppingAsync(runtime);
    }

    [SkippableFact]
    public async Task Single_station_mode_follows_its_station_without_reading_the_table_of_stations()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        Station row;
        using (var db = _database.Db()) row = await db.Stations.AsNoTracking().SingleAsync(s => s.Code == "RADIO");
        await using var host = await StationHost.StartAsync(row, _bed.Options(multi: false) with { SilenceSeconds = 1 }, _database.Db);
        await using var watcher = new StationAlertWatcher(new SingleStationHosting(host.Runtime), () => throw new InvalidOperationException("la table n'a pas à être lue"), _signals.Enqueue, Quick, Quick, Quick);
        await watcher.StartAsync();
        await SeenAsync(AlertEvents.Silence, AlertPhase.Problem);
        _signals.Should().NotContain(s => s.StationCode == "AUTRE", "ce processus ne tient que RADIO");
    }

    [SkippableFact]
    public async Task The_whole_chain_from_a_real_station_to_discord_never_touches_the_air()
    {
        Skip.IfNot(_bed.Available, "ffmpeg introuvable");
        await using var discord = await FakeDiscord.StartAsync();
        using (var db = _database.Db())
        {
            db.AlertWebhooks.Add(new AlertWebhookRow { Name = "salon", Url = FakeDiscord.Url(), Events = "silence,fichier", MinSeverity = AlertSeverity.Info, GroupSeconds = 60 });
            await db.SaveChangesAsync();
        }
        // Discord muet et lent : l'antenne continue.
        discord.Respond = async (n, ctx, ct) =>
        {
            if (n == 1) await Task.Delay(300, ct);
            ctx.Response.StatusCode = 204;
        };
        await using var hub = new AlertHub(_database.Db, discord.Client(), new AlertHubOptions { Tick = TimeSpan.FromMilliseconds(100) });
        await hub.StartAsync();
        var options = _bed.Options() with { SilenceSeconds = 1 };
        _manager = new StationHostManager(_database.Db, (row, ct) => StationHost.StartAsync(row, options, _database.Db, null, ct),
            new StationHostingOptions { Mode = "list", Codes = new[] { "RADIO" }, PollInterval = TimeSpan.FromMilliseconds(200) });
        await _manager.StartAsync();
        _watcher = new StationAlertWatcher(_manager, _database.Db, hub.Raise, Quick, Quick, Quick);
        await _watcher.StartAsync();

        await HostingTestBed.EventuallyAsync(() => discord.Requests.Any(r => r.Titles.Contains("Silence à l'antenne")), "le salon apprend le silence", 30);
        var message = discord.Requests.First(r => r.Titles.Contains("Silence à l'antenne"));
        message.Body.Should().Contain("Radio RADIO (RADIO)").And.Contain("Heure de la station");
        _manager.Get("RADIO")!.Health!.Evaluate().Checks.Single(c => c.Name == "audio").Status.Should().Be(HealthStatus.Ok, "l'horloge audio tourne");
    }
}
