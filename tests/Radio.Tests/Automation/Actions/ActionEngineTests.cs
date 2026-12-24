using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation.Actions;

/// <summary>Hote bouchonne : enregistre les appels, peut echouer sur commande.</summary>
public sealed class FakeActionHost : IActionHost
{
    public readonly List<string> Calls = new();
    public string? FailOn;

    private void Record(string call)
    {
        Calls.Add(call);
        if (FailOn is not null && call.StartsWith(FailOn, StringComparison.Ordinal)) throw new InvalidOperationException("panne simulée sur " + call);
    }

    public Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
    {
        Record($"insert:{mediaItemId?.ToString() ?? filePath}:{position}:{timing}:{fixedTimeUtc:HH:mm:ss}");
        return Task.CompletedTask;
    }

    public Task<int> InsertFromSourceAsync(int? categoryId, int? virtualFolderId, int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
    {
        Record($"source:{categoryId}:{count}:{position}");
        return Task.FromResult(count - 1); // un de moins que demande : signale sans exception
    }

    public Task<int> InsertListAsync(string list, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, DateTime nominalUtc, CancellationToken ct)
    {
        Record($"list:{list}:{position}:{timing}:{fixedTimeUtc:HH:mm:ss}");
        return Task.FromResult(list.Equals("EMPTY", StringComparison.OrdinalIgnoreCase) ? 0 : 3);
    }

    public void PlayNext() => Record("playnext");
    public void Fade(TimeSpan? fade) => Record($"fade:{fade?.TotalSeconds}");
    public void Stop(bool fade) => Record($"stop:{fade}");
    public void SkipNext() => Record("skip");
    public void Resume() => Record("resume");
    public void SetMode(PlayoutMode mode) => Record($"mode:{mode}");
    public void TriggerCart(string? page, int index) => Record($"cart:{page}:{index}");
    public void StopCarts(bool fade) => Record($"stopcarts:{fade}");
    public void Log(string level, string message) => Record($"log:{level}:{message}");
}

public sealed class ActionEngineTests
{
    private static readonly DateTime T0 = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");

    private static (ActionEngine Engine, FakeActionHost Host, ManualClock Clock, List<AutomationIncident> Incidents) Build(DateTime? start = null)
    {
        var host = new FakeActionHost();
        var clock = new ManualClock(start ?? T0);
        var engine = new ActionEngine(host, clock, Paris, new ActionEngineOptions(MissedWindow: TimeSpan.FromSeconds(60)));
        var incidents = new List<AutomationIncident>();
        engine.Incident += incidents.Add;
        return (engine, host, clock, incidents);
    }

    private static ScheduledEvent Event(string name, EventSchedule schedule, string actions, long id = 1, bool enabled = true)
        => new() { Id = id, Name = name, IsEnabled = enabled, Schedule = schedule, Actions = ActionList.ParseText(actions, name) };

    [Fact]
    public async Task Timed_event_fires_once_at_its_time_with_the_nominal_time_for_hard_inserts()
    {
        var (engine, host, clock, _) = Build();
        // 12:05 Paris = 10:05 UTC, avance 60 s : tir a 10:04, insertion Hard a 10:05
        engine.SetEvents(new[] { Event("Flash", EventSchedule.DailyAt(12, 5, leadSeconds: 60), "InsertMedia id=7 position=Top timing=Hard; PlayNext") });
        engine.Upcoming()[0].FireUtc.Should().Be(T0.AddMinutes(4));

        clock.Set(T0.AddMinutes(3).AddSeconds(59));
        (await engine.TickAsync()).Should().Be(0);
        clock.Set(T0.AddMinutes(4));
        (await engine.TickAsync()).Should().Be(1);
        host.Calls.Should().Equal("insert:7:Top:Hard:10:05:00", "playnext");
        clock.Set(T0.AddMinutes(4).AddSeconds(10));
        (await engine.TickAsync()).Should().Be(0, "pas de double tir");
        engine.Upcoming()[0].NextNominalUtc.Should().Be(T0.AddDays(1).AddMinutes(5));
    }

    [Fact]
    public async Task Missed_event_beyond_the_window_is_reported_and_skipped_never_replayed()
    {
        var (engine, host, clock, incidents) = Build();
        engine.SetEvents(new[] { Event("Pub", EventSchedule.Hourly("15"), "PlayNext") });
        // La boucle a ete bloquee 10 minutes : l'occurrence de 10:15 est ratee de 5 min
        clock.Set(T0.AddMinutes(20));
        (await engine.TickAsync()).Should().Be(1);
        host.Calls.Should().BeEmpty();
        incidents.Should().ContainSingle(i => i.Kind == "evenement-rate" && i.Message.Contains("Pub") && i.Message.Contains("10:15:00"));
        engine.Upcoming()[0].NextNominalUtc.Should().Be(T0.AddHours(1).AddMinutes(15));

        // A 30 s de retard (dans la fenetre), l'evenement est tire normalement.
        clock.Set(T0.AddHours(1).AddMinutes(15).AddSeconds(30));
        await engine.TickAsync();
        host.Calls.Should().Equal("playnext");
    }

    [Fact]
    public void Reloading_definitions_keeps_the_last_fired_occurrence_and_disabled_events_have_no_next()
    {
        var (engine, _, clock, _) = Build();
        engine.SetEvents(new[] { Event("A", EventSchedule.Hourly("0"), "PlayNext", id: 1) });
        clock.Set(T0.AddHours(1));
        engine.TickAsync().Wait();
        engine.SetEvents(new[] { Event("A", EventSchedule.Hourly("0"), "PlayNext", id: 1), Event("B", EventSchedule.Hourly("0"), "PlayNext", id: 2, enabled: false) });
        var up = engine.Upcoming();
        up.Single(u => u.Event.Name == "A").NextNominalUtc.Should().Be(T0.AddHours(2), "11:00 deja tire, pas de second tir apres rechargement");
        up.Single(u => u.Event.Name == "B").NextNominalUtc.Should().BeNull();
        engine.TickAsync().Result.Should().Be(0);
    }

    [Fact]
    public async Task Startup_catches_up_an_occurrence_missed_within_the_window_only()
    {
        var (engine, host, _, incidents) = Build(T0.AddSeconds(30));
        engine.SetEvents(new[] { Event("Top", EventSchedule.Hourly("0"), "PlayNext", id: 1), Event("Vieux", EventSchedule.Hourly("58"), "Stop", id: 2) });
        await engine.TickAsync();
        host.Calls.Should().Equal(new[] { "playnext" }, "10:00 a 30 s : rattrape ; 09:58 a 2 min 30 : ignore sans bruit au demarrage");
        incidents.Should().BeEmpty();
    }

    [Fact]
    public async Task Bindings_fire_on_button_item_end_by_kind_or_id_and_mode_change()
    {
        var (engine, host, _, _) = Build();
        engine.SetBindings(new[]
        {
            new TriggerBinding { Kind = TriggerKind.Button, Key = "JINGLE", Actions = ActionList.ParseText("TriggerCart page=JINGLES index=0") },
            new TriggerBinding { Kind = TriggerKind.ItemEnd, Key = "News", Actions = ActionList.ParseText("SetMode mode=Auto; PlayNext") },
            new TriggerBinding { Kind = TriggerKind.ItemEnd, Key = "id:42", Actions = ActionList.ParseText("Log level=Info message=fin42") },
            new TriggerBinding { Kind = TriggerKind.ItemStart, Key = "*", Actions = ActionList.ParseText("Log level=Info message=start") },
            new TriggerBinding { Kind = TriggerKind.ModeChanged, Key = "Live", Actions = ActionList.ParseText("StopCarts") },
            new TriggerBinding { Kind = TriggerKind.Button, Key = "OFF", IsEnabled = false, Actions = ActionList.ParseText("Stop") },
        });
        (await engine.TriggerAsync(TriggerKind.Button, "jingle")).Should().ContainSingle(r => r.Executed == 1);
        (await engine.TriggerAsync(TriggerKind.Button, "OFF")).Should().BeEmpty("liaison desactivee");
        (await engine.TriggerAsync(TriggerKind.Button, "inconnu")).Should().BeEmpty();
        (await engine.TriggerAsync(TriggerKind.Rest, "jingle")).Should().BeEmpty("autre type de declencheur");

        var news = new PlaylistEntry { Id = 1, MediaItemId = 42, Kind = ItemKind.News, Title = "Journal" };
        engine.OnEntryEvent(new EntryEvent(EntryEventKind.Started, news, T0, TimeSpan.Zero));
        engine.OnEntryEvent(new EntryEvent(EntryEventKind.Ended, news, T0.AddMinutes(3), TimeSpan.FromMinutes(3)));
        engine.OnModeChanged(PlayoutMode.Live);
        await Task.Delay(300);
        host.Calls.Should().Contain("cart:JINGLES:0").And.Contain("log:Info:start").And.Contain("mode:Auto").And.Contain("playnext").And.Contain("log:Info:fin42").And.Contain("stopcarts:True");
        host.Calls.IndexOf("mode:Auto").Should().BeLessThan(host.Calls.IndexOf("playnext"), "ordre de la liste");
    }

    [Fact]
    public async Task Named_lists_run_nested_with_loop_protection_and_missing_list_is_an_error()
    {
        var (engine, host, _, _) = Build();
        engine.SetLists(new[]
        {
            ActionList.ParseText("PlayNext; RunList name=B", "A"),
            ActionList.ParseText("SetMode mode=Auto; RunList name=A", "B"),
        });
        var r = await engine.RunAsync(ActionList.ParseText("RunList name=A; RunList name=Inconnue; Fade"), new ActionContext(TriggerKind.Rest, "test", T0, T0, "test"));
        host.Calls.Should().Equal("playnext", "mode:Auto", "fade:");
        r.Errors.Should().HaveCount(2);
        r.Errors.Should().Contain(e => e.Contains("boucle") && e.Contains("A"));
        r.Errors.Should().Contain(e => e.Contains("Inconnue"));
        r.Success.Should().BeFalse();
    }

    [Fact]
    public async Task Host_failure_is_isolated_the_following_actions_still_run()
    {
        var (engine, host, _, _) = Build();
        host.FailOn = "insert:";
        var results = new List<ActionRunResult>();
        engine.Executed += results.Add;
        var r = await engine.RunAsync(ActionList.ParseText("InsertMedia id=1; PlayNext; InsertFromSource category=3 count=2; SetMode mode=Live", "Test"),
            new ActionContext(TriggerKind.Button, "b", T0, T0, "b"));
        host.Calls.Should().Equal("insert:1:Next:Normal:", "playnext", "source:3:2:Next", "mode:Live");
        r.Executed.Should().Be(3, "l'insertion en panne ne compte pas");
        r.Errors.Should().HaveCount(2);
        r.Errors[0].Should().Contain("InsertMedia").And.Contain("panne simulée");
        r.Errors[1].Should().Contain("1/2");
        results.Should().ContainSingle().Which.ListName.Should().Be("Test");
    }

    [Fact]
    public async Task Manual_fire_runs_the_event_now_and_unknown_name_returns_null()
    {
        var (engine, host, _, _) = Build();
        engine.SetEvents(new[] { Event("Flash", EventSchedule.DailyAt(12, 5), "InsertMedia id=7 timing=Hard") });
        var r = await engine.FireEventAsync("flash");
        r.Should().NotBeNull();
        host.Calls.Should().Equal(new[] { "insert:7:Next:Hard:10:00:00" }, "heure nominale = maintenant pour un tir manuel");
        (await engine.FireEventAsync("rien")).Should().BeNull();
    }
}

/// <summary>Action InsertList : syntaxe texte et XML, execution avec l'heure nominale, liste vide signalee.</summary>
public sealed class InsertListActionTests
{
    [Fact]
    public void InsertList_parses_from_text_and_xml_and_round_trips()
    {
        var list = ActionList.ParseText("InsertList list=PUB15 timing=Hard offset=900; PlayNext");
        list.Actions[0].Should().BeOfType<InsertListAction>().Which.Should().Be(new InsertListAction("PUB15", InsertPosition.Next, EntryTiming.Hard, 900));
        var back = ActionList.FromXml(list.ToXml());
        back.Actions[0].Should().Be(list.Actions[0]);
        list.ToText().Should().StartWith("InsertList list=PUB15 position=Next timing=Hard offsetSeconds=900");
        var missing = () => ActionList.ParseText("InsertList timing=Hard");
        missing.Should().Throw<FormatException>().WithMessage("*list*");
    }

    [Fact]
    public async Task Engine_passes_the_nominal_time_plus_offset_and_reports_an_empty_list()
    {
        var host = new FakeActionHost();
        var clock = new ManualClock(new DateTime(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc));
        using var engine = new ActionEngine(host, clock, TimeZoneInfo.Utc);
        var ok = await engine.RunAsync(ActionList.ParseText("InsertList list=PUB15 timing=Hard offset=900"), new ActionContext(TriggerKind.Button, "test", clock.UtcNow, clock.UtcNow, "test"));
        ok.Success.Should().BeTrue();
        host.Calls.Should().ContainSingle(c => c == "list:PUB15:Next:Hard:10:15:00");
        var empty = await engine.RunAsync(ActionList.ParseText("InsertList list=EMPTY"), new ActionContext(TriggerKind.Button, "test", clock.UtcNow, clock.UtcNow, "test"));
        empty.Success.Should().BeFalse();
        empty.Errors.Should().ContainSingle(e => e.Contains("EMPTY"));
    }
}
