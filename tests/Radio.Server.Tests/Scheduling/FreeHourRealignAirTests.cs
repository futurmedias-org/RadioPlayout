using System.Data.Common;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Diagnostics;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Heure libre, relecture du 2026-11-11 : la fin reelle de l'heure libre change apres le chargement de l'heure suivante (H:45). Vrai moteur en temps
/// simule (<see cref="AirSimulation"/>), chargeur toutes les 30 s et garde de recalage (<see cref="LogLoader.RealignAfterFreeHoursAsync"/>) apres chaque
/// changement de la playlist, comme la station ; bouche-trou de l'antenne devant une heure fixe. Fin plus tot (PLAY NEXT, ligne retiree), titre ajoute
/// apres H:45, pause, ecran pub insere par son evenement, reprise au milieu d'un ecran integre, changement d'heure : jamais de silence, rien de coupe,
/// reprise sur la ligne prevue a la vraie fin. Les heures ordinaires ne sont jamais touchees par la garde.
/// </summary>
public sealed class FreeHourRealignAirTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime H = T0, Y = T0.AddHours(1), Z = T0.AddHours(2);
    private static readonly TimeSpan RealShow = TimeSpan.FromSeconds(3555); // 59:15, fin a +63:20

    public FreeHourRealignAirTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    private sealed class Setup : IAsyncDisposable
    {
        public required SchedulingService Svc;
        public required DurableWriter Writer;
        public required PlaylistStore Store;
        public required LogLoader Loader;
        public required List<IncidentDto> Incidents;
        public int GuardChanges;
        public ValueTask DisposeAsync() => Writer.DisposeAsync();
    }

    private async Task<Setup> PrepareAsync(TimeSpan show, bool free = true, TimeSpan? closing = null, DateTime? hour = null)
    {
        var h = hour ?? H;
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, h, h.AddHours(4), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, h, _st.ShowHourXml(show, closing: closing));
        if (free) await svc.SetHourFreeAsync(_st.StationId, h, true, h.AddHours(-1), "test");
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var incidents = new List<IncidentDto>();
        return new Setup { Svc = svc, Writer = writer, Store = store, Loader = new LogLoader(_st.Db, raiseIncident: incidents.Add, scheduling: svc), Incidents = incidents };
    }

    /// <summary>
    /// Antenne simulee avec le bouche-trou de la station devant une heure fixe (titres synthetiques de 2 minutes). <paramref name="slowFiller"/> : le
    /// bouche-trou repond apres ce delai reel (une base lente, ou un pool de threads sature sur une machine chargee).
    /// </summary>
    private static AirSimulation Air(Setup s, DateTime start, TimeSpan? slowFiller = null)
    {
        var sim = new AirSimulation(start, playlist: s.Store.Playlist);
        int n = 0;
        sim.Engine.GapFiller = async (req, ct) =>
        {
            if (slowFiller is { } delay) await Task.Delay(delay, ct);
            var items = new List<PlaylistEntry>();
            for (var covered = TimeSpan.Zero; covered < req.Gap + TimeSpan.FromSeconds(5); covered += TimeSpan.FromMinutes(2))
            {
                n++;
                items.Add(new PlaylistEntry { Title = $"Bouche-trou {n}", Artist = "", FilePath = $"sim:120000/bt{n}", DurationMs = 120_000, Cues = new CuePointsDto(0, 120_000, null, null, null, null, null, 0), FadeOutMs = 500 });
            }
            return new GapFill(items, "musique de secours");
        };
        return sim;
    }

    /// <summary>Fait tourner l'antenne : chargeur toutes les 30 s, garde a chaque changement de la playlist (en AUTO, hors pause), comme la station.</summary>
    private async Task RunAsync(AirSimulation sim, Setup s, DateTime until)
    {
        var nextLoad = sim.Now;
        int version = -1;
        // L'horloge du rejeu s'arrete au dernier bloc rendu (juste avant l'instant demande) : le pas suit son propre instant.
        for (var t = sim.Now; t < until;)
        {
            t = t.AddSeconds(1) > until ? until : t.AddSeconds(1);
            sim.RunUntil(t);
            if (sim.Now >= nextLoad)
            {
                nextLoad = sim.Now.AddSeconds(30);
                await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));
                version = -1;
            }
            if (s.Store.Playlist.Version != version && !sim.Engine.IsPaused && sim.Engine.Mode == PlayoutMode.Auto)
            {
                version = s.Store.Playlist.Version;
                int n = await s.Loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, sim.Now);
                s.GuardChanges += n;
                if (n > 0) version = s.Store.Playlist.Version;
            }
        }
    }

    private static LogEntryRow PlannedAt(List<LogEntryRow> rows, DateTime at) => rows.Last(r => r.ScheduledAtUtc <= at);

    private void Dump(AirSimulation sim, DateTime from, DateTime to)
    {
        foreach (var e in sim.Events.Where(e => e.AtUtc >= from && e.AtUtc < to && e.Kind != EntryEventKind.Ended))
            _out.WriteLine($"{e.AtUtc:HH:mm:ss.fff} {e.Kind,-8} {e.Entry.Title} ({e.Entry.Timing} {e.Entry.FixedTimeUtc:HH:mm:ss})");
        var silent = sim.SilentBlocks.Where(t => t >= from && t < to).ToList();
        _out.WriteLine($"blocs muets : {silent.Count}{(silent.Count == 0 ? "" : $" ({silent.First():HH:mm:ss.fff} -> {silent.Last():HH:mm:ss.fff})")}");
        foreach (var i in sim.Incidents) _out.WriteLine($"incident moteur : {i.Message}");
    }

    /// <summary>Depart reel (evenement Started) de la ligne de playlist reliee a la ligne de log.</summary>
    private DateTime? StartOfRow(AirSimulation sim, long rowId)
    {
        using var db = _st.Db();
        var pid = db.LogEntries.AsNoTracking().Where(r => r.Id == rowId).Select(r => r.PlaylistEntryId).First();
        return pid is { } id ? sim.StartOf(id) : null;
    }

    private DateTime? StartOfTitle(AirSimulation sim, string title) => sim.Events.FirstOrDefault(e => e.Kind == EntryEventKind.Started && e.Entry.Title == title)?.Entry.StartedAtUtc;

    [Fact]
    public Task Play_next_during_the_show_before_the_hour_never_leaves_silence_and_the_next_top_leaves_at_its_hour() => PlayNextDuringTheShowAsync(null);

    /// <summary>
    /// Meme cas avec un bouche-trou qui repond en 300 ms reelles : le rejeu ne depend pas de l'ordonnancement des threads (une machine chargee faisait
    /// arriver le bouche-trou des dizaines de secondes d'antenne simulee apres sa demande, et le rejeu entendait un silence qui n'existe pas).
    /// </summary>
    [Fact]
    public Task Play_next_during_the_show_never_leaves_silence_even_when_the_gap_filler_answers_slowly() => PlayNextDuringTheShowAsync(TimeSpan.FromMilliseconds(300));

    private async Task PlayNextDuringTheShowAsync(TimeSpan? slowFiller)
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H, slowFiller);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y && e.IsPending).Timing.Should().Be(EntryTiming.Normal, "a H:45, l'heure suivante est calee sur la fin projetee");
        sim.Engine.PlayNext(); // l'operateur arrete l'emission a H:50
        await RunAsync(sim, s, Z.AddSeconds(30));
        Dump(sim, H.AddMinutes(49), Z.AddSeconds(30));

        var rows = _st.Rows(Y);
        (StartOfRow(sim, rows[0].Id)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top de l'heure revient et part a son heure");
        sim.SilentBlocks.Where(t => t >= H.AddMinutes(50)).Should().BeEmpty("jamais de silence : bouche-trou devant le top, aucun repère souple qui attend");
        rows.Should().OnlyContain(r => r.State == 1 && r.PlaylistEntryId != null, "toutes les lignes de l'heure passent, aucune ne reste sautée");
        var nextTop = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Z);
        (sim.StartOf(nextTop.Id)!.Value - Z).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
        s.Incidents.Should().Contain(i => i.Message.StartsWith("Heure libre finie plus tôt, à 12:50:00"));
    }

    [Fact]
    public async Task Removing_the_closing_line_resumes_the_next_hour_at_the_line_planned_at_the_real_end()
    {
        await using var s = await PrepareAsync(RealShow, closing: TimeSpan.FromMinutes(5));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        var rows = _st.Rows(Y);
        var late = PlannedAt(rows, Y.AddSeconds(500));
        s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y && e.IsPending).Title.Should().Be(late.Title, "calee a H:45 sur la fin avec le titre de clôture (+68:20)");
        s.Store.Playlist.Remove(s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ClosingTitle).Id);
        await RunAsync(sim, s, Y.AddMinutes(10));
        Dump(sim, Y, Y.AddMinutes(10));

        var resumeAt = Y.AddSeconds(200);
        rows = _st.Rows(Y);
        var planned = PlannedAt(rows, resumeAt);
        var startedAt = StartOfRow(sim, planned.Id);
        _out.WriteLine($"reprise sur « {planned.Title} » a {startedAt:HH:mm:ss.fff}");
        startedAt.Should().NotBeNull("la ligne prevue a la vraie fin est remise et passe");
        (startedAt!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
        sim.SilentBlocks.Should().BeEmpty();
        rows.TakeWhile(r => r.Id != planned.Id).Should().OnlyContain(r => r.State == 3);
        s.Incidents.Should().Contain(i => i.Message.Contains("elle finit plus tôt, à 13:03:20") && i.Message.Contains("passe"));
    }

    [Fact]
    public async Task A_title_added_after_H45_to_a_58_minute_free_hour_is_not_cut_the_next_hour_becomes_aligned()
    {
        await using var s = await PrepareAsync(TimeSpan.FromMinutes(58) - FreeHourStation.ShowOffset);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        var top = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y);
        top.Timing.Should().Be(EntryTiming.Hard, "a H:45 l'heure libre finissait a 58:00 : l'heure suivante gardait son top");
        long music;
        using (var db = _st.Db()) music = db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Music && m.DurationMs == 200_000).Select(m => m.Id).First();
        var media = await _st.Db().MediaItems.AsNoTracking().FirstAsync(m => m.Id == music);
        int idx = s.Store.Playlist.Snapshot().ToList().FindIndex(e => e.Title == FreeHourStation.ShowTitle) + 1;
        var added = s.Store.Playlist.Insert(idx, PlaylistStore.FromMedia(media));
        await RunAsync(sim, s, Y.AddMinutes(5));
        Dump(sim, H.AddMinutes(57), Y.AddMinutes(5));

        sim.Events.Where(e => e.Entry.Id == added.Id).Select(e => e.Kind).Should().Equal(EntryEventKind.Started, EntryEventKind.Ended);
        sim.StartOf(top.Id).Should().BeNull("le top est passé pendant le titre ajouté : il ne coupe rien");
        var end = H.AddMinutes(58).AddMilliseconds(196_000); // segue du titre ajoute, 4 s avant sa fin
        var planned = PlannedAt(_st.Rows(Y), end);
        (StartOfRow(sim, planned.Id)!.Value - end).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "reprise sur la ligne prevue a la nouvelle fin");
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task A_pause_during_the_show_after_H45_shifts_the_resume_to_the_real_end()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        sim.Engine.Pause();
        await RunAsync(sim, s, H.AddMinutes(53));
        sim.Engine.ResumePaused();
        await RunAsync(sim, s, Y.AddMinutes(10));
        Dump(sim, Y, Y.AddMinutes(10));

        var show = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind is EntryEventKind.Ended or EntryEventKind.Cut).Kind.Should().Be(EntryEventKind.Ended, "jamais coupée");
        var end = sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind == EntryEventKind.Ended).AtUtc;
        _out.WriteLine($"fin reelle de l'emission : {end:HH:mm:ss.fff}");
        (end - Y.AddSeconds(200 + 180)).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), "trois minutes de pause");
        var planned = PlannedAt(_st.Rows(Y), end);
        (StartOfRow(sim, planned.Id)!.Value - end).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "reprise sur la ligne prevue a la vraie fin");
        sim.SilentBlocks.Where(t => t < H.AddMinutes(50) || t >= H.AddMinutes(53).AddSeconds(1)).Should().BeEmpty("seule la pause voulue est muette");
    }

    [Fact]
    public async Task A_screen_its_event_will_insert_during_the_show_is_counted_from_H45_and_plays_whole_before_the_resume()
    {
        await using var s = await PrepareAsync(RealShow);
        int listId;
        using (var db = _st.Db())
        {
            var list = new LogList { StationId = _st.StationId, Code = "PUB50", Name = "Écran pub H50", InsertOffsetMin = 50 };
            db.LogLists.Add(list);
            await db.SaveChangesAsync();
            listId = list.Id;
            var spots = await db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Ad).OrderBy(m => m.Id).ToListAsync();
            var screen = new LogHourRow { StationId = _st.StationId, LogListId = listId, HourStartUtc = H, ClockName = "Pub", State = 0, PlannedMs = spots.Count * 30_000 };
            for (int i = 0; i < spots.Count; i++)
                screen.Entries.Add(new LogEntryRow
                {
                    StationId = _st.StationId,
                    Position = i,
                    MediaItemId = spots[i].Id,
                    Kind = ItemKind.Ad,
                    Title = spots[i].Title,
                    Artist = spots[i].Artist,
                    FilePath = spots[i].FilePath,
                    DurationMs = 30_000,
                    CueOutMs = 30_000,
                    AirLengthMs = 30_000,
                    ScheduledAtUtc = H.AddMinutes(50).AddSeconds(30 * i)
                });
            db.LogHours.Add(screen);
            await db.SaveChangesAsync();
        }
        await new EventService(_st.Db).SaveEventAsync(new EventDto(0, _st.StationId, "Écran PUB50", true, EventSchedule.Hourly("50").ToDto(),
            new ActionList("Écran PUB50", new PlayoutAction[] { new InsertListAction("PUB50", InsertPosition.Top) }).ToXml(), null, null));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(46));
        var resumeAt = Y.AddSeconds(200 + 4 * 30);
        var planned = PlannedAt(_st.Rows(Y), resumeAt);
        s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y && e.IsPending).Title.Should().Be(planned.Title, "a H:45, l'écran de :50 compte dans la fin de l'heure libre");

        // :50 : l'evenement insere l'ecran apres la ligne a l'antenne (InsertList, position Top), comme le ferait l'action.
        await RunAsync(sim, s, H.AddMinutes(50));
        var screenEntries = _st.Db().LogEntries.AsNoTracking().Where(e => e.LogHour!.LogListId == listId).OrderBy(e => e.Position).ToList()
            .Select(r => { var e = SchedulingMapping.ToPlaylistEntry(r); e.Screen = "Écran pub H50"; e.Note = "PUB50"; return e; }).ToList();
        int at = s.Store.Playlist.Snapshot().ToList().FindIndex(e => e.IsPending);
        for (int i = 0; i < screenEntries.Count; i++) s.Store.Playlist.Insert(at + i, screenEntries[i]);
        using (var db = _st.Db()) await db.LogHours.Where(h => h.LogListId == listId).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        await RunAsync(sim, s, Y.AddMinutes(8));
        Dump(sim, Y, Y.AddMinutes(8));

        var spotsStarted = sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.Screen == "Écran pub H50").Select(e => e.AtUtc).ToList();
        spotsStarted.Should().HaveCount(4);
        (spotsStarted[0] - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'écran passe après l'émission, en entier");
        (StartOfRow(sim, planned.Id)!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
        sim.Events.Should().NotContain(e => e.Kind == EntryEventKind.Cut);
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task A_resume_falling_inside_an_integrated_screen_plays_the_whole_screen_from_its_opening()
    {
        // Emission de 64:15 : fin a +68:20, au milieu de l'heure suivante, la ou l'ecran integre est pose.
        await using var s = await PrepareAsync(RealShow + TimeSpan.FromMinutes(5));
        var resumeAt = Y.AddSeconds(500);
        var rows = _st.Rows(Y);
        int k = rows.FindIndex(r => r.Id == PlannedAt(rows, resumeAt).Id);
        k.Should().BeGreaterThan(1);
        using (var db = _st.Db())
        {
            var list = new LogList { StationId = _st.StationId, Code = "PUB00", Name = "Écran pub H00", InsertOffsetMin = 0 };
            db.LogLists.Add(list);
            await db.SaveChangesAsync();
            // L'ecran integre couvre la ligne d'avant la reprise, la ligne prevue a la reprise et la suivante.
            foreach (var r in db.LogEntries.Where(r => r.LogHour!.HourStartUtc == Y && r.LogHour.LogListId == 0 && r.Position >= rows[k - 1].Position && r.Position <= rows[k + 1].Position))
            { r.ScreenListId = list.Id; r.ScreenName = "Écran pub H00"; }
            await db.SaveChangesAsync();
        }
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, Y.AddMinutes(20));
        Dump(sim, Y, Y.AddMinutes(20));

        rows = _st.Rows(Y);
        (StartOfRow(sim, rows[k - 1].Id)!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'écran repasse depuis son ouverture");
        StartOfRow(sim, rows[k].Id).Should().NotBeNull();
        StartOfRow(sim, rows[k + 1].Id).Should().NotBeNull();
        rows.Take(k - 1).Should().OnlyContain(r => r.State == 3);
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task An_ordinary_hour_is_never_touched_by_the_guard()
    {
        await using var s = await PrepareAsync(RealShow, free: false);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        sim.Engine.PlayNext();
        await RunAsync(sim, s, Y.AddMinutes(2));
        s.GuardChanges.Should().Be(0, "aucune heure libre : la garde ne fait rien");
        var top = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y);
        top.Timing.Should().Be(EntryTiming.Hard);
        (sim.StartOf(top.Id)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
        _st.Rows(Y).Should().OnlyContain(r => r.State == 1);
    }

    /// <summary>Lignes en attente de l'heure suivante et lignes hors log qui la suivent (ajouts a la main), dans l'ordre de la playlist.</summary>
    private static List<long> NextHourOrder(Setup s, long? manualId = null)
        => s.Store.Playlist.Snapshot().Where(e => e.IsPending && (e.LogHourUtc == Y || e.Id == manualId)).Select(e => e.Id).ToList();

    [Fact]
    public async Task Operator_edits_of_the_next_hour_survive_the_guard_and_a_later_realign()
    {
        await using var s = await PrepareAsync(RealShow);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        var y = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y && e.IsPending).ToList();
        y.Count.Should().BeGreaterThan(8);
        var rowsBefore = _st.Rows(Y);

        // Pendant l'emission, l'operateur retire une ligne de l'heure suivante, en deplace une autre plus haut et insere un jingle entre deux lignes.
        var removed = y.Skip(2).First(e => y.Count(x => x.Title == e.Title) == 1);
        s.Store.Playlist.Remove(removed.Id);
        await RunAsync(sim, s, H.AddMinutes(51));
        var moved = y[6];
        s.Store.Playlist.Move(moved.Id, s.Store.Playlist.Snapshot().ToList().FindIndex(e => e.Id == y[1].Id));
        await RunAsync(sim, s, H.AddMinutes(52));
        var media = await _st.Db().MediaItems.AsNoTracking().FirstAsync(m => m.StationId == _st.StationId && m.Kind == ItemKind.Jingle && m.Title != "Jingle 0");
        var jingle = s.Store.Playlist.Insert(s.Store.Playlist.Snapshot().ToList().FindIndex(e => e.Id == y[4].Id), PlaylistStore.FromMedia(media));
        await RunAsync(sim, s, H.AddMinutes(53));

        var expected = y.Select(e => e.Id).Where(id => id != removed.Id).ToList();
        expected.Remove(moved.Id);
        expected.Insert(expected.IndexOf(y[1].Id), moved.Id);
        expected.Insert(expected.IndexOf(y[4].Id), jingle.Id);
        NextHourOrder(s, jingle.Id).Should().Equal(expected, "la garde ne défait rien : ligne retirée absente, ligne déplacée et jingle ajouté à leur place");

        // Puis la fin de l'heure libre recule (trois minutes de pause) : la garde recale l'heure, sans reprendre ce que l'operateur a fait.
        sim.Engine.Pause();
        await RunAsync(sim, s, H.AddMinutes(56));
        sim.Engine.ResumePaused();
        await RunAsync(sim, s, H.AddMinutes(57));
        var after = NextHourOrder(s, jingle.Id);
        _out.WriteLine("apres la pause : " + string.Join(" | ", s.Store.Playlist.Snapshot().Where(e => after.Contains(e.Id)).Select(e => e.Title)));
        after.Should().Equal(expected.Where(after.Contains), "même ordre, seules des lignes prévues avant la nouvelle reprise sont retirées");
        after.Should().Contain(jingle.Id).And.Contain(moved.Id).And.NotContain(removed.Id);
        after.Count.Should().BeLessThan(expected.Count, "la reprise a reculé : des lignes de début d'heure ne passent plus");
        s.Store.Playlist.Snapshot().Should().NotContain(e => e.LogHourUtc == Y && e.Title == removed.Title, "une ligne retirée par l'opérateur ne revient jamais");
        var rows = _st.Rows(Y);
        var removedRow = rowsBefore.Single(r => r.PlaylistEntryId == removed.Id);
        (rows.Single(r => r.Id == removedRow.Id).Note ?? "").Should().NotStartWith("non diffusé : heure libre", "elle n'a pas été sautée par l'heure libre");
        foreach (var id in expected.Except(after).Where(id => id != jingle.Id))
            rows.Single(r => r.Id == rowsBefore.Single(b => b.PlaylistEntryId == id).Id).Should().Match<LogEntryRow>(r => r.State == 3 && r.Note!.StartsWith("non diffusé : heure libre"));

        // L'antenne reprend sur la premiere ligne restante, a la fin reelle, sans silence.
        await RunAsync(sim, s, Y.AddMinutes(20));
        var end = sim.Events.Single(e => e.Entry.Title == FreeHourStation.ShowTitle && e.Kind == EntryEventKind.Ended).AtUtc;
        (sim.StartOf(after[0])!.Value - end).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
        sim.StartOf(jingle.Id).Should().NotBeNull();
        sim.SilentBlocks.Where(t => t < H.AddMinutes(53) || t >= H.AddMinutes(56).AddSeconds(1)).Should().BeEmpty("seule la pause voulue est muette");
    }

    /// <summary>Contextes dont l'ecriture echoue tant que <see cref="FailingWrites.Fail"/> est vrai ; compte les essais.</summary>
    private sealed class FailingWrites : SaveChangesInterceptor
    {
        public bool Fail;
        public int Attempts;
        public override ValueTask<InterceptionResult<int>> SavingChangesAsync(DbContextEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
        {
            if (!Fail || eventData.Context?.ChangeTracker.HasChanges() != true) return ValueTask.FromResult(result);
            Interlocked.Increment(ref Attempts);
            throw new InvalidOperationException("écriture refusée (test)");
        }
    }

    private Func<RadioDbContext> Hooked(IInterceptor hook)
    {
        var options = new DbContextOptionsBuilder<RadioDbContext>(_st.Options).AddInterceptors(hook).Options;
        return () => new RadioDbContext(options);
    }

    [Fact]
    public async Task A_failed_log_write_leaves_the_playlist_unchanged_is_not_retried_in_a_loop_and_succeeds_later()
    {
        await using var s = await PrepareAsync(RealShow);
        var hook = new FailingWrites();
        s.Loader = new LogLoader(Hooked(hook), raiseIncident: s.Incidents.Add, scheduling: s.Svc);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        var before = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y && e.IsPending).Select(e => (e.Id, e.Timing, e.FixedTimeUtc)).ToList();

        // La base refuse d'ecrire : la pause decale la fin, la garde voudrait recaler l'heure.
        hook.Fail = true;
        sim.Engine.Pause();
        await RunAsync(sim, s, H.AddMinutes(53));
        sim.Engine.ResumePaused();
        await RunAsync(sim, s, H.AddMinutes(54));
        s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y && e.IsPending).Select(e => (e.Id, e.Timing, e.FixedTimeUtc)).Should().Equal(before,
            "base d'abord : une écriture qui échoue ne touche pas à la playlist");
        _out.WriteLine($"essais d'ecriture en echec : {hook.Attempts}");
        hook.Attempts.Should().BeInRange(1, 3, "un essai, puis pas avant 30 s : jamais à chaque tour");

        // La base revient : le recalage passe, l'heure reprend a la fin reelle sur la ligne prevue, sans doublon.
        hook.Fail = false;
        await RunAsync(sim, s, Y.AddMinutes(10));
        var end = sim.Events.Single(e => e.Entry.Title == FreeHourStation.ShowTitle && e.Kind == EntryEventKind.Ended).AtUtc;
        var rows = _st.Rows(Y);
        var planned = PlannedAt(rows, end);
        (StartOfRow(sim, planned.Id)!.Value - end).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
        rows.TakeWhile(r => r.Id != planned.Id).Should().OnlyContain(r => r.State == 3);
        var linked = rows.Where(r => r.State == 1).Select(r => r.PlaylistEntryId).ToList();
        linked.Should().OnlyHaveUniqueItems().And.OnlyContain(id => id != null && s.Store.Playlist.Snapshot().Any(e => e.Id == id));
        s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).Should().HaveCount(rows.Count(r => r.State == 1), "aucune ligne en double dans la playlist");
        sim.SilentBlocks.Where(t => t < H.AddMinutes(50) || t >= H.AddMinutes(53).AddSeconds(1)).Should().BeEmpty();
    }

    [Fact]
    public async Task A_failed_log_write_after_an_early_start_brings_nothing_back_until_the_base_writes_again()
    {
        await using var s = await PrepareAsync(RealShow);
        var hook = new FailingWrites();
        s.Loader = new LogLoader(Hooked(hook), raiseIncident: s.Incidents.Add, scheduling: s.Svc);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(50));
        int lines = s.Store.Playlist.Snapshot().Count(e => e.LogHourUtc == Y);
        hook.Fail = true;
        sim.Engine.PlayNext(); // l'emission s'arrete a H:50 : l'heure suivante part tot, ses lignes sautees devraient revenir
        await RunAsync(sim, s, H.AddMinutes(51));
        s.Store.Playlist.Snapshot().Count(e => e.LogHourUtc == Y).Should().Be(lines, "rien n'est remis tant que le log n'est pas écrit");
        hook.Attempts.Should().BeInRange(1, 3);

        hook.Fail = false;
        await RunAsync(sim, s, Z.AddSeconds(30));
        var rows = _st.Rows(Y);
        (StartOfRow(sim, rows[0].Id)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top revient une fois le log écrit");
        rows.Should().OnlyContain(r => r.State == 1 && r.PlaylistEntryId != null);
        rows.Select(r => r.PlaylistEntryId).Should().OnlyHaveUniqueItems();
        sim.SilentBlocks.Where(t => t >= H.AddMinutes(50)).Should().BeEmpty();
    }

    /// <summary>Compte les commandes envoyees a la base ; en retient une (la premiere apres <see cref="HoldNext"/>) jusqu'a <see cref="Release"/>.</summary>
    private sealed class CommandProbe : DbCommandInterceptor
    {
        public int Commands;
        private TaskCompletionSource? _hold;
        public readonly TaskCompletionSource Held = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly TaskCompletionSource _release = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public void HoldNext() => _hold = _release;
        public void Release() => _release.TrySetResult();

        private async Task CountAsync()
        {
            Interlocked.Increment(ref Commands);
            if (Interlocked.Exchange(ref _hold, null) is { } wait) { Held.TrySetResult(); await wait.Task; }
        }

        public override async ValueTask<InterceptionResult<DbDataReader>> ReaderExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result, CancellationToken cancellationToken = default)
        { await CountAsync(); return result; }

        public override async ValueTask<InterceptionResult<int>> NonQueryExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
        { await CountAsync(); return result; }

        public override async ValueTask<InterceptionResult<object>> ScalarExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<object> result, CancellationToken cancellationToken = default)
        { await CountAsync(); return result; }
    }

    [Fact]
    public async Task Without_a_free_hour_the_guard_takes_no_lock_and_sends_no_query()
    {
        await using var s = await PrepareAsync(RealShow, free: false);
        var probe = new CommandProbe();
        s.Loader = new LogLoader(Hooked(probe), raiseIncident: s.Incidents.Add, scheduling: s.Svc);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(46), TimeSpan.FromMinutes(15));
        s.Store.Playlist.Snapshot().Should().Contain(e => e.LogHourUtc == Y);

        int before = probe.Commands;
        for (int i = 0; i < 20; i++) (await s.Loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, H.AddMinutes(50))).Should().Be(0);
        probe.Commands.Should().Be(before, "les heures chargées sont connues en mémoire : aucune requête sans heure libre");

        // Verrou tenu par un chargement : la garde rend la main tout de suite, sans attendre ni rien faire.
        probe.HoldNext();
        var load = s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(50), TimeSpan.FromMinutes(15));
        await probe.Held.Task.WaitAsync(TimeSpan.FromSeconds(10));
        (await s.Loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, H.AddMinutes(50)).WaitAsync(TimeSpan.FromSeconds(2))).Should().Be(0, "sans heure libre : rien, pas même le verrou");
        probe.Release();
        await load;
    }

    [Fact]
    public async Task With_a_free_hour_the_guard_never_waits_for_the_loader_lock()
    {
        await using var s = await PrepareAsync(RealShow);
        var probe = new CommandProbe();
        s.Loader = new LogLoader(Hooked(probe), raiseIncident: s.Incidents.Add, scheduling: s.Svc);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H.AddSeconds(245));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(46), TimeSpan.FromMinutes(15));
        s.Store.Playlist.Snapshot().Should().Contain(e => e.LogHourUtc == Y);

        probe.HoldNext();
        var load = s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(47), TimeSpan.FromMinutes(15));
        await probe.Held.Task.WaitAsync(TimeSpan.FromSeconds(10));
        (await s.Loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, H.AddMinutes(47)).WaitAsync(TimeSpan.FromSeconds(2)))
            .Should().Be(LogLoader.RealignBusy, "verrou tenu : la garde repassera, elle n'attend pas depuis la boucle de la station");
        probe.Release();
        await load;
        (await s.Loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, H.AddMinutes(47))).Should().BeGreaterThanOrEqualTo(0, "verrou rendu : la garde passe");
    }

    [Fact]
    public async Task On_the_night_of_the_autumn_clock_change_the_resume_and_its_words_are_right()
    {
        // 25/10/2026 00:00 UTC = 02:00 heure d'ete ; l'heure suivante, 01:00 UTC, est 02:00 heure d'hiver.
        var h = new DateTime(2026, 10, 25, 0, 0, 0, DateTimeKind.Utc);
        var y = h.AddHours(1);
        await using var s = await PrepareAsync(RealShow, hour: h);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, h, TimeSpan.FromMinutes(5));
        using var sim = Air(s, h);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, y.AddMinutes(8));
        var resumeAt = y.AddSeconds(200);
        var rows = _st.Rows(y);
        var planned = PlannedAt(rows, resumeAt);
        (StartOfRow(sim, planned.Id)!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
        rows.TakeWhile(r => r.Id != planned.Id).Should().OnlyContain(r => r.State == 3 && r.Note!.StartsWith("non diffusé : heure libre de 02 h jusqu'à 02:03:20"));
        s.Incidents.Should().Contain(i => i.Message.StartsWith("Heure libre de 02 h jusqu'à 02:03:20 : l'heure de 02 h reprend à 02:03:20"));
        sim.SilentBlocks.Should().BeEmpty();
    }
}
