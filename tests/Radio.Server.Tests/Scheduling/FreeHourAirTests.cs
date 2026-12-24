using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Heure libre (complement ADR-0011 du 2026-11-11) avec le vrai moteur d'antenne (<see cref="AirSimulation"/>) sur la playlist du serveur,
/// et le chargeur seul pour les cas limites. Cas reel du 2026-11-11 : heure faite a la main (top, promo, titre, promo, emission de 59:15 partie a +04:05,
/// fin a +63:20). Marquee « Heure libre » : l'emission passe en entier ; l'heure suivante, chargee a H:45, reprend a la fin de l'emission sur la ligne
/// prevue a cet instant, pas sur son top ; jamais de silence ; le top d'apres part a l'heure.
/// </summary>
public sealed class FreeHourAirTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime H = T0, Y = T0.AddHours(1), Z = T0.AddHours(2);
    private static readonly TimeSpan RealShow = TimeSpan.FromSeconds(3555); // 59:15

    public FreeHourAirTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    private sealed record Setup(SchedulingService Svc, DurableWriter Writer, PlaylistStore Store, LogLoader Loader, List<IncidentDto> Incidents) : IAsyncDisposable
    {
        public ValueTask DisposeAsync() => Writer.DisposeAsync();
    }

    /// <summary>Programmation par defaut sur trois heures, l'heure H faite a la main (emission de <paramref name="show"/>), marquee libre ou non.</summary>
    private async Task<Setup> PrepareAsync(TimeSpan show, bool free = true, int hours = 4, int? extraHardAtMs = null)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(hours), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, H, _st.ShowHourXml(show, extraHardAtMs));
        if (free) (await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-1), "test")).IsFree.Should().BeTrue();
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var incidents = new List<IncidentDto>();
        return new Setup(svc, writer, store, new LogLoader(_st.Db, raiseIncident: incidents.Add, scheduling: svc), incidents);
    }

    private long SpotId()
    {
        using var db = _st.Db();
        return db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Ad).OrderBy(m => m.Id).Select(m => m.Id).First();
    }

    /// <summary>La ligne de l'heure prevue a l'instant donne (depart prevu au plus tard a cet instant, la derniere).</summary>
    private static LogEntryRow PlannedAt(List<LogEntryRow> rows, DateTime at) => rows.Last(r => r.ScheduledAtUtc <= at);

    [Fact]
    public async Task Real_case_the_show_passes_whole_and_the_next_hour_resumes_at_the_end_on_the_line_planned_then_without_silence()
    {
        await using var s = await PrepareAsync(RealShow);
        // Un spot juste apres le top de l'heure suivante : il tombe avant la reprise, il ne passera pas et l'incident le nomme.
        await s.Svc.InsertEntryAsync(_st.StationId, Y, 1, SpotId(), editedBy: "test");
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));

        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(45).AddSeconds(10));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));

        var resumeAt = H + FreeHourStation.ShowOffset + RealShow; // 63:20
        resumeAt.Should().Be(Y.AddSeconds(200));
        var rows = _st.Rows(Y);
        var planned = PlannedAt(rows, resumeAt);
        int k = rows.IndexOf(rows.First(r => r.Id == planned.Id));
        _out.WriteLine($"reprise a {resumeAt:HH:mm:ss} UTC sur la ligne {k} « {planned.Title} » prevue a {planned.ScheduledAtUtc:HH:mm:ss}");
        k.Should().BeGreaterThan(1, "le top et le spot sont prevus avant la reprise");
        rows.Take(k).Should().OnlyContain(r => r.State == 3 && r.PlaylistEntryId == null && r.Note!.StartsWith("non diffusé : heure libre de 12 h jusqu'à 13:03:20"),
            "ce qui etait prevu avant la reprise ne passe pas : etat 3, note, jamais insere");
        rows.Skip(k).Should().OnlyContain(r => r.State == 1 && r.PlaylistEntryId != null);
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).ToList();
        lines.Should().HaveCount(rows.Count - k);
        lines[0].Title.Should().Be(planned.Title);
        lines[0].Timing.Should().Be(EntryTiming.Normal, "la ligne de reprise part a la suite de l'heure libre, sans attendre");
        lines.Skip(1).Where(e => e.Timing != EntryTiming.Normal).Should().OnlyContain(e => e.FixedTimeUtc > resumeAt, "les reperes plus loin restent");
        lines.Skip(1).Count(e => e.Timing != EntryTiming.Normal).Should().Be(rows.Skip(k + 1).Count(r => r.Timing != 0));
        s.Incidents.Should().ContainSingle(i => i.Kind == "programmation").Which.Message.Should()
            .Contain("Heure libre de 12 h jusqu'à 13:03:20").And.Contain($"reprend à 13:03:20 sur « {MediaDeleteRules.Label(planned.Artist, planned.Title)} »").And.Contain("spot « Annonceur — Spot 0 »").And.Contain("« Jingle");
        (await s.Svc.GetHourAsync(_st.StationId, Y))!.State.Should().Be(1);

        sim.RunUntil(Y.AddMinutes(45).AddSeconds(10));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));
        var nextTop = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Z);
        nextTop.Timing.Should().Be(EntryTiming.Hard, "l'heure d'apres est ordinaire : son top garde son heure fixe");
        sim.RunUntil(Z.AddSeconds(30));

        foreach (var i in sim.Incidents) _out.WriteLine($"incident moteur : {i.Message}");
        var all = s.Store.Playlist.Snapshot();
        var show = all.Single(e => e.Title == FreeHourStation.ShowTitle);
        var showStart = sim.StartOf(show.Id)!.Value;
        var showEnd = sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind is EntryEventKind.Ended or EntryEventKind.Cut);
        _out.WriteLine($"emission : {showStart:HH:mm:ss.fff} -> {showEnd.AtUtc:HH:mm:ss.fff} ({showEnd.Kind}, {showEnd.Played})");
        (showStart - (H + FreeHourStation.ShowOffset)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "partie a +04:05");
        showEnd.Kind.Should().Be(EntryEventKind.Ended, "jamais coupee");
        (showEnd.Played - RealShow).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "passee en entier");
        sim.Events.Where(e => e.Entry.LogHourUtc == H).Should().NotContain(e => e.Kind == EntryEventKind.Skipped || e.Kind == EntryEventKind.Cut, "rien n'est saute ni coupe dans l'heure libre");
        all.Where(e => e.LogHourUtc == H).Should().OnlyContain(e => e.Status == EntryStatus.Played);

        var resumeLine = lines[0].Id;
        var resumedAt = sim.StartOf(resumeLine)!.Value;
        _out.WriteLine($"reprise reelle a {resumedAt:HH:mm:ss.fff} sur « {lines[0].Title} »");
        (resumedAt - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "a 13:03:20, la ligne prevue a cet instant");
        sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.AtUtc >= Y && e.AtUtc < resumeAt.AddMilliseconds(-50)).Should().BeEmpty("rien ne part entre le top et la reprise : l'emission continue");
        sim.SilentBlocks.Should().BeEmpty("jamais de silence, ni a la reprise ni ailleurs");
        (sim.StartOf(nextTop.Id)!.Value - Z).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top d'apres part a l'heure");
        sim.Incidents.Should().NotContain(i => i.Message.Contains("dépassée"));
    }

    [Fact]
    public async Task A_free_hour_of_58_minutes_ends_before_the_top_the_next_hour_keeps_its_top_on_time_and_nothing_is_skipped()
    {
        await using var s = await PrepareAsync(TimeSpan.FromMinutes(58) - FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(45).AddSeconds(10));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));
        var rows = _st.Rows(Y);
        rows.Should().OnlyContain(r => r.State == 1, "l'heure libre finit avant le top : l'heure suivante arrive entiere, comme avant");
        var top = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y);
        top.Timing.Should().Be(EntryTiming.Hard);
        top.FixedTimeUtc.Should().Be(Y);
        s.Incidents.Should().BeEmpty();
        sim.RunUntil(Y.AddSeconds(30));
        var show = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind is EntryEventKind.Ended or EntryEventKind.Cut).Kind.Should().Be(EntryEventKind.Ended);
        (sim.StartOf(top.Id)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top part a son heure");
    }

    [Fact]
    public async Task A_two_hour_show_covers_the_next_hour_entirely_then_the_hour_after_resumes_at_its_end()
    {
        var show = TimeSpan.FromHours(2) - FreeHourStation.ShowOffset + TimeSpan.FromSeconds(200); // fin a Z+03:20
        await using var s = await PrepareAsync(show);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        var started = H + FreeHourStation.ShowOffset;
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, started);

        (await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15))).Should().Be(0, "rien de l'heure couverte n'entre dans la playlist");
        _st.Rows(Y).Should().OnlyContain(r => r.State == 3 && r.PlaylistEntryId == null && r.Note!.Contains("jusqu'à 14:03:20"));
        _st.HourState(Y).Should().Be(1, "l'heure couverte est traitee : elle n'est pas rechargee");
        s.Incidents.Should().ContainSingle().Which.Message.Should().Contain("elle couvre toute l'heure de 13 h");
        s.Store.Playlist.Snapshot().Should().NotContain(e => e.LogHourUtc == Y);

        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, Y.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var resumeAt = Z.AddSeconds(200);
        var rows = _st.Rows(Z);
        var planned = PlannedAt(rows, resumeAt);
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Z).ToList();
        lines[0].Title.Should().Be(planned.Title, "l'heure d'apres reprend a la fin de l'emission, sur la ligne prevue a cet instant");
        lines[0].Timing.Should().Be(EntryTiming.Normal);
        s.Store.Playlist.Snapshot().SkipWhile(e => e.Title != FreeHourStation.ShowTitle).Skip(1).First().Id.Should().Be(lines[0].Id, "juste apres l'emission");
    }

    [Fact]
    public async Task Two_free_hours_in_a_row_the_second_follows_whole_without_its_top_and_the_third_resumes_at_its_end()
    {
        await using var s = await PrepareAsync(RealShow);
        // L'heure Y faite a la main elle aussi, libre : une emission de 50:00.
        await s.Svc.ImportHourAsync(_st.StationId, Y, _st.ShowHourXml(TimeSpan.FromMinutes(50)));
        await s.Svc.SetHourFreeAsync(_st.StationId, Y, true, H, "test");
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);

        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var second = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).ToList();
        second.Should().HaveCount(_st.Rows(Y).Count, "une heure libre a la suite arrive entiere, rien n'expire");
        second.Should().OnlyContain(e => e.Timing == EntryTiming.Normal, "sa premiere ligne part sans attendre son top");
        _st.Rows(Y).Should().OnlyContain(r => r.State == 1);
        s.Incidents.Should().BeEmpty();

        FreeHourStation.ShowOnAir(s.Store.Playlist, Y, Y.AddSeconds(200) + FreeHourStation.ShowOffset); // emission de la seconde a l'antenne
        // Fin prevue de la seconde : 13:03:20 + 04:05 + 50:00 = 13:57:25 (heure locale), avant le top de 14 h : l'heure d'apres garde son top.
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, Y.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var third = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Z);
        third.Timing.Should().Be(EntryTiming.Hard);
        third.FixedTimeUtc.Should().Be(Z);
    }

    [Fact]
    public async Task Two_free_hours_in_a_row_that_overrun_the_third_hour_resumes_at_the_end_of_the_second()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Svc.ImportHourAsync(_st.StationId, Y, _st.ShowHourXml(TimeSpan.FromMinutes(58)));
        await s.Svc.SetHourFreeAsync(_st.StationId, Y, true, H, "test");
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        FreeHourStation.ShowOnAir(s.Store.Playlist, Y, Y.AddSeconds(200) + FreeHourStation.ShowOffset);
        // Fin prevue de la seconde : Y+03:20 + 04:05 + 58:00 = Z+05:25.
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, Y.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var resumeAt = Z.AddSeconds(325);
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Z).ToList();
        lines[0].Title.Should().Be(PlannedAt(_st.Rows(Z), resumeAt).Title);
        lines[0].Timing.Should().Be(EntryTiming.Normal);
        s.Incidents.Should().ContainSingle().Which.Message.Should().StartWith("Heure libre de 13 h jusqu'à 14:05:25");
    }

    [Fact]
    public async Task The_resume_line_loses_an_imposed_time_already_passed_and_later_markers_stay()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        var resumeAt = Y.AddSeconds(200);
        // Heure fixe posee a la main sur la ligne prevue a la reprise, plus tot qu'elle : son heure est passee quand l'heure reprend.
        var rows = _st.Rows(Y);
        var planned = PlannedAt(rows, resumeAt);
        using (var db = _st.Db())
        {
            var r = db.LogEntries.Single(x => x.Id == planned.Id);
            r.Timing = (int)EntryTiming.Hard;
            r.FixedTimeUtc = planned.ScheduledAtUtc;
            db.SaveChanges();
        }
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).ToList();
        lines[0].Title.Should().Be(planned.Title);
        lines[0].Timing.Should().Be(EntryTiming.Normal, "une heure fixe deja passee a la reprise ferait couper ou sauter");
        lines.Where(e => e.Timing == EntryTiming.Soft).Select(e => e.FixedTimeUtc).Should().Equal(Y.AddMinutes(20), Y.AddMinutes(40));
    }

    [Fact]
    public async Task A_resume_inside_the_top_takes_the_top_without_its_fixed_time()
    {
        // Emission finie 4 s apres l'heure : le top (8 s) est la ligne prevue a cet instant ; il part a la suite, sans son heure fixe.
        await using var s = await PrepareAsync(TimeSpan.FromHours(1) - FreeHourStation.ShowOffset + TimeSpan.FromSeconds(4));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var rows = _st.Rows(Y);
        rows.Should().OnlyContain(r => r.State == 1, "rien n'expire : le top est la ligne prevue a 13:00:04");
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).ToList();
        lines.Should().HaveCount(rows.Count);
        lines[0].Title.Should().Be(rows[0].Title);
        lines[0].Timing.Should().Be(EntryTiming.Normal, "le top implicite de la position 0 est passe a la reprise");
        lines[0].FixedTimeUtc.Should().BeNull();
        s.Incidents.Should().BeEmpty();
    }

    [Fact]
    public async Task A_resume_on_an_empty_voice_slot_goes_to_the_next_line_without_the_time_carried_from_the_slot()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        var resumeAt = Y.AddSeconds(200);
        // La ligne prevue a la reprise devient un emplacement voice track vide, a heure fixe : il est retire au chargement et son heure passerait a la suivante.
        var rows = _st.Rows(Y);
        var planned = PlannedAt(rows, resumeAt);
        int k = rows.FindIndex(r => r.Id == planned.Id);
        using (var db = _st.Db())
        {
            var r = db.LogEntries.Single(x => x.Id == planned.Id);
            r.Kind = ItemKind.Voicetrack; r.MediaItemId = null; r.FilePath = ""; r.Title = "Voix"; r.Artist = VoiceTrackConventions.Artist;
            r.VoiceSlotMs = r.DurationMs; r.Timing = (int)EntryTiming.Hard; r.FixedTimeUtc = r.ScheduledAtUtc;
            db.SaveChanges();
        }
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).ToList();
        lines[0].Title.Should().Be(rows[k + 1].Title, "l'emplacement vide n'est jamais diffuse : la ligne d'apres reprend");
        lines[0].Timing.Should().Be(EntryTiming.Normal, "l'heure reportee de l'emplacement est passee a la reprise");
        s.Incidents.Should().Contain(i => i.Kind == "voicetrack");
        _st.Rows(Y)[k].State.Should().Be(3);
    }

    [Fact]
    public async Task With_a_long_horizon_the_hours_loaded_in_the_same_pass_follow_the_rule_and_the_hour_after_keeps_its_top()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromHours(2) + TimeSpan.FromMinutes(5));
        var list = s.Store.Playlist.Snapshot();
        var y = list.Where(e => e.LogHourUtc == Y).ToList();
        y[0].Title.Should().Be(PlannedAt(_st.Rows(Y), Y.AddSeconds(200)).Title, "projection depuis le top de l'heure libre, chargee dans la meme passe");
        y[0].Timing.Should().Be(EntryTiming.Normal);
        var z = list.First(e => e.LogHourUtc == Z);
        z.Timing.Should().Be(EntryTiming.Hard, "l'heure libre finit avant 14 h : l'heure d'apres reste ordinaire, meme si l'heure calee deborde");
        z.FixedTimeUtc.Should().Be(Z);
        list.Where(e => e.LogHourUtc == H).Select(e => e.Timing).Should().Equal(EntryTiming.Hard, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal);
    }

    [Fact]
    public async Task Load_next_hour_aligns_the_next_hour_and_after_clearing_it_is_aligned_again()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        var planned = PlannedAt(_st.Rows(Y), Y.AddSeconds(200));
        // Le top porte deja une note : elle reste derriere celle de l'heure libre, sans doublon apres un second chargement.
        using (var db = _st.Db())
        {
            var top = db.LogEntries.Single(x => x.LogHour!.HourStartUtc == Y && x.LogHour.LogListId == 0 && x.Position == 0);
            top.Note = "remplacé à la main";
            db.SaveChanges();
        }

        // « Charger l'heure suivante » a 12:30 (heure locale) : meme porte, meme regle.
        var now = H.AddMinutes(30);
        (await s.Loader.LoadNextHourAsync(_st.StationId, s.Store, now)).HourStartUtc.Should().Be(Y);
        var first = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y);
        first.Title.Should().Be(planned.Title);
        first.Timing.Should().Be(EntryTiming.Normal);

        // « Vider » : l'heure a venir est rendue au chargement, puis rechargee : calee de nouveau, une seule fois.
        var removed = s.Store.Playlist.Snapshot().Where(e => e.IsPending && e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().ToList();
        s.Store.Playlist.ClearPending();
        (await s.Loader.ReleaseRemovedHoursAsync(_st.StationId, s.Store, removed, now)).Should().Be(1);
        _st.HourState(Y).Should().Be(0);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, now.AddSeconds(5), TimeSpan.FromMinutes(15));
        await s.Loader.LoadNextHourAsync(_st.StationId, s.Store, now.AddSeconds(10));
        var again = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y && e.IsPending).ToList();
        again[0].Title.Should().Be(planned.Title);
        again[0].Timing.Should().Be(EntryTiming.Normal);
        s.Store.Playlist.Snapshot().Count(e => e.LogHourUtc == Y).Should().Be(again.Count, "une seule fois dans la playlist");
        _st.Rows(Y).Count(r => r.State == 1).Should().Be(again.Count);
        _st.Rows(Y)[0].Note.Should().Be("non diffusé : heure libre de 12 h jusqu'à 13:03:20 · remplacé à la main", "la note de la ligne reste, celle de l'heure libre n'est pas doublée");
        _st.Rows(Y).Where(r => r.State == 3).Should().OnlyContain(r => r.Note!.IndexOf("heure libre", StringComparison.Ordinal) == r.Note.LastIndexOf("heure libre", StringComparison.Ordinal));
    }

    [Fact]
    public async Task A_line_out_of_the_log_at_a_fixed_time_before_the_resume_no_longer_cuts_the_free_hour()
    {
        // Relecture (remarque 3) : un evenement a insere a l'avance une ligne a 13:01:00 (heure fixe) ; l'heure libre finit a 13:03:20 : elle passe a la reprise.
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        var jingle = s.Store.Playlist.Append(new PlaylistEntry
        {
            Title = "Annonce de l'événement",
            Artist = "",
            FilePath = "sim:8000/annonce",
            DurationMs = 8000,
            Cues = new CuePointsDto(0, 8000, null, null, null, null, null, 0),
            Timing = EntryTiming.Hard,
            FixedTimeUtc = Y.AddMinutes(1),
        });
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var line = s.Store.Playlist.Snapshot().Single(e => e.Id == jingle.Id);
        line.Timing.Should().Be(EntryTiming.Normal, "elle couperait l'heure libre à 13:01");
        line.FixedTimeUtc.Should().BeNull();
    }

    [Fact]
    public async Task After_clearing_an_hour_reloaded_the_ordinary_way_keeps_no_free_hour_note_and_no_new_incident()
    {
        // Relecture (remarque 2) : l'heure calee est videe puis revient alors que l'heure libre n'est plus a l'antenne : chemin ordinaire, sans la note.
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H + FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        _st.Rows(Y).Should().Contain(r => r.State == 3);
        int incidents = s.Incidents.Count;
        var now = H.AddMinutes(50);
        // L'emission est arretee (jouee), puis « Vider » : l'heure suivante revient par le chemin ordinaire.
        s.Store.Playlist.Mutate(list => { var show = list.Single(e => e.Title == FreeHourStation.ShowTitle); show.Status = EntryStatus.Played; show.EndedAtUtc = now; });
        var removed = s.Store.Playlist.Snapshot().Where(e => e.IsPending && e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().ToList();
        s.Store.Playlist.ClearPending();
        (await s.Loader.ReleaseRemovedHoursAsync(_st.StationId, s.Store, removed, now)).Should().Be(1);
        await s.Loader.LoadNextHourAsync(_st.StationId, s.Store, now.AddSeconds(5));
        var rows = _st.Rows(Y);
        rows.Should().OnlyContain(r => r.State == 1 && (r.Note == null || !r.Note.StartsWith("non diffusé")), "chemin ordinaire : l'heure entière, sans la note de l'heure libre");
        s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y).Timing.Should().Be(EntryTiming.Hard);
        s.Incidents.Should().HaveCount(incidents, "aucun incident de plus");
    }

    [Fact]
    public async Task A_free_hour_loaded_at_its_time_keeps_its_top_and_loses_imported_inner_fixed_times()
    {
        // Heure importee avec une heure fixe interne (titre a +00:38) : marquee libre, elle la perd au marquage, et au chargement par securite.
        await using var s = await PrepareAsync(RealShow, extraHardAtMs: 38_000);
        _st.Rows(H).Skip(1).Should().OnlyContain(r => r.Timing == 0, "retirees au marquage");
        using (var db = _st.Db())
        {
            // Une heure fixe interne revenue en base (import d'une image plus ancienne) : retiree au chargement.
            var r = db.LogEntries.Single(x => x.LogHour!.HourStartUtc == H && x.LogHour.LogListId == 0 && x.Position == 2);
            r.Timing = (int)EntryTiming.Hard; r.FixedTimeUtc = H.AddSeconds(38);
            db.SaveChanges();
        }
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        var lines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).ToList();
        lines[0].Timing.Should().Be(EntryTiming.Hard);
        lines[0].FixedTimeUtc.Should().Be(H, "l'heure libre part a son top");
        lines.Skip(1).Should().OnlyContain(e => e.Timing == EntryTiming.Normal, "rien ne la coupe ensuite");
    }
}
