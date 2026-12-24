using System.Diagnostics;
using FluentAssertions;
using Microsoft.AspNetCore.Http;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Core.Alerts;
using Radio.Server.Data;
using Radio.Server.Tests.Hosting;
using Xunit;

namespace Radio.Server.Tests.Alerts;

/// <summary>
/// Le point critique d'ADR-0053 : une panne de Discord ne touche rien. Vrai serveur HTTP local (<see cref="FakeDiscord"/>), jamais Discord : filtre, 429 et Retry-After,
/// nouveaux essais puis abandon journalise, refus definitif, redirection non suivie, serveur muet sans effet sur l'appelant, files pleines, base coupee, secret absent du journal.
/// </summary>
public sealed class AlertHubTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly CapturedLog _log = new();
    private FakeDiscord _discord = null!;
    private AlertHub? _hub;
    private volatile bool _databaseDown;

    private RadioDbContext Db()
    {
        if (_databaseDown) throw new InvalidOperationException("base coupée (essai)");
        return _database.Db();
    }

    public async Task InitializeAsync()
    {
        _discord = await FakeDiscord.StartAsync();
        using var db = _database.Db();
        await db.Database.EnsureCreatedAsync();
        db.Stations.AddRange(new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" }, new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
        await db.SaveChangesAsync();
    }

    public async Task DisposeAsync()
    {
        if (_hub is not null) await _hub.DisposeAsync();
        await _discord.DisposeAsync();
        _database.Dispose();
        _log.All.Should().NotContain(FakeDiscord.Token, "le jeton n'entre jamais au journal, quoi qu'il arrive").And.NotContain("/webhooks/");
    }

    private async Task<int> AddWebhookAsync(string name, string? url = null, string stations = "", string? events = null, AlertSeverity severity = AlertSeverity.Info, int groupSeconds = 300, bool enabled = true)
    {
        using var db = _database.Db();
        var row = new AlertWebhookRow
        {
            Name = name,
            Url = url ?? FakeDiscord.Url(),
            Stations = stations,
            Events = events ?? string.Join(',', AlertEvents.All.Select(e => e.Key)),
            MinSeverity = severity,
            GroupSeconds = groupSeconds,
            IsEnabled = enabled,
        };
        db.AlertWebhooks.Add(row);
        await db.SaveChangesAsync();
        return row.Id;
    }

    private async Task<AlertHub> StartHubAsync(TimeSpan? timeout = null, Func<AlertHubOptions, AlertHubOptions>? tweak = null)
    {
        var options = new AlertHubOptions
        {
            Tick = TimeSpan.FromMilliseconds(20),
            ReloadEvery = TimeSpan.FromMilliseconds(200),
            MinSpacing = TimeSpan.FromMilliseconds(1),
            Backoff = new[] { TimeSpan.FromMilliseconds(20) },
            FlushOnStop = TimeSpan.FromMilliseconds(300),
        };
        _hub = new AlertHub(Db, _discord.Client(timeout), tweak?.Invoke(options) ?? options, _log);
        await _hub.StartAsync();
        return _hub;
    }

    private static AlertSignal Fact(string station = "RADIO", string detail = "Fichier illisible : a.mp3") => AlertSignal.Occurred(AlertEvents.UnreadableFile, station, detail);

    private Task EventuallyReceivedAsync(int count, int seconds = 10) => HostingTestBed.EventuallyAsync(() => _discord.Requests.Count >= count, $"{count} requête(s) reçue(s) par le faux Discord", seconds);

    [Fact]
    public async Task An_alert_reaches_the_webhooks_that_asked_for_it_and_only_those()
    {
        await AddWebhookAsync("technique", FakeDiscord.Url("100000000001"), stations: "RADIO", severity: AlertSeverity.Critical);
        await AddWebhookAsync("général", FakeDiscord.Url("100000000002"));
        await AddWebhookAsync("fichiers", FakeDiscord.Url("100000000003"), events: "fichier");
        await AddWebhookAsync("éteint", FakeDiscord.Url("100000000004"), enabled: false);
        var hub = await StartHubAsync();

        hub.Raise(Fact()); // attention, RADIO : ni « technique » (gravite), ni « éteint »
        await EventuallyReceivedAsync(2);
        await Task.Delay(200);
        _discord.Requests.Select(r => r.Path).Should().BeEquivalentTo(new[] { "/api/webhooks/100000000002/" + FakeDiscord.Token, "/api/webhooks/100000000003/" + FakeDiscord.Token });
        _discord.Requests.Should().OnlyContain(r => r.OriginalHost == "discord.com");

        hub.Raise(AlertSignal.Problem(AlertEvents.GenerationFailed, "AUTRE", "échec"));
        await EventuallyReceivedAsync(3);
        await Task.Delay(200);
        _discord.Requests.Last().Path.Should().Contain("100000000002", "« technique » n'a que RADIO et « fichiers » pas cet événement");
        _discord.Requests.Last().Titles.Should().Equal("Génération en échec");
    }

    [Fact]
    public async Task A_429_is_respected_then_the_message_goes_through()
    {
        int id = await AddWebhookAsync("salon");
        _discord.Respond = (n, ctx, _) =>
        {
            if (n > 1) return FakeDiscord.Status(ctx, StatusCodes.Status204NoContent);
            ctx.Response.Headers["Retry-After"] = "1";
            return FakeDiscord.Status(ctx, StatusCodes.Status429TooManyRequests);
        };
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await EventuallyReceivedAsync(2);
        var requests = _discord.Requests;
        (requests[1].AtUtc - requests[0].AtUtc).Should().BeGreaterThanOrEqualTo(TimeSpan.FromMilliseconds(950), "rien avant la fin de Retry-After");
        await HostingTestBed.EventuallyAsync(() => hub.StatusOf(id)?.Sent == 1, "message compté comme envoyé");
        hub.StatusOf(id)!.Abandoned.Should().Be(0);
    }

    [Fact]
    public async Task A_429_can_give_its_wait_in_the_body_with_decimals()
    {
        await AddWebhookAsync("salon");
        _discord.Respond = async (n, ctx, ct) =>
        {
            if (n > 1) { ctx.Response.StatusCode = StatusCodes.Status204NoContent; return; }
            ctx.Response.StatusCode = StatusCodes.Status429TooManyRequests;
            await ctx.Response.WriteAsync("{\"message\":\"You are being rate limited.\",\"retry_after\":0.6,\"global\":false}", ct);
        };
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await EventuallyReceivedAsync(2);
        (_discord.Requests[1].AtUtc - _discord.Requests[0].AtUtc).Should().BeGreaterThanOrEqualTo(TimeSpan.FromMilliseconds(550));
    }

    [Fact]
    public async Task A_very_long_retry_after_abandons_the_message_and_stays_silent_until_then()
    {
        int id = await AddWebhookAsync("salon", groupSeconds: 30);
        _discord.Respond = (_, ctx, _) =>
        {
            ctx.Response.Headers["Retry-After"] = "3600";
            return FakeDiscord.Status(ctx, StatusCodes.Status429TooManyRequests);
        };
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await EventuallyReceivedAsync(1);
        await HostingTestBed.EventuallyAsync(() => hub.StatusOf(id)?.Abandoned == 1, "abandon compté");
        hub.Raise(AlertSignal.Occurred(AlertEvents.ServerStarted, null, "démarré"));
        await Task.Delay(300);
        _discord.Requests.Should().HaveCount(1, "plus rien vers Discord pendant la pause demandée");
        _log.All.Should().Contain("salon").And.Contain("Discord limite les envois");
    }

    [Fact]
    public async Task Failures_are_retried_a_few_times_then_abandoned_with_a_log_line()
    {
        int id = await AddWebhookAsync("salon");
        _discord.Respond = (_, ctx, _) => FakeDiscord.Status(ctx, StatusCodes.Status503ServiceUnavailable);
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await HostingTestBed.EventuallyAsync(() => hub.StatusOf(id)?.Abandoned == 1, "abandon après les essais");
        _discord.Requests.Should().HaveCount(new AlertHubOptions().MaxAttempts);
        _log.All.Should().Contain("abandonné").And.Contain("salon").And.Contain("Discord répond 503");
        hub.StatusOf(id)!.LastFailure.Should().Contain("503");
    }

    [Fact]
    public async Task A_definitive_refusal_is_not_retried_and_pauses_the_webhook()
    {
        int id = await AddWebhookAsync("salon");
        _discord.Respond = (_, ctx, _) => FakeDiscord.Status(ctx, StatusCodes.Status404NotFound);
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await HostingTestBed.EventuallyAsync(() => hub.StatusOf(id)?.Abandoned == 1, "refus compté");
        hub.Raise(AlertSignal.Occurred(AlertEvents.ServerStarted, null, "démarré"));
        await Task.Delay(300);
        _discord.Requests.Should().ContainSingle("un webhook supprimé n'est pas relancé");
        hub.StatusOf(id)!.LastFailure.Should().Contain("404");
    }

    [Fact]
    public async Task A_redirect_is_never_followed()
    {
        int id = await AddWebhookAsync("salon");
        _discord.Respond = (_, ctx, _) =>
        {
            ctx.Response.Headers.Location = "/ailleurs/adresse-interne";
            return FakeDiscord.Status(ctx, StatusCodes.Status302Found);
        };
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await HostingTestBed.EventuallyAsync(() => hub.StatusOf(id)?.Abandoned == 1, "redirection refusée");
        _discord.Requests.Should().ContainSingle().Which.Path.Should().StartWith("/api/webhooks/", "la cible de la redirection n'a jamais été appelée");
        hub.StatusOf(id)!.LastFailure.Should().Contain("redirection");
    }

    [Fact]
    public async Task A_silent_discord_never_slows_the_caller_nor_the_other_webhooks_and_never_holds_the_stop()
    {
        await AddWebhookAsync("muet", FakeDiscord.Url("100000000001"));
        await AddWebhookAsync("vivant", FakeDiscord.Url("100000000002"));
        _discord.Respond = async (_, ctx, ct) =>
        {
            if (ctx.Request.Path.Value!.Contains("100000000001")) await Task.Delay(Timeout.Infinite, ct); // ne repond jamais
            ctx.Response.StatusCode = StatusCodes.Status204NoContent;
        };
        var hub = await StartHubAsync(TimeSpan.FromSeconds(1), o => o with { Backoff = new[] { TimeSpan.FromSeconds(30) } });

        var watch = Stopwatch.StartNew();
        for (int i = 0; i < 100_000; i++) hub.Raise(Fact(detail: "Fichier illisible : " + (i % 3) + ".mp3"));
        watch.Stop();
        watch.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(2), "un appel de l'antenne n'attend jamais le réseau : 100 000 signaux pendant que Discord ne répond pas");

        await HostingTestBed.EventuallyAsync(() => _discord.Requests.Any(r => r.Path.Contains("100000000002")), "l'autre webhook reçoit quand même");
        var stop = Stopwatch.StartNew();
        await hub.DisposeAsync();
        _hub = null;
        stop.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(3), "le serveur s'arrête même si Discord ne répond pas");
    }

    [Fact]
    public async Task A_closed_port_is_a_failure_like_any_other_and_nothing_throws()
    {
        await AddWebhookAsync("salon");
        var unreachable = await FakeDiscord.StartAsync();
        var client = unreachable.Client(TimeSpan.FromSeconds(1));
        await unreachable.DisposeAsync(); // plus personne n'ecoute
        DiscordWebhookUrl.TryParse(FakeDiscord.Url(), out var url).Should().BeTrue();
        var result = await client.SendAsync(url!, "{}");
        result.Outcome.Should().Be(DiscordSendOutcome.Failed);
        result.Reason.Should().NotContain(FakeDiscord.Token).And.NotContain("webhooks");
    }

    [Fact]
    public async Task A_full_signal_queue_drops_the_oldest_without_blocking_nor_throwing()
    {
        await AddWebhookAsync("salon", events: "fichier");
        await using var hub = new AlertHub(Db, _discord.Client(), new AlertHubOptions { SignalCapacity = 8, Tick = TimeSpan.FromMilliseconds(20), MinSpacing = TimeSpan.Zero }, _log);
        for (int i = 0; i < 100; i++) hub.Raise(Fact(detail: $"fichier {i}"));
        hub.DroppedSignals.Should().Be(92);
        await hub.StartAsync();
        await EventuallyReceivedAsync(1);
        string text = _discord.Requests[0].Body;
        text.Should().Contain("fichier 92").And.NotContain("fichier 91", "le plus ancien part d'abord");
        await HostingTestBed.EventuallyAsync(() => _log.All.Contains("écarté"), "perte journalisée");
    }

    [Fact]
    public async Task A_full_send_queue_drops_the_oldest_and_says_so()
    {
        int id = await AddWebhookAsync("salon");
        var release = new TaskCompletionSource();
        _discord.Respond = async (_, ctx, ct) =>
        {
            await release.Task.WaitAsync(ct);
            ctx.Response.StatusCode = StatusCodes.Status204NoContent;
        };
        var hub = await StartHubAsync(TimeSpan.FromSeconds(30), o => o with { QueueCapacity = 2, MaxEmbedsPerMessage = 1 });
        // Des evenements differents : le regroupement les laisse tous passer.
        foreach (var ev in AlertEvents.All.Where(e => !e.HasEnd)) foreach (var st in new[] { "RADIO", "AUTRE", "A", "B", "C" }) hub.Raise(AlertSignal.Occurred(ev, st, "détail"));
        await HostingTestBed.EventuallyAsync(() => hub.StatusOf(id)?.Abandoned > 0, "file pleine");
        _log.All.Should().Contain("file pleine");
        release.SetResult();
    }

    [Fact]
    public async Task Long_messages_stay_under_the_discord_size_limit_when_several_go_together()
    {
        await AddWebhookAsync("salon");
        _discord.Respond = async (n, ctx, ct) =>
        {
            if (n == 1) await Task.Delay(300, ct); // laisse la file se remplir
            ctx.Response.StatusCode = StatusCodes.Status204NoContent;
        };
        var hub = await StartHubAsync();
        foreach (var ev in AlertEvents.All.Where(e => !e.HasEnd)) foreach (var st in new[] { "RADIO", "AUTRE", "A", "B", "C", "D" }) hub.Raise(AlertSignal.Occurred(ev, st, new string('x', 900)));
        await HostingTestBed.EventuallyAsync(() => _discord.Requests.Sum(r => r.Embeds.Count()) >= 12, "tout est arrivé");
        foreach (var r in _discord.Requests) r.Embeds.Sum(e => (e.GetProperty("description").GetString() ?? "").Length + 300).Should().BeLessThan(6000);
        _discord.Requests.Should().OnlyContain(r => r.Embeds.Count() <= 5);
    }

    [Fact]
    public async Task A_database_outage_keeps_the_known_webhooks_and_says_it_once()
    {
        await AddWebhookAsync("salon", events: "base,fichier");
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await EventuallyReceivedAsync(1);

        _databaseDown = true;
        await HostingTestBed.EventuallyAsync(() => _log.All.Contains("webhooks illisibles"), "panne de base journalisée");
        hub.Raise(AlertSignal.Problem(AlertEvents.Database, "RADIO", "La base de données ne répond plus."));
        await EventuallyReceivedAsync(2, 45); // confirmation de 30 s de l'evenement
        _discord.Requests.Last().Titles.Should().Equal("Base de données injoignable");
        _log.Lines.Count(l => l.Contains("webhooks illisibles")).Should().Be(1, "une ligne, pas une par relecture");
        _databaseDown = false;
        await HostingTestBed.EventuallyAsync(() => _log.All.Contains("de nouveau lisibles"), "retour journalisé");
    }

    [Fact]
    public async Task An_older_sqlite_base_receives_the_table()
    {
        using (var db = _database.Db())
        {
            await db.Database.ExecuteSqlRawAsync("DROP TABLE \"AlertWebhooks\"");
            await db.InitializeSchemaAsync();
        }
        int id = await AddWebhookAsync("salon");
        (await new AlertWebhookService(Db).GetAsync(id))!.Name.Should().Be("salon");
    }

    [Fact]
    public async Task A_hub_with_no_table_yet_does_nothing_and_breaks_nothing()
    {
        // Migration pas encore passee : la table manque, l'antenne n'en sait rien.
        var failing = new AlertHub(() => throw new InvalidOperationException("table manquante"), _discord.Client(), new AlertHubOptions { Tick = TimeSpan.FromMilliseconds(20), FirstLoadWait = TimeSpan.FromSeconds(2), FlushOnStop = TimeSpan.FromMilliseconds(100) }, _log);
        await failing.StartAsync();
        failing.Raise(Fact());
        await Task.Delay(100);
        await failing.DisposeAsync();
        _discord.Requests.Should().BeEmpty();
    }

    [Fact]
    public async Task A_stored_address_that_is_not_valid_is_never_called()
    {
        await AddWebhookAsync("trafiqué", $"http://127.0.0.1:{_discord.Port}/api/webhooks/1/{FakeDiscord.Token}");
        var hub = await StartHubAsync();
        hub.Raise(Fact());
        await HostingTestBed.EventuallyAsync(() => _log.All.Contains("adresse enregistrée n'est pas valide"), "webhook ignoré et journalisé");
        await Task.Delay(100);
        _discord.Requests.Should().BeEmpty("une base modifiée à la main ne fait pas appeler une adresse interne");
    }

    [Fact]
    public async Task Changes_are_picked_up_without_a_restart()
    {
        int id = await AddWebhookAsync("salon", events: "fichier");
        var hub = await StartHubAsync(tweak: o => o with { ReloadEvery = TimeSpan.FromHours(1) });
        hub.Raise(Fact());
        await EventuallyReceivedAsync(1);

        using (var db = _database.Db())
        {
            var row = await db.AlertWebhooks.FindAsync(id);
            row!.Events = "demarrage";
            row.Url = FakeDiscord.Url("100000000009");
            await db.SaveChangesAsync();
        }
        hub.Refresh();
        await Task.Delay(200);
        hub.Raise(AlertSignal.Occurred(AlertEvents.ServerStarted, null, "démarré"));
        await EventuallyReceivedAsync(2);
        _discord.Requests[1].Path.Should().Contain("100000000009", "nouvelle adresse");
    }

    [Fact]
    public async Task The_server_start_is_announced_once_for_a_burst_of_restarts()
    {
        await AddWebhookAsync("salon", events: "demarrage");
        var now = new DateTime(2026, 11, 5, 12, 0, 0, DateTimeKind.Utc);
        var hub = await StartHubAsync(tweak: o => o with { UtcNow = () => now });
        await hub.RaiseServerStartedAsync(null, "1.2.3", 2);
        await EventuallyReceivedAsync(1);
        _discord.Requests[0].Body.Should().Contain("version 1.2.3").And.Contain("2 station(s)");

        // Un processus qui redemarre en boucle : la date est gardee en base, elle survit au processus.
        now = now.AddMinutes(1);
        await hub.RaiseServerStartedAsync(null, "1.2.3", 2);
        now = now.AddMinutes(1);
        await hub.RaiseServerStartedAsync(null, "1.2.3", 2);
        await Task.Delay(100);
        _discord.Requests.Should().HaveCount(1);

        now = now.AddMinutes(10);
        await hub.RaiseServerStartedAsync(null, "1.2.3", 2);
        await EventuallyReceivedAsync(2);
        _discord.Requests[1].Body.Should().Contain("2 autre(s) redémarrage(s)");
    }

    [Fact]
    public async Task What_is_still_queued_goes_out_when_the_server_stops()
    {
        await AddWebhookAsync("salon");
        var hub = await StartHubAsync();
        await hub.DisposeAsync();
        _hub = null;
        hub.Raise(Fact());
        _discord.Requests.Should().BeEmpty("plus rien n'entre après l'arrêt");

        var second = new AlertHub(Db, _discord.Client(), new AlertHubOptions { Tick = TimeSpan.FromSeconds(30), FlushOnStop = TimeSpan.FromSeconds(2), MinSpacing = TimeSpan.Zero }, _log);
        await second.StartAsync();
        await Task.Delay(100); // premier tour passe : la configuration est appliquee au tour suivant, celui de l'arret
        second.Raise(Fact());
        await second.DisposeAsync();
        _discord.Requests.Should().ContainSingle("le dernier tour envoie ce qui attend");
    }
}
