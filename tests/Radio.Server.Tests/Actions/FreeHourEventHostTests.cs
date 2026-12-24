using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core.Actions;
using Xunit;

namespace Radio.Server.Tests.Actions;

/// <summary>
/// Garde des evenements a heure fixe pendant une heure libre (complement ADR-0011 du 2026-11-17), sur le vrai moteur d'actions : seul un
/// evenement tire a son heure est adapte, et seulement quand une heure libre est a l'antenne ; ce qui ne coupe pas passe tel quel ; une liaison, « tirer
/// maintenant » ou une erreur de lecture laissent l'action passer comme avant.
/// </summary>
public sealed class FreeHourEventHostTests
{
    private static readonly DateTime T0 = new(2026, 11, 17, 20, 0, 0, DateTimeKind.Utc);

    private sealed class Recorder : IActionHost
    {
        public readonly List<string> Calls = new();
        public Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
        { Calls.Add($"InsertMedia {position} {timing} {fixedTimeUtc:HH:mm}"); return Task.CompletedTask; }
        public Task<int> InsertFromSourceAsync(int? categoryId, int? virtualFolderId, int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
        { Calls.Add($"InsertFromSource {position} {timing} {fixedTimeUtc:HH:mm}"); return Task.FromResult(count); }
        public Task<int> InsertListAsync(string list, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, DateTime nominalUtc, CancellationToken ct)
        { Calls.Add($"InsertList {list} {position} {timing} {fixedTimeUtc:HH:mm}"); return Task.FromResult(2); }
        public void PlayNext() => Calls.Add("PlayNext");
        public void Fade(TimeSpan? fade) => Calls.Add("Fade");
        public void Stop(bool fade) => Calls.Add("Stop");
        public void SkipNext() => Calls.Add("SkipNext");
        public void Resume() => Calls.Add("Resume");
        public void SetMode(PlayoutMode mode) => Calls.Add($"SetMode {mode}");
        public void TriggerCart(string? page, int index) => Calls.Add("TriggerCart");
        public void StopCarts(bool fade) => Calls.Add("StopCarts");
        public void Log(string level, string message) => Calls.Add("Log");
    }

    private const string Everything = "InsertList list=PUB15 position=Top timing=Hard; InsertList list=PUB45 position=Next timing=Soft; InsertMedia file=sim:1000/j position=Top timing=Hard; "
        + "InsertFromSource category=1 count=1 position=Next timing=Normal; PlayNext; Fade; Stop; SkipNext; Resume; SetMode mode=Live; Log level=Info message=x";

    private static (ActionEngine Engine, Recorder Inner, List<IncidentDto> Incidents, ManualClock Clock, Func<int> Asked) Build(Func<DateTime?> free, bool throws = false)
    {
        var inner = new Recorder();
        var incidents = new List<IncidentDto>();
        var clock = new ManualClock(T0.AddMinutes(14));
        int asked = 0;
        var host = new FreeHourEventHost(inner, _ =>
        {
            asked++;
            return throws ? throw new InvalidOperationException("base injoignable") : Task.FromResult(free());
        }, incidents.Add, TimeZoneInfo.Utc, () => clock.UtcNow);
        var engine = new ActionEngine(host, clock, TimeZoneInfo.Utc, new ActionEngineOptions(Poll: TimeSpan.FromHours(1)));
        engine.EventFired += FreeHourEventHost.EnterEvent;
        engine.SetEvents(new[] { new ScheduledEvent { Id = 1, Name = "Écran de :15", Schedule = EventSchedule.Hourly("15", leadSeconds: 30), Actions = ActionList.ParseText(Everything) } });
        engine.SetBindings(new[] { new TriggerBinding { Id = 1, Kind = TriggerKind.Button, Key = "b", Name = "Bouton", Actions = ActionList.ParseText(Everything) } });
        return (engine, inner, incidents, clock, () => asked);
    }

    private static string[] Unchanged(string at = "20:15") => new[]
    {
        $"InsertList PUB15 Top Hard {at}", $"InsertList PUB45 Next Soft {at}", $"InsertMedia Top Hard {at}", "InsertFromSource Next Normal ",
        "PlayNext", "Fade", "Stop", "SkipNext", "Resume", "SetMode Live", "Log",
    };

    [Fact]
    public async Task A_timed_event_during_a_free_hour_is_shifted_or_skipped_and_says_so()
    {
        var (engine, inner, incidents, clock, asked) = Build(() => T0);
        clock.Set(T0.AddMinutes(14).AddSeconds(30));
        (await engine.TickAsync()).Should().Be(1);
        inner.Calls.Should().Equal("InsertList PUB15 Top Normal ", "InsertList PUB45 Next Soft 20:15", "InsertMedia Top Normal ", "InsertFromSource Next Normal ", "SetMode Live", "Log");
        asked().Should().Be(7, "deux insertions à heure fixe et cinq coupures : rien d'autre ne pose la question");
        incidents.Select(i => i.Message).Should().Equal(
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : l'écran « PUB15 » passe sans heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre.",
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : l'élément inséré passe sans heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre.",
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : « PlayNext » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.",
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : « Fade » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.",
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : « Stop » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.",
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : « SkipNext » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.",
            "Événement « Écran de :15 » de 20:15 pendant l'heure libre de 20 h : « Resume » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.");
        incidents.Should().OnlyContain(i => i.Kind == "programmation");
        engine.Dispose();
    }

    [Fact]
    public async Task A_binding_or_a_manual_fire_after_a_timed_event_runs_as_before_even_during_a_free_hour()
    {
        var (engine, inner, incidents, clock, asked) = Build(() => T0);
        clock.Set(T0.AddMinutes(14).AddSeconds(30));
        await engine.TickAsync();
        inner.Calls.Clear();
        incidents.Clear();
        int before = asked();

        await engine.TriggerAsync(TriggerKind.Button, "b");
        inner.Calls.Should().Equal(Unchanged("20:14"), "un bouton est un geste voulu");
        inner.Calls.Clear();
        await engine.FireEventAsync("Écran de :15");
        inner.Calls.Should().Equal(Unchanged("20:14"), "« tirer maintenant » aussi");
        asked().Should().Be(before, "la question ne se pose pas hors d'un événement tiré à son heure");
        incidents.Should().BeEmpty();
        engine.Dispose();
    }

    [Fact]
    public async Task Without_a_free_hour_on_air_or_when_the_question_fails_a_timed_event_runs_exactly_as_before()
    {
        foreach (bool throws in new[] { false, true })
        {
            var (engine, inner, incidents, clock, _) = Build(() => null, throws);
            clock.Set(T0.AddMinutes(14).AddSeconds(30));
            (await engine.TickAsync()).Should().Be(1);
            inner.Calls.Should().Equal(Unchanged());
            incidents.Should().BeEmpty();
            engine.Dispose();
        }
    }

    private static async Task<(Recorder Inner, List<IncidentDto> Incidents, TimeSpan Took)> FireAsync(string actions, Func<CancellationToken, Task<DateTime?>> free, TimeSpan? timeout = null)
    {
        var inner = new Recorder();
        var incidents = new List<IncidentDto>();
        var clock = new ManualClock(T0.AddMinutes(14));
        var engine = new ActionEngine(new FreeHourEventHost(inner, free, incidents.Add, TimeZoneInfo.Utc, () => clock.UtcNow, lookupTimeout: timeout), clock, TimeZoneInfo.Utc,
            new ActionEngineOptions(Poll: TimeSpan.FromHours(1)));
        engine.EventFired += FreeHourEventHost.EnterEvent;
        engine.SetEvents(new[] { new ScheduledEvent { Id = 1, Name = "Écran de :15", Schedule = EventSchedule.Hourly("15", leadSeconds: 30), Actions = ActionList.ParseText(actions) } });
        clock.Set(T0.AddMinutes(14).AddSeconds(30));
        var sw = System.Diagnostics.Stopwatch.StartNew();
        (await engine.TickAsync()).Should().Be(1);
        sw.Stop();
        engine.Dispose();
        return (inner, incidents, sw.Elapsed);
    }

    [Fact]
    public async Task A_screen_placed_at_the_end_at_a_fixed_time_during_a_free_hour_goes_after_the_line_on_air_not_behind_the_next_hour()
    {
        // Relecture : en position « fin », sans heure fixe, l'ecran se rangeait derriere l'heure suivante deja chargee et ses spots passaient tard, ou pas.
        var (inner, incidents, _) = await FireAsync("InsertList list=PUB15 position=End timing=Hard; InsertList list=PUB45 position=End timing=Normal", _ => Task.FromResult<DateTime?>(T0));
        inner.Calls.Should().Equal("InsertList PUB15 Top Normal ", "InsertList PUB45 End Normal ");
        incidents.Should().ContainSingle().Which.Message.Should().Contain("l'écran « PUB15 » passe sans heure fixe");

        var (asBefore, none, _) = await FireAsync("InsertList list=PUB15 position=End timing=Hard", _ => Task.FromResult<DateTime?>(null));
        asBefore.Calls.Should().Equal("InsertList PUB15 End Hard 20:15");
        none.Should().BeEmpty();
    }

    [Fact(Timeout = 10_000)] // echoue au lieu de bloquer la CI si la question n'est plus bornee
    public async Task A_question_that_does_not_answer_within_the_delay_lets_the_action_run_as_before_without_blocking_the_actions()
    {
        var never = new TaskCompletionSource<DateTime?>(TaskCreationOptions.RunContinuationsAsynchronously);
        var (inner, incidents, took) = await FireAsync("PlayNext; InsertList list=PUB15 position=End timing=Hard", _ => never.Task, TimeSpan.FromMilliseconds(150));
        inner.Calls.Should().Equal("PlayNext", "InsertList PUB15 End Hard 20:15");
        incidents.Should().BeEmpty();
        took.Should().BeLessThan(TimeSpan.FromSeconds(2), "deux questions, chacune bornée à 150 ms");
        FreeHourEventHost.DefaultLookupTimeout.Should().BeLessThanOrEqualTo(TimeSpan.FromSeconds(2));
    }
}
