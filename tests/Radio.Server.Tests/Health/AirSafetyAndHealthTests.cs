using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Health;
using Xunit;

namespace Radio.Server.Tests.Health;

public sealed class FakeAirSafetyActions : IAirSafetyActions
{
    public readonly List<string> Calls = new();
    public bool HoldsAir { get; set; } = true;
    public PlayoutMode Mode { get; set; } = PlayoutMode.Auto;
    public bool HasPendingEntries { get; set; } = true;
    public bool IsPlaying { get; set; } = true;
    public int FillResult { get; set; } = 3;
    public void PlayNext() => Calls.Add("playnext");
    public void Resume() => Calls.Add("resume");
    public Task<int> EmergencyFillAsync(int count, CancellationToken ct) { Calls.Add("fill:" + count); HasPendingEntries = FillResult > 0; return Task.FromResult(FillResult); }
    public void Incident(string kind, string message) => Calls.Add("incident:" + kind);
    public Task TriggerSilenceActionsAsync(CancellationToken ct) { Calls.Add("actions"); return Task.CompletedTask; }
}

/// <summary>Escalade de la securite d'antenne (horloge passee a la main) et agregation de sante.</summary>
public sealed class AirSafetyAndHealthTests
{
    private static readonly DateTime T0 = new(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc);

    [Fact]
    public async Task Silence_escalates_after_the_grace_then_every_step_and_stops_when_sound_returns()
    {
        var a = new FakeAirSafetyActions();
        var m = new AirSafetyMonitor(a, new AirSafetyOptions(TimeSpan.FromSeconds(5), TimeSpan.FromSeconds(15)));
        m.OnSilenceStarted(T0);
        a.Calls.Should().Equal("incident:silence", "actions");
        await m.TickAsync(DateTime.UtcNow.AddSeconds(2));
        a.Calls.Should().HaveCount(2, "dans la grace : rien");
        await m.TickAsync(DateTime.UtcNow.AddSeconds(6));
        a.Calls.Should().Contain("playnext").And.Contain("incident:silence-action");
        int after1 = a.Calls.Count;
        await m.TickAsync(DateTime.UtcNow.AddSeconds(10));
        a.Calls.Should().HaveCount(after1, "palier suivant a +15 s");
        a.IsPlaying = false;
        await m.TickAsync(DateTime.UtcNow.AddSeconds(22));
        a.Calls.Should().Contain("resume");
        m.Interventions.Should().Be(2);
        m.OnSilenceEnded(T0, TimeSpan.FromSeconds(40));
        a.Calls.Last().Should().Be("incident:silence-fin");
        m.IsEscalating.Should().BeFalse();
        await m.TickAsync(DateTime.UtcNow.AddSeconds(60));
        m.Interventions.Should().Be(2, "plus d'escalade apres le retour du son");
    }

    [Fact]
    public async Task Empty_playlist_gets_an_emergency_fill_before_playing()
    {
        var a = new FakeAirSafetyActions { HasPendingEntries = false, IsPlaying = false };
        var m = new AirSafetyMonitor(a, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(15), EmergencyItems: 4));
        m.OnSilenceStarted(T0);
        await m.TickAsync(DateTime.UtcNow.AddSeconds(1));
        a.Calls.Should().ContainInOrder("fill:4", "incident:silence-secours", "resume");

        var b = new FakeAirSafetyActions { HasPendingEntries = false, FillResult = 0 };
        var m2 = new AirSafetyMonitor(b, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(15)));
        m2.OnSilenceStarted(T0);
        await m2.TickAsync(DateTime.UtcNow.AddSeconds(1));
        b.Calls.Should().Contain("fill:5").And.NotContain("playnext").And.NotContain("resume", "rien a jouer : on ne fait pas semblant");
    }

    [Fact]
    public async Task Station_with_nothing_to_draw_spaces_its_attempts_and_writes_one_incident_until_the_reminder()
    {
        var a = new FakeAirSafetyActions { HasPendingEntries = false, FillResult = 0, IsPlaying = false };
        var m = new AirSafetyMonitor(a, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(15), EmptyRetryMax: TimeSpan.FromMinutes(2), EmptyReminder: TimeSpan.FromHours(1)));
        m.OnSilenceStarted(T0);
        var t = DateTime.UtcNow.AddSeconds(1);
        int Fills() => a.Calls.Count(c => c.StartsWith("fill"));
        int Incidents() => a.Calls.Count(c => c == "incident:silence-secours");

        await m.TickAsync(t);
        Fills().Should().Be(1);
        Incidents().Should().Be(1, "le premier echec se signale");

        await m.TickAsync(t.AddSeconds(29));
        Fills().Should().Be(1, "premier essai suivant a +30 s, plus a +15 s");
        await m.TickAsync(t.AddSeconds(30));
        Fills().Should().Be(2);
        await m.TickAsync(t.AddSeconds(89));
        Fills().Should().Be(2, "puis +60 s");
        await m.TickAsync(t.AddSeconds(90));
        Fills().Should().Be(3);
        await m.TickAsync(t.AddSeconds(210));
        Fills().Should().Be(4, "plafond de 2 min");
        await m.TickAsync(t.AddSeconds(329));
        Fills().Should().Be(4);
        await m.TickAsync(t.AddSeconds(330));
        Fills().Should().Be(5);
        Incidents().Should().Be(1, "un seul incident tant que rien ne change");

        await m.TickAsync(t.AddSeconds(3700));
        Incidents().Should().Be(2, "un rappel par heure");
    }

    [Fact]
    public async Task Line_added_to_an_empty_station_is_served_without_waiting_for_the_next_attempt()
    {
        var a = new FakeAirSafetyActions { HasPendingEntries = false, FillResult = 0, IsPlaying = false };
        var m = new AirSafetyMonitor(a, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(15)));
        m.OnSilenceStarted(T0);
        var t = DateTime.UtcNow.AddSeconds(1);
        await m.TickAsync(t);
        await m.TickAsync(t.AddSeconds(30));
        a.Calls.Should().NotContain("resume");

        a.HasPendingEntries = true;
        await m.TickAsync(t.AddSeconds(31));
        a.Calls.Should().Contain("resume", "une ligne de playlist n'attend pas le prochain essai");
    }

    [Fact]
    public async Task Music_that_appears_at_the_next_attempt_restarts_the_station_and_a_new_silence_reports_again()
    {
        var a = new FakeAirSafetyActions { HasPendingEntries = false, FillResult = 0, IsPlaying = false };
        var m = new AirSafetyMonitor(a, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(15)));
        m.OnSilenceStarted(T0);
        var t = DateTime.UtcNow.AddSeconds(1);
        await m.TickAsync(t);

        a.FillResult = 3;
        await m.TickAsync(t.AddSeconds(30));
        a.Calls.Should().Contain("resume");
        a.Calls.Count(c => c == "incident:silence-secours").Should().Be(2, "l'echec, puis le remplissage");

        m.OnSilenceEnded(T0, TimeSpan.FromSeconds(40));
        a.HasPendingEntries = false;
        a.FillResult = 0;
        m.OnSilenceStarted(T0);
        await m.TickAsync(DateTime.UtcNow.AddSeconds(1));
        a.Calls.Count(c => c == "incident:silence-secours").Should().Be(3, "un nouveau silence se signale de nouveau");
    }

    [Fact]
    public async Task No_automatic_action_when_a_studio_holds_the_air_or_in_assist_or_live()
    {
        var studio = new FakeAirSafetyActions { HoldsAir = false };
        var m = new AirSafetyMonitor(studio, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(1)));
        m.OnSilenceStarted(T0);
        await m.TickAsync(DateTime.UtcNow.AddSeconds(1));
        await m.TickAsync(DateTime.UtcNow.AddSeconds(3));
        studio.Calls.Should().NotContain("playnext").And.NotContain("resume").And.NotContain(c => c.StartsWith("fill"));
        studio.Calls.Count(c => c == "incident:silence").Should().Be(2, "l'incident initial et un seul rappel");
        m.Interventions.Should().Be(0);

        var live = new FakeAirSafetyActions { Mode = PlayoutMode.Live };
        var m2 = new AirSafetyMonitor(live, new AirSafetyOptions(TimeSpan.Zero, TimeSpan.FromSeconds(1)));
        m2.OnSilenceStarted(T0);
        await m2.TickAsync(DateTime.UtcNow.AddSeconds(1));
        live.Calls.Should().NotContain("playnext");
        live.Calls.Should().Contain("actions", "les actions configurees par l'exploitant tournent quand meme");
    }

    [Fact]
    public void Health_report_takes_the_worst_status_and_progress_checks_detect_a_stall()
    {
        var monitor = new HealthMonitor();
        var reports = new List<HealthReportDto>();
        monitor.StatusChanged += reports.Add;
        long counter = 0;
        var now = T0;
        monitor.Register("audio", HealthMonitor.Progress("audio", () => counter, TimeSpan.FromSeconds(5), () => now));
        var db = HealthStatus.Ok;
        monitor.Register("base", () => (db, db == HealthStatus.Ok ? "ok" : "dégradée"));
        monitor.Register("casse", (Func<HealthCheckDto>)(() => throw new InvalidOperationException("boum")));

        var r = monitor.Evaluate();
        r.Status.Should().Be(HealthStatus.Failed, "un controle qui leve est une panne");
        r.Checks.Should().HaveCount(3);
        r.Checks.Single(c => c.Name == "casse").Message.Should().Contain("boum");

        var monitor2 = new HealthMonitor();
        monitor2.Register("audio", HealthMonitor.Progress("audio", () => counter, TimeSpan.FromSeconds(5), () => now));
        monitor2.Register("base", () => (db, "x"));
        monitor2.Evaluate().Status.Should().Be(HealthStatus.Ok);
        counter = 10; now = now.AddSeconds(3);
        monitor2.Evaluate().Status.Should().Be(HealthStatus.Ok);
        now = now.AddSeconds(6);
        monitor2.Evaluate().Status.Should().Be(HealthStatus.Failed, "le compteur audio n'a pas bouge depuis 6 s");
        counter = 11;
        db = HealthStatus.Degraded;
        var r2 = monitor2.Evaluate();
        r2.Status.Should().Be(HealthStatus.Degraded);
        r2.IsHealthy.Should().BeTrue("degrade = on nourrit encore le watchdog");
    }

    [Fact]
    public void Systemd_notifier_is_a_no_op_without_socket_and_formats_messages()
    {
        using var n = new SystemdNotifier(notifySocket: null, watchdogUsec: "60000000");
        n.IsEnabled.Should().BeFalse();
        n.WatchdogInterval.Should().Be(TimeSpan.FromSeconds(60));
        n.FeedInterval.Should().Be(TimeSpan.FromSeconds(30));
        n.Ready("a l'antenne").Should().BeFalse("pas de socket : rien n'est envoye, rien ne leve");
        n.Watchdog().Should().BeFalse();
        SystemdNotifier.Format("READY=1", "STATUS=ok").Should().Be("READY=1\nSTATUS=ok\n");
    }
}
