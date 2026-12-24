using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// « Régénérer la suite » sans base (complement ADR-0011 du 2026-11-08) : reprise du generateur au milieu d'une heure, lecture de la
/// playlist (ce qui est garde, ce qui est remplace), remplacement dans la playlist (rangs, ecrans, antenne qui a bouge).
/// </summary>
public sealed class LoadedHourTailTests
{
    private const long JingleId = 9000;

    private static List<Candidate> LibraryWithJingle(int n = 300)
    {
        var lib = Library(n);
        lib.Add(Cand(JingleId, "", "Jingle station", seconds: 8, category: 3, kind: ItemKind.Jingle));
        return lib;
    }

    // ------------------------------------------------------------------ generateur : reprise

    [Fact]
    public void The_generator_resumes_at_the_given_instant_and_still_lands_on_the_clock_markers()
    {
        var ctx = Context(LibraryWithJingle());
        var plan = new LogGenerator(ctx).GenerateHour(T0, StandardClock(JingleId, Src()), resume: new ResumePoint(10 * 60_000));

        plan.Entries.Should().NotBeEmpty();
        plan.Entries[0].ScheduledAtUtc.Should().Be(T0.AddMinutes(10), "la suite part au point de reprise");
        plan.Entries.Should().NotContain(e => e.Timing == EntryTiming.Hard && e.FixedTimeUtc == T0, "le top de l'heure est deja passe");
        plan.Entries.Where(e => e.Timing == EntryTiming.Soft).Select(e => e.FixedTimeUtc).Should().Equal(T0.AddMinutes(20), T0.AddMinutes(40));
        // Le remplissage en cours vise toujours son repere : le jingle de :20 tombe dans la fenetre (pas de trou, au plus un leger debordement).
        var at20 = plan.Entries.First(e => e.FixedTimeUtc == T0.AddMinutes(20));
        at20.ScheduledAtUtc.Should().BeOnOrAfter(T0.AddMinutes(20)).And.BeOnOrBefore(T0.AddMinutes(20).AddSeconds(10));
        plan.Entries.Select(e => e.ScheduledAtUtc).Should().BeInAscendingOrder();
        plan.DeltaMs.Should().BeInRange(-30_000, 240_000, "l'heure se mesure toujours depuis son debut : 60:00 a la fin de la suite");
        plan.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty(string.Join(" | ", plan.Conflicts.Select(c => c.Message)));
    }

    [Fact]
    public void Lines_before_the_resume_point_leave_no_trace_in_the_rotation()
    {
        var ctx = Context(LibraryWithJingle());
        var plan = new LogGenerator(ctx).GenerateHour(T0, StandardClock(JingleId, Src()), resume: new ResumePoint(35 * 60_000));
        var expected = new SeparationIndex();
        foreach (var e in plan.Entries) if (e.Candidate is { } c) expected.Record(c, e.ScheduledAtUtc);
        ctx.History.Count.Should().Be(expected.Count, "seules les lignes de la suite comptent dans les separations");
    }

    [Fact]
    public void A_spot_not_aired_yet_is_never_left_in_the_past_it_opens_the_tail_without_its_time()
    {
        var lib = LibraryWithJingle();
        lib.Add(Cand(8000, "", "Spot Garage", seconds: 30, category: 4, kind: ItemKind.Ad));
        var clock = Clock("PUB", Marker(0, 0, 1), Item(1, JingleId, "Jingle"), Fill(2, Src(), untilMs: 15 * 60_000), Item(3, 8000, "Pub", timing: 1, offsetMs: 15 * 60_000), Fill(4, Src()));
        var plan = new LogGenerator(Context(lib)).GenerateHour(T0, clock, resume: new ResumePoint(20 * 60_000, e => e.Kind == ItemKind.Ad));
        plan.Entries[0].MediaItemId.Should().Be(8000);
        plan.Entries[0].Timing.Should().Be(EntryTiming.Normal, "son heure est passee : il part a son tour, sans couper");
        plan.Entries[0].ScheduledAtUtc.Should().Be(T0.AddMinutes(20));
        plan.Entries.Count(e => e.MediaItemId == 8000).Should().Be(1);

        var without = new LogGenerator(Context(lib)).GenerateHour(T0, clock, resume: new ResumePoint(20 * 60_000));
        without.Entries.Should().NotContain(e => e.MediaItemId == 8000, "sans consigne, une ligne d'avant la reprise est du passe");
    }

    // ------------------------------------------------------------------ lecture de la playlist

    private static readonly DateTime Now = T0.AddMinutes(12);

    private static PlaylistEntry Line(long id, string title, DateTime? hour, EntryStatus status = EntryStatus.Queued, EntryOrigin origin = EntryOrigin.Log, int seconds = 180,
        ItemKind kind = ItemKind.Music, string? screen = null) => new()
        {
            Id = id,
            MediaItemId = id,
            Kind = kind,
            Title = title,
            Artist = "A",
            FilePath = $"/m/{id}.flac",
            DurationMs = seconds * 1000,
            Cues = new CuePointsDto(0, seconds * 1000, null, null, null, null, null, 0),
            FadeOutMs = 3000,
            Status = status,
            Origin = origin,
            LogHourUtc = hour,
            Screen = screen,
            StartedAtUtc = status == EntryStatus.Playing ? Now.AddSeconds(-60) : null,
        };

    private static LogEntryRow Row(int position, long playlistId, int seconds = 180, int? screen = null) => new()
    {
        Position = position,
        PlaylistEntryId = playlistId,
        MediaItemId = playlistId,
        Kind = ItemKind.Music,
        Title = "t",
        Artist = "A",
        FilePath = $"/m/{playlistId}.flac",
        DurationMs = seconds * 1000,
        CueInMs = 0,
        CueOutMs = seconds * 1000,
        FadeOutMs = 3000,
        State = 1,
        ScreenListId = screen,
    };

    [Fact]
    public void Reading_the_playlist_keeps_what_aired_what_is_on_air_and_what_the_host_did_and_stops_the_rest_at_the_first_kept_line()
    {
        var list = new List<PlaylistEntry>
        {
            Line(1, "joué", T0, EntryStatus.Played), Line(2, "à l'antenne", T0, EntryStatus.Playing),
            Line(3, "a", T0), Line(8, "b", T0), Line(6, "déplacé", T0), Line(4, "c", T0), Line(99, "à la main", null, origin: EntryOrigin.Manual, seconds: 30), Line(5, "d", T0),
            Line(7, "e", T0), Line(50, "heure suivante", T0.AddHours(1)),
        };
        var rows = new[] { Row(0, 1), Row(1, 2), Row(2, 3), Row(3, 8), Row(4, 4), Row(5, 5), Row(6, 6), Row(7, 7) };
        var tail = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));

        tail.Done.Should().Be(2);
        tail.HourStarted.Should().BeTrue();
        tail.Replaceable.Select(e => e.Id).Should().Equal(3, 8);
        tail.StopEntry!.Id.Should().Be(6, "la suite s'arrête à la ligne déplacée : elle et ce qui suit gardent leur place et leur heure");
        tail.UntilUtc.Should().Be(Now.AddSeconds(120 + 360));
        tail.Untouched.Should().Be(4);
        tail.Kept.Select(k => (k.Entry.Id, k.Reason)).Should().Equal((6L, LoadedHourRegeneration.KeptMoved), (4L, LoadedHourRegeneration.KeptAfterStop),
            (5L, LoadedHourRegeneration.KeptAfterStop), (7L, LoadedHourRegeneration.KeptAfterStop));
        tail.ResumeUtc.Should().Be(Now.AddSeconds(120), "fin de l'element a l'antenne (parti il y a 60 s, 180 s d'antenne)");
        tail.PreviousMediaId.Should().Be(2);
        tail.Aired.Select(a => a.MediaItemId).Should().Contain(new long[] { 1, 2, 6, 4, 99, 5, 7 }).And.NotContain(new long[] { 3, 8, 50 });
    }

    [Fact]
    public void A_line_added_by_hand_right_after_the_rest_is_its_stop_and_another_hour_lets_it_go_to_the_end()
    {
        var withManual = new List<PlaylistEntry> { Line(2, "à l'antenne", T0, EntryStatus.Playing), Line(3, "a", T0), Line(99, "à la main", null, origin: EntryOrigin.Manual, seconds: 30), Line(4, "b", T0) };
        var tail = LoadedHourTail.Classify(withManual, T0, new[] { Row(1, 2), Row(2, 3), Row(3, 4) }, Now, TimeSpan.FromSeconds(20));
        tail.Replaceable.Select(e => e.Id).Should().Equal(3);
        tail.StopEntry!.Id.Should().Be(99);
        tail.Kept.Should().Contain(k => k.Entry.Id == 99 && k.Reason == LoadedHourRegeneration.KeptManual);

        var toNext = new List<PlaylistEntry> { Line(2, "à l'antenne", T0, EntryStatus.Playing), Line(3, "a", T0), Line(4, "b", T0), Line(50, "suivante", T0.AddHours(1)) };
        var full = LoadedHourTail.Classify(toNext, T0, new[] { Row(1, 2), Row(2, 3), Row(3, 4) }, Now, TimeSpan.FromSeconds(20));
        full.Replaceable.Select(e => e.Id).Should().Equal(3, 4);
        full.StopEntry.Should().BeNull();
        full.UntilUtc.Should().BeNull("jusqu'à la fin de l'heure");
    }

    [Fact]
    public void Lines_already_preloaded_and_fixed_times_close_by_are_never_replaced()
    {
        var hard = Line(4, "top de :20", T0);
        hard.Timing = EntryTiming.Hard;
        hard.FixedTimeUtc = Now.AddSeconds(150); // a 30 s apres la fin de la ligne suivante
        var list = new List<PlaylistEntry> { Line(2, "à l'antenne", T0, EntryStatus.Playing), Line(3, "a", T0), hard, Line(5, "b", T0) };
        var rows = new[] { Row(1, 2), Row(2, 3), Row(3, 4), Row(4, 5) };
        rows[2].Timing = (int)EntryTiming.Hard;
        rows[2].FixedTimeUtc = hard.FixedTimeUtc;

        LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20)).Replaceable.Select(e => e.Id).Should().Equal(new long[] { 3, 4, 5 }, "à 2:30 de son heure");
        var close = LoadedHourTail.Classify(list, T0, rows, Now.AddSeconds(120), TimeSpan.FromSeconds(20));
        close.Kept.Should().ContainSingle(k => k.Entry.Id == 4 && k.Reason == LoadedHourRegeneration.KeptImminent, "à 30 s de son heure fixe");

        // Prechargee dans un player (l'automation precharge les suivantes plusieurs minutes a l'avance) : elle part telle quelle, la suite commence apres.
        var loaded = list.Select(e => e.Clone()).ToList();
        loaded[1].Status = EntryStatus.Loaded;
        var after = LoadedHourTail.Classify(loaded, T0, rows, Now, TimeSpan.FromSeconds(20));
        after.Kept.Should().Contain(k => k.Entry.Id == 3 && k.Reason == LoadedHourRegeneration.KeptPreloaded);
        after.Replaceable.Select(e => e.Id).Should().Equal(4, 5);

        var tail = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));
        var preloaded = list.Select(e => e.Clone()).ToList();
        preloaded[2].Status = EntryStatus.Loaded;
        tail.Splice(preloaded, new[] { Fresh(101) }, Now).Should().BeNull("l'heure fixe vient d'être préchargée : son player ne se rend pas");
    }

    /// <summary>
    /// « Extraits à venir » (ADR-0029) : tant que le moteur n'a pas commence le montage, la ligne et les titres qui la suivent se regenerent (le montage
    /// prendra les nouveaux titres) ; une fois le montage lance (note « extraits : … »), la ligne et les titres qu'elle annonce passent tels quels.
    /// </summary>
    [Fact]
    public void Titles_announced_by_a_hook_montage_already_started_are_kept_with_the_hook()
    {
        PlaylistEntry Hooked(long id, string title)
        {
            var e = Line(id, title, T0);
            e.Cues = e.Cues with { HookInMs = 60_000, HookOutMs = 70_000 };
            return e;
        }
        var hook = Line(3, "extraits", T0, kind: ItemKind.Hook, seconds: 25);
        hook.FilePath = PlaylistEntry.HookScheme + "2";
        var list = new List<PlaylistEntry> { Line(2, "à l'antenne", T0, EntryStatus.Playing), hook, Hooked(4, "a"), Hooked(5, "b"), Hooked(6, "c") };
        var rows = new[] { Row(1, 2), Row(2, 3, 25), Row(3, 4), Row(4, 5), Row(5, 6) };
        rows[1].Kind = ItemKind.Hook; rows[1].FilePath = hook.FilePath; rows[1].MediaItemId = null;
        foreach (var r in rows.Skip(2)) r.CueInMs = 0;

        var before = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));
        before.Replaceable.Select(e => e.Id).Should().Equal(new long[] { 3, 4, 5, 6 }, "montage pas commencé");

        var mounting = list.Select(e => e.Clone()).ToList();
        mounting[1].Note = "extraits : a · b";
        before.Splice(mounting.Select(e => e.Clone()).ToList(), new[] { Fresh(101) }, Now).Should().BeNull("le montage a commencé pendant le tirage");
        var tail = LoadedHourTail.Classify(mounting, T0, rows, Now, TimeSpan.FromSeconds(20));
        tail.Kept.Select(k => (k.Entry.Id, k.Reason)).Should().Equal((3L, LoadedHourRegeneration.KeptPreloaded), (4L, LoadedHourRegeneration.KeptAnnounced), (5L, LoadedHourRegeneration.KeptAnnounced));
        tail.Replaceable.Select(e => e.Id).Should().Equal(new long[] { 6 }, "la suite reprend après les deux titres annoncés");

        // Extraits a l'antenne (montage fini : chemin du rendu, note posee) : les titres annonces restent ; le premier deja joue compte dans le nombre.
        var onAir = new List<PlaylistEntry> { Line(1, "joué", T0, EntryStatus.Played), mounting[1].Clone(), Hooked(4, "a"), Hooked(5, "b"), Hooked(6, "c") };
        onAir[1].Status = EntryStatus.Playing;
        onAir[1].StartedAtUtc = Now.AddSeconds(-5);
        onAir[1].FilePath = "/tmp/extraits.wav";
        var air = LoadedHourTail.Classify(onAir, T0, new[] { Row(0, 1), Row(2, 3, 25), Row(3, 4), Row(4, 5), Row(5, 6) }, Now, TimeSpan.FromSeconds(20));
        air.Replaceable.Select(e => e.Id).Should().Equal(new long[] { 6 });
        var skipped = mounting.Select(e => e.Clone()).ToList();
        skipped[1].Status = EntryStatus.Skipped;
        LoadedHourTail.Classify(skipped, T0, rows, Now, TimeSpan.FromSeconds(20)).Replaceable.Select(e => e.Id).Should().Equal(new long[] { 4, 5, 6 }, "extraits sautés : rien n'a été annoncé");
    }

    [Fact]
    public void The_moved_line_is_the_one_out_of_the_log_order_wherever_it_went()
    {
        LoadedHourTail.LongestIncreasing(new[] { 3, 4, 9, 5, 6, 7, 8 }).Should().BeEquivalentTo(new[] { 0, 1, 3, 4, 5, 6 }, "9 remonte");
        LoadedHourTail.LongestIncreasing(new[] { 3, 5, 6, 7, 4, 8, 9 }).Should().BeEquivalentTo(new[] { 0, 1, 2, 3, 5, 6 }, "4 descend");
        LoadedHourTail.LongestIncreasing(new[] { 8, 3, 4, 5 }).Should().BeEquivalentTo(new[] { 1, 2, 3 }, "« en suivant »");
        LoadedHourTail.LongestIncreasing(Array.Empty<int>()).Should().BeEmpty();
    }

    [Fact]
    public void A_screen_already_started_keeps_its_remaining_spots_a_whole_screen_to_come_is_copied_again()
    {
        var list = new List<PlaylistEntry>
        {
            Line(1, "spot 1", T0, EntryStatus.Playing, kind: ItemKind.Ad, seconds: 30, screen: "Écran H15"), Line(2, "spot 2", T0, kind: ItemKind.Ad, seconds: 30, screen: "Écran H15"),
            Line(3, "a", T0), Line(4, "spot 3", T0, kind: ItemKind.Ad, seconds: 30, screen: "Écran H45"), Line(5, "b", T0),
        };
        var rows = new[] { Row(0, 1, 30, screen: 15), Row(1, 2, 30, screen: 15), Row(2, 3), Row(3, 4, 30, screen: 45), Row(4, 5) };
        var tail = LoadedHourTail.Classify(list, T0, rows, Now.AddMinutes(-2), TimeSpan.FromSeconds(1));
        tail.Kept.Should().ContainSingle(k => k.Entry.Id == 2 && k.Reason == LoadedHourRegeneration.KeptScreenStarted);
        tail.IntegrableScreens.Should().Equal(45);
        tail.Replaceable.Select(e => e.Id).Should().Equal(3, 4, 5);
        tail.Obligations.Should().BeEmpty("les lignes d'ecran suivent leur ecran, pas les spots isoles");
        // Si la nouvelle horloge ne recopie plus l'ecran H45, rien n'est remplace (LogLoader : refus, l'ecran ne retrouve pas sa place).
    }

    [Fact]
    public void A_screen_cut_by_a_kept_spot_stays_whole_and_the_rest_stops_before_it()
    {
        var list = new List<PlaylistEntry>
        {
            Line(2, "à l'antenne", T0, EntryStatus.Playing), Line(3, "a", T0), Line(4, "spot 1", T0, kind: ItemKind.Ad, seconds: 30, screen: "Écran H45"),
            Line(5, "spot 2", T0, kind: ItemKind.Ad, seconds: 30, screen: "Écran H45"), Line(6, "b", T0),
        };
        list[3].Cues = list[3].Cues with { CueInMs = 500 }; // spot retouche dans l'editeur de mix
        var rows = new[] { Row(1, 2), Row(2, 3), Row(3, 4, 30, screen: 45), Row(4, 5, 30, screen: 45), Row(5, 6) };
        var tail = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));
        tail.Kept.Should().Contain(k => k.Entry.Id == 5 && k.Reason == LoadedHourRegeneration.KeptCues);
        tail.Kept.Should().Contain(k => k.Entry.Id == 4 && k.Reason == LoadedHourRegeneration.KeptScreenSplit);
        tail.Replaceable.Select(e => e.Id).Should().Equal(3);
        tail.StopEntry!.Id.Should().Be(4);
    }

    // ------------------------------------------------------------------ remplacement dans la playlist

    private static PlaylistEntry Fresh(long id) => Line(id, "neuf " + id, T0);

    [Fact]
    public void Splicing_replaces_the_rest_up_to_its_stop_and_everything_after_keeps_its_place()
    {
        var list = new List<PlaylistEntry> { Line(2, "à l'antenne", T0, EntryStatus.Playing), Line(3, "a", T0), Line(4, "b", T0), Line(99, "à la main", null, origin: EntryOrigin.Manual, seconds: 30), Line(5, "c", T0), Line(50, "suivante", T0.AddHours(1)) };
        var rows = new[] { Row(1, 2), Row(2, 3), Row(3, 4), Row(4, 5) };
        var tail = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));

        var more = list.Select(e => e.Clone()).ToList();
        tail.Splice(more, new[] { Fresh(101), Fresh(102), Fresh(103) }, Now)!.Should().HaveCount(3);
        more.Select(e => e.Id).Should().Equal(2, 101, 102, 103, 99, 5, 50);

        var fewer = list.Select(e => e.Clone()).ToList();
        tail.Splice(fewer, new[] { Fresh(101) }, Now);
        fewer.Select(e => e.Id).Should().Equal(2, 101, 99, 5, 50);
    }

    [Fact]
    public void Nothing_is_spliced_when_the_air_moved_since_the_reading()
    {
        var list = new List<PlaylistEntry> { Line(2, "à l'antenne", T0, EntryStatus.Playing), Line(3, "a", T0), Line(4, "b", T0) };
        var rows = new[] { Row(1, 2), Row(2, 3), Row(3, 4) };
        var tail = LoadedHourTail.Classify(list, T0, rows, Now, TimeSpan.FromSeconds(20));

        var started = list.Select(e => e.Clone()).ToList();
        started[1].Status = EntryStatus.Playing;
        tail.Splice(started, new[] { Fresh(101) }, Now).Should().BeNull("une ligne a remplacer est partie");
        started.Select(e => e.Id).Should().Equal(2, 3, 4);

        var inserted = list.Select(e => e.Clone()).ToList();
        inserted.Insert(2, Line(77, "insérée entre-temps", null, origin: EntryOrigin.Manual));
        tail.Splice(inserted, new[] { Fresh(101) }, Now).Should().BeNull("la playlist a change depuis la lecture");

        var appended = list.Select(e => e.Clone()).ToList();
        appended.Add(Line(78, "ajoutée en fin", null, origin: EntryOrigin.Manual));
        tail.Splice(appended, new[] { Fresh(101) }, Now).Should().BeNull("une ligne gardée s'est posée juste après la suite");

        var shifted = list.Select(e => e.Clone()).ToList();
        shifted[0].StartedAtUtc = shifted[0].StartedAtUtc!.Value.AddSeconds(10);
        tail.Splice(shifted, new[] { Fresh(101) }, Now).Should().BeNull("la suite partirait 10 s plus tard que prévu");

        var other = list.Select(e => e.Clone()).ToList();
        other[0].Status = EntryStatus.Played;
        other.Insert(1, Line(79, "relancée", null, EntryStatus.Playing, EntryOrigin.Manual));
        tail.Splice(other, new[] { Fresh(101) }, Now).Should().BeNull("un autre élément est à l'antenne");

        tail.Splice(list.Select(e => e.Clone()).ToList(), new[] { Fresh(101) }, Now.AddSeconds(5))!.Should().HaveCount(1, "rien n'a bougé : la suite part toujours à la fin de ce qui joue");
    }
}
