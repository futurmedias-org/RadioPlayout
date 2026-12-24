using FluentAssertions;
using Radio.Automation;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Heures fixes (complement ADR-0011 du 2026-09-27) sur le moteur reel : depart a l'heure exacte, prechargement avec liberation d'un
/// player, rien de ce qui suit le top avant lui, bouche-trou coupe a l'heure, restes de l'heure precedente sautes (insertions a la
/// main conservees), heures souples jamais en avance, ASSIST inchange, et trois heures de suite simulees.
/// </summary>
[Collection(HardTimeCollection.Name)]
public sealed class HardTimeTests : HardTimeFixture
{
    private static readonly TimeSpan OnTheHour = TimeSpan.FromMilliseconds(20);

    private static AutomationOptions Options(int players = 3, TimeSpan? preload = null, TimeSpan? gapMin = null, TimeZoneInfo? tz = null)
        => new(PlayerCount: players, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false, HardPreloadLead: preload, GapFillMinimum: gapMin, TimeZone: tz);

    private static PlaylistEntry With(PlaylistEntry e, EntryOrigin origin) { e.Origin = origin; return e; }

    [Fact]
    public async Task Top_is_preloaded_and_starts_within_20_ms_of_the_hour()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-1.5));
        var song = Add("titre qui deborde", 4);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        using var engine = Engine(clock);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => clock.UtcNow >= Hour.AddMilliseconds(-300), 3, "300 ms avant l'heure");
        engine.Snapshot().SlotEntries.Should().Contain(top.Id, "le top est deja dans un player avant l'heure");
        await WaitUntil(() => StartOf(top.Id) is not null, 3, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == song.Id), 2, "le titre en cours est coupe en fondu");
    }

    [Fact]
    public async Task A_preloaded_player_is_released_for_the_top_and_its_entry_waits_again_without_being_lost()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-2.5));
        var longOne = Add("long", 5);
        var next = Add("suivant precharge", 1);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        var after = Add("apres le top", 1);
        using var engine = Engine(clock, Options(players: 2, preload: TimeSpan.FromSeconds(1)));
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Snapshot().SlotEntries!.Contains(next.Id), 2, "le suivant est precharge dans l'autre player");
        await WaitUntil(() => engine.Snapshot().SlotEntries!.Contains(top.Id), 3, "le top prend ce player 1 s avant l'heure");
        clock.UtcNow.Should().BeBefore(Hour);
        clock.UtcNow.Should().BeOnOrAfter(Hour.AddSeconds(-1.05), "pas avant l'avance de prechargement");
        Get(next.Id).Status.Should().Be(EntryStatus.Queued, "l'element libere redevient en attente");
        await WaitUntil(() => StartOf(top.Id) is not null, 3, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);
        Get(next.Id).Status.Should().Be(EntryStatus.Skipped, "reste de l'heure precedente");
        Get(next.Id).Note.Should().Be("sauté : heure fixe 21:00", "rien n'est perdu : la ligne reste visible avec sa note");
        Incidents().Should().NotContain(i => i.Message.Contains("dépassée"));
        await WaitUntil(() => StartOf(after.Id) is not null, 3, "la suite apres le top");
        _ = longOne;
    }

    [Fact]
    public async Task A_top_inserted_at_the_last_moment_starts_even_when_every_player_is_busy()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-1.2));
        Add("long", 5);
        var n1 = Add("reste 1", 1);
        using var engine = Engine(clock, Options(players: 2));
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Snapshot().SlotEntries!.Contains(n1.Id), 2, "les deux players sont occupes");
        await WaitUntil(() => clock.UtcNow >= Hour.AddMilliseconds(-60), 2, "juste avant l'heure");
        var top = Playlist.Append(Item("TOP inséré au dernier moment", 0.5, EntryTiming.Hard, Hour));
        await WaitUntil(() => StartOf(top.Id) is not null || Get(top.Id).Status == EntryStatus.Skipped, 3, "le top part");
        Get(top.Id).Status.Should().NotBe(EntryStatus.Skipped, "« pas de player » ne mene plus jamais a « heure fixe dépassée »");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, TimeSpan.FromMilliseconds(150), "ouverture du fichier comprise, faute de prechargement");
        Get(n1.Id).Status.Should().Be(EntryStatus.Skipped);
    }

    [Fact]
    public async Task Remains_before_the_top_are_skipped_with_a_note_and_manual_inserts_play_right_after_it()
    {
        var tz = TimeZoneInfo.CreateCustomTimeZone("UTC+2", TimeSpan.FromHours(2), "UTC+2", "UTC+2");
        var clock = new ShiftedClock(Hour.AddSeconds(-1.5));
        Add("titre en cours", 4);
        var r1 = Playlist.Append(With(Item("reste log 1", 1), EntryOrigin.Log));
        var manual = Playlist.Append(With(Item("inséré par l'animateur", 1), EntryOrigin.Manual));
        var filler = Playlist.Append(With(Item("bouche-trou", 1), EntryOrigin.Filler));
        var r2 = Playlist.Append(With(Item("reste secours", 1), EntryOrigin.Other));
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        var a1 = Add("heure suivante 1", 1);
        using var engine = Engine(clock, Options(tz: tz));
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 4, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);
        await WaitUntil(() => Get(r2.Id).Status == EntryStatus.Skipped, 1, "restes traites");
        foreach (var r in new[] { r1, r2 })
        {
            Get(r.Id).Status.Should().Be(EntryStatus.Skipped);
            Get(r.Id).Note.Should().Be("sauté : heure fixe 23:00", "heure locale de la station (UTC+2)");
            Events().Should().Contain(e => e.Kind == EntryEventKind.Skipped && e.Entry.Id == r.Id, "visible dans l'historique");
        }
        Playlist.Snapshot().Should().NotContain(e => e.Id == filler.Id, "un bouche-trou qui n'a pas servi est retire");
        var order = Playlist.Snapshot().Select(e => e.Id).ToList();
        order.IndexOf(manual.Id).Should().Be(order.IndexOf(top.Id) + 1, "l'insertion a la main passe juste apres le top");
        order.IndexOf(a1.Id).Should().Be(order.IndexOf(manual.Id) + 1);
        Incidents().Should().Contain(i => i.Message.StartsWith("Heure fixe 23:00 : 2 élément(s)"));
        await WaitUntil(() => StartOf(manual.Id) is not null, 3, "l'insertion a la main joue apres le top");
        StartOf(manual.Id)!.Value.Should().BeAfter(StartOf(top.Id)!.Value);
    }

    [Fact]
    public async Task A_gap_before_the_top_is_filled_by_a_filler_that_the_top_cuts_on_the_hour()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-2.8));
        var last = Add("fin de l'heure", 0.6);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        var a1 = Add("heure suivante", 1);
        var asked = new List<TimeSpan>();
        using var engine = Engine(clock, Options(gapMin: TimeSpan.FromSeconds(1)));
        engine.GapFiller = (req, ct) => { lock (asked) asked.Add(req.Gap); return Task.FromResult<GapFill?>(GapFill.Of(Item("bouche-trou de secours", 5))); };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 5, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);
        var filler = Playlist.Snapshot().Single(e => e.Origin == EntryOrigin.Filler);
        filler.Note.Should().Be("bouche-trou avant l'heure fixe 21:00");
        StartOf(filler.Id).Should().NotBeNull("le trou est comble");
        StartOf(filler.Id)!.Value.Should().BeAfter(StartOf(last.Id)!.Value).And.BeBefore(Hour);
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == filler.Id), 2, "le bouche-trou est coupe en fondu par le top");
        lock (asked) asked.Should().ContainSingle("un bouche-trou de 5 s couvre le trou : une seule demande, meme pendant l'enchainement").Which.Should().BeCloseTo(TimeSpan.FromSeconds(2.8 - 0.45), TimeSpan.FromMilliseconds(250), "duree du trou prevu");
        await WaitUntil(() => StartOf(a1.Id) is not null, 3, "la suite apres le top");
    }

    [Fact]
    public async Task A_short_gap_waits_in_silence_and_asks_for_no_filler()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-2.2));
        Add("fin de l'heure", 0.6);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        int calls = 0;
        using var engine = Engine(clock); // trou d'environ 1,75 s : sous le minimum de 3 s
        engine.GapFiller = (req, ct) => { Interlocked.Increment(ref calls); return Task.FromResult<GapFill?>(GapFill.Of(Item("bouche-trou", 5))); };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 4, "le top part");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);
        Volatile.Read(ref calls).Should().Be(0);
        Playlist.Snapshot().Should().NotContain(e => e.Origin == EntryOrigin.Filler);
    }

    [Fact]
    public async Task Play_next_in_auto_cuts_the_current_title_but_never_starts_the_top_early()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-2));
        var a = Add("titre en cours", 5);
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        using var engine = Engine(clock);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current?.Id == a.Id, 2, "a l'antenne");
        engine.PlayNext(); // l'animateur (ou la securite d'antenne) passe au suivant : c'est le top, pas encore du
        await WaitUntil(() => Events().Any(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == a.Id), 2, "le titre en cours est coupe");
        clock.UtcNow.Should().BeBefore(Hour);
        Get(top.Id).Status.Should().BeOneOf(EntryStatus.Queued, EntryStatus.Loaded);
        await WaitUntil(() => StartOf(top.Id) is not null, 3, "le top part a son heure");
        StartOf(top.Id)!.Value.Should().BeCloseTo(Hour, OnTheHour);
    }

    [Fact]
    public async Task A_fixed_time_command_runs_on_time_without_moving_the_air_and_is_not_a_barrier()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-1));
        var a = Add("titre en cours", 2.5);
        var command = PlaylistEntry.CommandEntry("Log level=Info message=ecran", "Écran à 21:00");
        command.Timing = EntryTiming.Hard;
        command.FixedTimeUtc = Hour;
        var cmd = Playlist.Append(command);
        var b = Add("suite", 1);
        var ran = new List<DateTime>();
        using var engine = Engine(clock);
        engine.CommandRunner = (text, ct) => { lock (ran) ran.Add(clock.UtcNow); return Task.CompletedTask; };
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Snapshot().SlotEntries!.Contains(b.Id), 2, "ce qui suit la commande est precharge : elle n'est pas une barriere");
        await WaitUntil(() => { lock (ran) return ran.Count > 0; }, 3, "la commande s'execute a son heure");
        lock (ran) ran.Single().Should().BeCloseTo(Hour, TimeSpan.FromMilliseconds(100));
        Get(cmd.Id).Status.Should().Be(EntryStatus.Played, "une commande (0 ms) n'est jamais « heure fixe dépassée » pour un tick de retard");
        engine.Current?.Id.Should().Be(a.Id, "l'antenne ne bouge pas");
        await WaitUntil(() => StartOf(b.Id) is not null, 3, "la suite enchaine au segue");
        Incidents().Should().NotContain(i => i.Message.Contains("dépassée"));
    }

    [Fact]
    public async Task Assist_play_next_still_starts_a_waiting_top_immediately()
    {
        var clock = new ShiftedClock(Hour.AddSeconds(-30));
        var top = Add("TOP HORAIRE", 0.5, EntryTiming.Hard, Hour);
        using var engine = Engine(clock, mode: PlayoutMode.Assist);
        engine.Start();
        var pressed = clock.UtcNow;
        engine.PlayNext();
        await WaitUntil(() => StartOf(top.Id) is not null, 2, "en ASSIST, PLAY NEXT prime");
        StartOf(top.Id)!.Value.Should().BeCloseTo(pressed, TimeSpan.FromMilliseconds(300));
    }

    [Fact]
    public async Task Mid_hour_soft_time_never_starts_before_its_time_on_play_next_or_resume()
    {
        var clock = new ShiftedClock(Hour.AddMinutes(20).AddSeconds(-1.5));
        var softAt = Hour.AddMinutes(20);
        var a = Add("titre", 5);
        var soft = Add("repere souple", 0.5, EntryTiming.Soft, softAt);
        using var engine = Engine(clock);
        engine.Start();
        engine.PlayNext();
        await WaitUntil(() => engine.Current?.Id == a.Id, 2, "a l'antenne");
        engine.PlayNext(); // en AUTO : l'element coupe, le repere souple attend son heure
        await Task.Delay(300);
        Get(soft.Id).Status.Should().BeOneOf(EntryStatus.Queued, EntryStatus.Loaded);
        await WaitUntil(() => StartOf(soft.Id) is not null, 3, "le repere souple part a son heure");
        StartOf(soft.Id)!.Value.Should().BeOnOrAfter(softAt.AddMilliseconds(-1)).And.BeCloseTo(softAt, TimeSpan.FromMilliseconds(100));

        // Reprise a l'heure courante devant un repere souple a venir : il attend aussi.
        var soft2At = clock.UtcNow.AddSeconds(1.2);
        var soft2 = Add("repere souple 2", 0.5, EntryTiming.Soft, soft2At);
        engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(100));
        await WaitUntil(() => StartOf(soft2.Id) is not null, 3, "le second repere part a son heure");
        StartOf(soft2.Id)!.Value.Should().BeOnOrAfter(soft2At.AddMilliseconds(-1));
    }

    /// <summary>
    /// Trois heures de suite, compressees : chaque heure dure 2,5 s de temps reel (l'horloge saute le reste). Heure 0 qui deborde,
    /// heure 1 trop longue, heure 2 trop courte (bouche-trou), heure 3 trop longue. Chaque heure est inseree comme le chargeur le
    /// fait (InsertHour, pendant l'heure precedente). Trois tops a HH:00:00 a 20 ms pres, aucune ligne d'une heure avant son top.
    /// </summary>
    [Fact]
    public async Task Three_hours_in_a_row_start_their_tops_on_the_hour_and_never_play_a_line_before_its_top()
    {
        var h1 = new DateTime(2026, 9, 25, 18, 0, 0, DateTimeKind.Utc);
        var hours = new[] { h1, h1.AddHours(1), h1.AddHours(2) };
        var window = TimeSpan.FromSeconds(2.5);
        var clock = new ShiftedClock(h1.AddSeconds(-1.2));
        List<PlaylistEntry> Lines(DateTime h, int items, double seconds)
            => new[] { Item($"TOP {h:HH}", 0.4, EntryTiming.Hard, h) }.Concat(Enumerable.Range(1, items).Select(i => Item($"{h:HH} titre {i}", seconds))).ToList();

        var previous = Playlist.Append(With(Item("17 fin d'heure", 2.5), EntryOrigin.Log)); // deborde de 1,15 s sur 18:00
        var loaded = new List<IReadOnlyList<PlaylistEntry>> { Playlist.InsertHour(hours[0], Lines(hours[0], 4, 1.2)) };
        using var engine = Engine(clock, Options(gapMin: TimeSpan.FromSeconds(0.8)));
        engine.GapFiller = (req, ct) => Task.FromResult<GapFill?>(GapFill.Of(Item("bouche-trou", 3)));
        engine.Start();
        engine.PlayNext();
        var shapes = new[] { (4, 1.2), (1, 0.8), (4, 1.2) }; // heure 1 trop longue, heure 2 trop courte, heure 3 trop longue
        for (int k = 0; k < 3; k++)
        {
            var top = loaded[k][0];
            await WaitUntil(() => StartOf(top.Id) is not null, 5, $"top de {hours[k]:HH}:00");
            if (k + 1 < 3) loaded.Add(Playlist.InsertHour(hours[k + 1], Lines(hours[k + 1], shapes[k + 1].Item1, shapes[k + 1].Item2)));
            if (k + 1 < 3)
            {
                await WaitUntil(() => clock.UtcNow >= hours[k].AddSeconds(0.3), 2, "debut d'heure joue");
                clock.Jump(TimeSpan.FromHours(1) - window); // le prochain top est 2,2 s plus loin
            }
        }
        await WaitUntil(() => StartOf(loaded[2][1].Id) is not null, 3, "l'heure 3 enchaine apres son top");

        var events = Events();
        for (int k = 0; k < 3; k++)
        {
            var topStart = StartOf(loaded[k][0].Id)!.Value;
            topStart.Should().BeCloseTo(hours[k], OnTheHour, $"top de {hours[k]:HH}:00");
            var early = events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.LogHourUtc == hours[k] && e.Entry.StartedAtUtc < topStart).Select(e => e.Entry.Title).ToList();
            early.Should().BeEmpty($"aucune ligne de {hours[k]:HH}:00 avant son top");
        }
        Get(previous.Id).Status.Should().Be(EntryStatus.Played, "la fin de l'heure 17 est jouee puis coupee par le top de 18:00");
        Events().Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Id == previous.Id);
        Playlist.Snapshot().Where(e => e.LogHourUtc == hours[0] && e.Status == EntryStatus.Skipped).Should().NotBeEmpty("l'heure 18 trop longue : ses restes sont sautes a 19:00");
        Playlist.Snapshot().Where(e => e.LogHourUtc == hours[0] && e.Status == EntryStatus.Skipped).Should().OnlyContain(e => e.Note == "sauté : heure fixe 19:00");
        events.Should().Contain(e => e.Kind == EntryEventKind.Cut && e.Entry.Origin == EntryOrigin.Filler, "l'heure 19 trop courte : bouche-trou coupe a 20:00");
        Incidents().Should().NotContain(i => i.Message.Contains("dépassée"));
    }
}
