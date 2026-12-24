using FluentAssertions;
using Microsoft.EntityFrameworkCore;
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
/// Heure libre, suite (contrat 1.31, complement ADR-0011 du 2026-11-17), sur le vrai moteur en temps simule (<see cref="AirSimulation"/>), chargeur
/// toutes les 30 s et garde de recalage apres chaque changement de la playlist, comme la station :
/// <list type="bullet">
/// <item>une heure deja chargee (H-15 min) est marquee libre avant son top : l'emission passe en entier, son heure fixe interne ne la coupe plus, l'heure suivante
/// reprend a sa fin ; un redemarrage pendant le debordement reprend l'emission la ou elle en etait ;</item>
/// <item>les refus : heure qui part dans moins de 20 s, commencee, heure suivante chargee ; rien ne change ;</item>
/// <item>un evenement a heure fixe pendant l'heure libre (PlayNext, ecran pub « à heure fixe ») ne la coupe pas, avec une trace ; dans une heure ordinaire, il
/// coupe comme avant.</item>
/// </list>
/// </summary>
public sealed class FreeHourOnAirTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime P = T0.AddHours(-1), H = T0, Y = T0.AddHours(1);
    private static readonly TimeSpan RealShow = TimeSpan.FromSeconds(3555); // 59:15, fin a +63:20
    private const int InternalHardMs = 38_000; // heure fixe interne posee sur le titre d'ouverture (+00:38)

    public FreeHourOnAirTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    private sealed class Setup : IAsyncDisposable
    {
        public required SchedulingService Svc;
        public required DurableWriter Writer;
        public required PlaylistStore Store;
        public required LogLoader Loader;
        public required List<IncidentDto> Incidents;
        public ActionEngine? Actions;
        public ValueTask DisposeAsync()
        {
            Actions?.Dispose();
            return Writer.DisposeAsync();
        }
    }

    /// <summary>Heures P (ordinaire), H (l'heure du cas reel, importee, avec une heure fixe interne), Y et Z ; H libre au planning si <paramref name="freeAtPlanning"/>.</summary>
    private async Task<Setup> PrepareAsync(bool freeAtPlanning)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, P, H.AddHours(3), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, H, _st.ShowHourXml(RealShow, extraHardAtMs: InternalHardMs));
        if (freeAtPlanning) await svc.SetHourFreeAsync(_st.StationId, H, true, P, "test");
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var incidents = new List<IncidentDto>();
        return new Setup { Svc = svc, Writer = writer, Store = store, Loader = new LogLoader(_st.Db, raiseIncident: incidents.Add, scheduling: svc), Incidents = incidents };
    }

    /// <summary>Antenne simulee avec le bouche-trou de la station devant une heure fixe (titres synthetiques de 2 minutes).</summary>
    private static AirSimulation Air(Playlist playlist, DateTime start)
    {
        var sim = new AirSimulation(start, playlist: playlist);
        int n = 0;
        sim.Engine.GapFiller = (req, ct) =>
        {
            var items = new List<PlaylistEntry>();
            for (var covered = TimeSpan.Zero; covered < req.Gap + TimeSpan.FromSeconds(5); covered += TimeSpan.FromMinutes(2))
            {
                n++;
                items.Add(new PlaylistEntry { Title = $"Bouche-trou {n}", Artist = "", FilePath = $"sim:120000/bt{n}", DurationMs = 120_000, Cues = new CuePointsDto(0, 120_000, null, null, null, null, null, 0), FadeOutMs = 500 });
            }
            return Task.FromResult<GapFill?>(new GapFill(items, "musique de secours"));
        };
        return sim;
    }

    /// <summary>Chargeur toutes les 30 s, garde a chaque changement (AUTO, hors pause), evenements (s'il y en a) a chaque seconde, comme la station.</summary>
    private async Task RunAsync(AirSimulation sim, Setup s, DateTime until)
    {
        var nextLoad = sim.Now;
        int version = -1;
        for (var t = sim.Now; t < until;)
        {
            t = t.AddSeconds(1) > until ? until : t.AddSeconds(1);
            sim.RunUntil(t);
            if (s.Actions is { } actions) await actions.TickAsync();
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
                if (n > 0) version = s.Store.Playlist.Version;
            }
        }
    }

    private void Dump(AirSimulation sim, DateTime from, DateTime to)
    {
        foreach (var e in sim.Events.Where(e => e.AtUtc >= from && e.AtUtc < to && e.Kind != EntryEventKind.Ended))
            _out.WriteLine($"{e.AtUtc:HH:mm:ss.fff} {e.Kind,-8} {e.Entry.Title} ({e.Entry.Timing} {e.Entry.FixedTimeUtc:HH:mm:ss})");
        var silent = sim.SilentBlocks.Where(t => t >= from && t < to).ToList();
        _out.WriteLine($"blocs muets : {silent.Count}{(silent.Count == 0 ? "" : $" ({silent.First():HH:mm:ss.fff} -> {silent.Last():HH:mm:ss.fff})")}");
    }

    private static LogEntryRow PlannedAt(List<LogEntryRow> rows, DateTime at) => rows.Last(r => r.ScheduledAtUtc <= at);

    private DateTime? StartOfRow(AirSimulation sim, long rowId)
    {
        using var db = _st.Db();
        var pid = db.LogEntries.AsNoTracking().Where(r => r.Id == rowId).Select(r => r.PlaylistEntryId).First();
        return pid is { } id ? sim.StartOf(id) : null;
    }

    private bool IsFree(DateTime hour)
    {
        using var db = _st.Db();
        return db.LogHours.AsNoTracking().Where(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == hour).Select(h => h.IsFree).First();
    }

    /// <summary>L'antenne part a P (heure ordinaire), H est chargee vers H-15 min telle quelle, avec son top et son heure fixe interne.</summary>
    private async Task<AirSimulation> UntilHourLoadedAsync(Setup s)
    {
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, P, TimeSpan.FromMinutes(5));
        var sim = Air(s.Store.Playlist, P);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, H.AddMinutes(-12));
        var mine = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).ToList();
        mine.Should().NotBeEmpty("H est chargee vers H-15 min");
        mine.Should().Contain(e => e.Timing == EntryTiming.Hard && e.FixedTimeUtc == H.AddMilliseconds(InternalHardMs), "chargée ordinaire : son heure fixe interne est là");
        return sim;
    }

    [Fact]
    public async Task A_loaded_hour_marked_free_before_its_top_passes_whole_and_the_next_hour_resumes_at_its_end()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        using var sim = await UntilHourLoadedAsync(s);
        var done = await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => sim.Now, sim.Engine.EditContext, "test", "poste");
        done.Should().Be(new LogLoader.LoadedHourFree(true, null, 1), "l'heure fixe interne est retirée, le top reste");
        IsFree(H).Should().BeTrue();
        var mine = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).ToList();
        mine[0].Timing.Should().Be(EntryTiming.Hard, "l'heure libre part à son top");
        mine.Skip(1).Should().OnlyContain(e => e.Timing == EntryTiming.Normal);
        _st.Rows(H).Skip(1).Should().OnlyContain(r => r.Timing == (int)EntryTiming.Normal, "le log suit");

        await RunAsync(sim, s, Y.AddMinutes(10));
        Dump(sim, H.AddMinutes(-1), Y.AddMinutes(10));

        var top = mine[0];
        (sim.StartOf(top.Id)!.Value - H).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top de l'heure libre part à son heure");
        sim.Events.Where(e => e.Entry.LogHourUtc == H).Should().NotContain(e => e.Kind == EntryEventKind.Cut, "rien n'est coupé dans l'heure libre");
        var show = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        var end = sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind == EntryEventKind.Ended).AtUtc;
        var resumeAt = Y.AddSeconds(200);
        (end - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), "l'émission passe en entier jusqu'à +63:20");
        var rows = _st.Rows(Y);
        var planned = PlannedAt(rows, resumeAt);
        (StartOfRow(sim, planned.Id)!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'heure suivante reprend sur la ligne prévue à la fin");
        rows.TakeWhile(r => r.Id != planned.Id).Should().OnlyContain(r => r.State == 3, "top et lignes prévues avant la reprise ne passent pas");
        sim.SilentBlocks.Should().BeEmpty();
        using var db = _st.Db();
        var hour = await db.LogHours.AsNoTracking().SingleAsync(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == H);
        hour.EditedBy.Should().Be("test");
        SchedulingMapping.ConflictsFromJson(hour.ConflictsJson).Should().Contain(c => c.Message.StartsWith("Passée en heure libre une fois chargée"));
    }

    [Fact]
    public async Task A_restart_during_the_overrun_of_a_loaded_hour_marked_free_resumes_the_show_and_the_next_hour_at_its_end()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        long showId;
        DateTime stopAt;
        using (var sim = await UntilHourLoadedAsync(s))
        {
            (await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => sim.Now, sim.Engine.EditContext)).Ok.Should().BeTrue();
            await RunAsync(sim, s, Y.AddSeconds(30));
            showId = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle).Id;
            sim.Engine.Current!.Id.Should().Be(showId, "l'émission déborde sur l'heure suivante");
            stopAt = sim.Now;
            (await s.Writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        }

        // Redemarrage 40 s plus tard : nouveau magasin relu en base, nouveau chargeur (il ne sait rien de l'heure libre en memoire), reprise du moteur.
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var incidents = new List<IncidentDto>();
        var s2 = new Setup { Svc = s.Svc, Writer = writer, Store = store, Loader = new LogLoader(_st.Db, raiseIncident: incidents.Add, scheduling: s.Svc), Incidents = incidents };
        using var sim2 = Air(store.Playlist, stopAt.AddSeconds(40));
        sim2.Engine.ResumeAfterRestart(stopAt, TimeSpan.FromSeconds(1));
        await RunAsync(sim2, s2, Y.AddMinutes(10));
        Dump(sim2, stopAt, Y.AddMinutes(10));

        sim2.Events.First(e => e.Kind == EntryEventKind.Started).Entry.Id.Should().Be(showId, "l'émission reprend à sa position");
        sim2.Events.Should().NotContain(e => e.Entry.Id == showId && e.Kind == EntryEventKind.Cut);
        var resumeAt = Y.AddSeconds(200);
        var planned = PlannedAt(_st.Rows(Y), resumeAt);
        var started = StartOfRow(sim2, planned.Id);
        started.Should().NotBeNull();
        (started!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'heure suivante reprend à la fin de l'émission");
        sim2.SilentBlocks.Where(t => t > stopAt.AddSeconds(42)).Should().BeEmpty();
    }

    [Fact]
    public async Task Marking_a_loaded_hour_is_refused_within_20_seconds_of_its_top_once_started_or_when_the_next_hour_is_loaded_and_nothing_changes()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(-14), TimeSpan.FromMinutes(15));
        var before = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).Select(e => (e.Id, e.Timing, e.FixedTimeUtc)).ToList();
        before.Should().NotBeEmpty();
        int version;
        using (var db = _st.Db()) version = db.LogHours.AsNoTracking().Single(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == H).Version;

        var soon = await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddSeconds(-15));
        soon.Ok.Should().BeFalse();
        soon.Refusal.Should().Be("l'heure de 12 h part dans moins de 20 secondes : elle ne peut plus être marquée heure libre.");

        using (var db = _st.Db()) await db.LogHours.Where(h => h.LogListId == 0 && h.HourStartUtc == Y).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        var next = await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddMinutes(-5));
        next.Ok.Should().BeFalse();
        next.Refusal.Should().StartWith("l'heure qui suit celle de 12 h est déjà chargée");
        using (var db = _st.Db()) await db.LogHours.Where(h => h.LogListId == 0 && h.HourStartUtc == Y).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 0));

        s.Store.Playlist.Mutate(list => list.First(e => e.LogHourUtc == H).Status = EntryStatus.Playing);
        var started = await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddSeconds(5));
        started.Refusal.Should().Be("l'heure de 12 h a déjà commencé à l'antenne : elle ne peut plus être marquée heure libre.");
        s.Store.Playlist.Mutate(list => list.First(e => e.LogHourUtc == H).Status = EntryStatus.Queued);

        // Une ligne de l'heure engagee par le moteur (armee pour l'enchainement) : refus aussi.
        long firstId = before[0].Id;
        var committed = await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddMinutes(-5),
            () => new PlaylistEditContext(H.AddMinutes(-5), TimeSpan.FromMinutes(5), true, true, id => id == firstId));
        committed.Refusal.Should().Be("l'heure de 12 h part déjà à l'antenne : elle ne peut plus être marquée heure libre.");

        IsFree(H).Should().BeFalse("aucun refus n'écrit la marque");
        s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).Select(e => (e.Id, e.Timing, e.FixedTimeUtc)).Should().Equal(before, "la playlist n'a pas bougé");
        using (var db = _st.Db()) db.LogHours.AsNoTracking().Single(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == H).Version.Should().Be(version);

        // Puis marquee, et rendue ordinaire avant son top : la marque suit, les heures retirees ne reviennent pas (comme une heure planifiee).
        (await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddMinutes(-5))).Should().Be(new LogLoader.LoadedHourFree(true, null, 1));
        (await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddMinutes(-5))).Should().Be(new LogLoader.LoadedHourFree(true), "déjà libre : rien n'est écrit");
        (await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, false, () => H.AddMinutes(-4))).Should().Be(new LogLoader.LoadedHourFree(true));
        IsFree(H).Should().BeFalse();
        s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).Skip(1).Should().OnlyContain(e => e.Timing == EntryTiming.Normal);
    }

    [Fact]
    public async Task The_next_hour_marked_free_during_the_overrun_passes_whole_right_after_the_show()
    {
        // H libre au planning ; Y chargee calee a H:45 (top et lignes d'avant la reprise sautes) ; pendant le debordement, l'operateur passe Y en heure libre
        // elle aussi : elle passe en entier, a la suite de l'emission, depuis sa premiere ligne (comme deux heures libres de suite).
        await using var s = await PrepareAsync(freeAtPlanning: true);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        using var sim = Air(s.Store.Playlist, H);
        sim.Engine.PlayNext();
        await RunAsync(sim, s, Y.AddSeconds(30));
        _st.Rows(Y).Should().Contain(r => r.State == 3, "Y calée à H:45");
        var done = await s.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, Y, true, () => sim.Now, sim.Engine.EditContext);
        done.Ok.Should().BeTrue(done.Refusal);
        await RunAsync(sim, s, Y.AddMinutes(10));
        Dump(sim, Y, Y.AddMinutes(10));

        var rows = _st.Rows(Y);
        rows.Should().OnlyContain(r => r.State == 1, "plus rien de Y n'est sauté : elle passe en entier");
        (StartOfRow(sim, rows[0].Id)!.Value - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "sa première ligne part à la fin de l'émission");
        sim.Events.Where(e => e.AtUtc > H.AddSeconds(1)).Should().NotContain(e => e.Kind == EntryEventKind.Cut);
        sim.SilentBlocks.Should().BeEmpty();
    }

    // ------------------------------------------------------------------ marquage a moitie applique (relecture du 2026-11-17)

    /// <summary>Contextes dont l'ecriture echoue tant que <see cref="Fail"/> est vrai.</summary>
    private sealed class FailingWrites : Microsoft.EntityFrameworkCore.Diagnostics.SaveChangesInterceptor
    {
        public bool Fail;
        public override ValueTask<Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int>> SavingChangesAsync(Microsoft.EntityFrameworkCore.Diagnostics.DbContextEventData eventData,
            Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int> result, CancellationToken cancellationToken = default)
            => Fail && eventData.Context?.ChangeTracker.HasChanges() == true ? throw new InvalidOperationException("écriture refusée (test)") : ValueTask.FromResult(result);
    }

    private Func<RadioDbContext> Hooked(Microsoft.EntityFrameworkCore.Diagnostics.IInterceptor hook)
    {
        var options = new DbContextOptionsBuilder<RadioDbContext>(_st.Options).AddInterceptors(hook).Options;
        return () => new RadioDbContext(options);
    }

    /// <summary>Lignes de H a venir dans la playlist qui gardent une heure imposee, hors son top.</summary>
    private List<PlaylistEntry> InternalTimes(Setup s)
        => s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H && e.IsPending && e.Timing != EntryTiming.Normal && e.FixedTimeUtc != H).ToList();

    /// <summary>
    /// Redemarrage entre l'ecriture de la base et celle, differee, de la playlist : la base dit « libre », la playlist garde l'heure fixe interne, le chargeur
    /// repart sans memoire. La garde de recalage repare (<paramref name="retry"/> faux), ou un nouvel essai du geste (vrai) : il ne repond plus « déjà libre »
    /// sans rien faire. L'emission passe en entier, rien n'est coupe.
    /// </summary>
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_half_applied_mark_after_a_restart_is_repaired_and_nothing_cuts_the_free_hour(bool retry)
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        using var sim = await UntilHourLoadedAsync(s);
        using (var db = _st.Db()) await db.LogHours.Where(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == H).ExecuteUpdateAsync(u => u.SetProperty(h => h.IsFree, true));
        InternalTimes(s).Should().ContainSingle("la playlist n'a pas suivi");
        var incidents = new List<IncidentDto>();
        var s2 = new Setup { Svc = s.Svc, Writer = s.Writer, Store = s.Store, Loader = new LogLoader(_st.Db, raiseIncident: incidents.Add, scheduling: s.Svc), Incidents = incidents };
        if (retry)
        {
            var again = await s2.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => sim.Now, sim.Engine.EditContext);
            again.Should().Be(new LogLoader.LoadedHourFree(true, null, 1), "déjà libre en base : le retrait est appliqué quand même");
            InternalTimes(s).Should().BeEmpty();
            (await s2.Loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => sim.Now, sim.Engine.EditContext)).Should().Be(new LogLoader.LoadedHourFree(true), "idempotent");
        }
        await RunAsync(sim, s2, Y.AddMinutes(10));
        Dump(sim, H, Y.AddMinutes(10));

        InternalTimes(s).Should().BeEmpty();
        sim.Events.Where(e => e.AtUtc > H.AddSeconds(1) && e.Entry.LogHourUtc == H).Should().NotContain(e => e.Kind == EntryEventKind.Cut, "l'heure fixe interne ne coupe pas le titre");
        var show = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        (sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind == EntryEventKind.Ended).AtUtc - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1));
        var planned = PlannedAt(_st.Rows(Y), Y.AddSeconds(200));
        (StartOfRow(sim, planned.Id)!.Value - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task A_failed_restore_leaves_the_base_free_and_a_new_attempt_applies_the_rule_to_the_playlist()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(-14), TimeSpan.FromMinutes(15));
        var writes = new FailingWrites();
        var loader = new LogLoader(Hooked(writes), scheduling: s.Svc);
        long first = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == H).Id;
        int calls = 0;
        // Premier appel (jugement) : rien d'engage ; second (au remplacement, apres l'ecriture de la base) : la premiere ligne vient d'etre engagee, et la
        // base tombe : la remise en etat echoue.
        PlaylistEditContext Ctx()
        {
            calls++;
            if (calls >= 2) writes.Fail = true;
            return new PlaylistEditContext(H.AddMinutes(-5), null, false, false, id => calls >= 2 && id == first);
        }
        var refused = await loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddMinutes(-5), Ctx);
        refused.Ok.Should().BeFalse();
        refused.Refusal.Should().StartWith("l'antenne a avancé pendant le geste");
        IsFree(H).Should().BeTrue("la remise en état de la base a échoué : la base dit « libre »");
        InternalTimes(s).Should().ContainSingle("la playlist n'a pas suivi");

        writes.Fail = false;
        var again = await loader.SetLoadedHourFreeAsync(_st.StationId, s.Store, H, true, () => H.AddMinutes(-4));
        again.Should().Be(new LogLoader.LoadedHourFree(true, null, 1));
        InternalTimes(s).Should().BeEmpty("le nouvel essai applique la règle à la playlist");
        s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == H).Timing.Should().Be(EntryTiming.Hard, "son top reste");
    }

    /// <summary>Lecture de <c>KnownFreeAsync</c> hors verrou : pendant qu'elle lit une valeur perimee (« ordinaire »), un marquage pose « libre » en memoire.</summary>
    private sealed class MarkDuringRead : Microsoft.EntityFrameworkCore.Diagnostics.DbCommandInterceptor
    {
        public Action? OnRead;
        public override ValueTask<System.Data.Common.DbDataReader> ReaderExecutedAsync(System.Data.Common.DbCommand command, Microsoft.EntityFrameworkCore.Diagnostics.CommandExecutedEventData eventData,
            System.Data.Common.DbDataReader result, CancellationToken cancellationToken = default)
        {
            if (command.CommandText.Contains("IsFree", StringComparison.Ordinal) && Interlocked.Exchange(ref OnRead, null) is { } act) act();
            return ValueTask.FromResult(result);
        }
    }

    [Fact]
    public async Task A_stale_read_of_the_guard_never_erases_a_mark_set_meanwhile()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(-14), TimeSpan.FromMinutes(15));
        var probe = new MarkDuringRead();
        var loader = new LogLoader(Hooked(probe), scheduling: s.Svc);
        var known = (System.Collections.Concurrent.ConcurrentDictionary<(int Station, DateTime Hour), bool>)typeof(LogLoader)
            .GetField("_freeKnown", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance)!.GetValue(loader)!;
        probe.OnRead = () => known[(_st.StationId, H)] = true; // le marquage passe pendant la lecture
        await loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, H.AddMinutes(-10));
        probe.OnRead.Should().BeNull("la lecture a bien eu lieu");
        known[(_st.StationId, H)].Should().BeTrue("la valeur lue avant le marquage ne l'efface pas");
    }

    /// <summary>
    /// Relecture, passe 2 : la reparation reconnait le top comme le chargement et le marquage, par la position 0 du log, quelle que soit son heure ou sa place.
    /// Une heure libre marquee au planning, avec un top souple, un top a :00:05 ou une ligne deplacee devant son top : la garde ne change rien.
    /// </summary>
    [Theory]
    [InlineData("souple")]
    [InlineData("05")]
    [InlineData("deplacee")]
    public async Task The_guard_never_touches_the_top_of_a_free_hour_marked_at_planning(string kind)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, P, H.AddHours(3), new GenerationOptions(Seed: 3));
        string xml = _st.ShowHourXml(RealShow);
        int top = xml.IndexOf("timing=\"Hard\"", StringComparison.Ordinal);
        xml = kind switch
        {
            "souple" => xml[..top] + "timing=\"Soft\"" + xml[(top + "timing=\"Hard\"".Length)..],
            "05" => xml.Replace("offsetMs=\"0\"", "offsetMs=\"5000\"", StringComparison.Ordinal),
            _ => xml,
        };
        await svc.ImportHourAsync(_st.StationId, H, xml);
        await svc.SetHourFreeAsync(_st.StationId, H, true, P, "test");
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(_st.Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H.AddMinutes(-14), TimeSpan.FromMinutes(15));
        if (kind == "deplacee")
            store.Playlist.Mutate(list =>
            {
                int a = list.FindIndex(e => e.LogHourUtc == H);
                (list[a], list[a + 1]) = (list[a + 1], list[a]); // la promo passe devant le top
            });
        var before = store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).Select(e => (e.Id, e.Timing, e.FixedTimeUtc)).ToList();
        before.Should().Contain(e => e.Timing != EntryTiming.Normal, "le top de l'heure libre garde son heure");

        (await loader.RealignAfterFreeHoursAsync(_st.StationId, store, H.AddMinutes(-10))).Should().Be(0, "rien à réparer");
        (await loader.RealignAfterFreeHoursAsync(_st.StationId, store, H.AddMinutes(-5))).Should().Be(0);
        store.Playlist.Snapshot().Where(e => e.LogHourUtc == H).Select(e => (e.Id, e.Timing, e.FixedTimeUtc)).Should().Equal(before, "la garde ne change rien");
    }

    private sealed class CountCommands : Microsoft.EntityFrameworkCore.Diagnostics.DbCommandInterceptor
    {
        public int Reads;
        public override ValueTask<Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<System.Data.Common.DbDataReader>> ReaderExecutingAsync(System.Data.Common.DbCommand command,
            Microsoft.EntityFrameworkCore.Diagnostics.CommandEventData eventData, Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<System.Data.Common.DbDataReader> result, CancellationToken cancellationToken = default)
        {
            Interlocked.Increment(ref Reads);
            return ValueTask.FromResult(result);
        }
    }

    [Fact]
    public async Task After_a_restart_the_free_hours_already_loaded_are_known_from_the_start_without_a_read_at_event_time()
    {
        await using var s = await PrepareAsync(freeAtPlanning: true);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H.AddSeconds(245));
        var probe = new CountCommands();
        var restarted = new LogLoader(Hooked(probe), scheduling: s.Svc); // redemarrage : memoire vide
        await restarted.WarmFreeHoursAsync(_st.StationId, s.Store);
        probe.Reads.Should().Be(1, "une lecture au démarrage");
        (await restarted.FreeHourOnAirAsync(_st.StationId, s.Store)).Should().Be(H);
        probe.Reads.Should().Be(1, "aucune lecture au moment d'un événement");
    }

    [Fact]
    public async Task The_free_hour_on_air_is_its_playing_line_or_a_line_inserted_after_it_never_a_gap_filler()
    {
        await using var s = await PrepareAsync(freeAtPlanning: true);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        (await s.Loader.FreeHourOnAirAsync(_st.StationId, s.Store)).Should().BeNull("rien à l'antenne");
        FreeHourStation.ShowOnAir(s.Store.Playlist, H, H.AddSeconds(245));
        (await s.Loader.FreeHourOnAirAsync(_st.StationId, s.Store)).Should().Be(H, "l'émission de l'heure libre joue");

        void AfterTheShow(EntryOrigin origin) => s.Store.Playlist.Mutate(list =>
        {
            list.RemoveAll(e => e.Id >= 9000);
            var show = list.Single(e => e.Title == FreeHourStation.ShowTitle);
            show.Status = EntryStatus.Played;
            list.Insert(list.IndexOf(show) + 1, new PlaylistEntry
            {
                Id = 9000 + (int)origin,
                Title = "Après l'émission",
                Artist = "",
                FilePath = "sim:30000/x",
                DurationMs = 30_000,
                Status = EntryStatus.Playing,
                StartedAtUtc = Y.AddSeconds(200),
                AirAnchorUtc = Y.AddSeconds(200),
                Origin = origin
            });
        });
        AfterTheShow(EntryOrigin.Other);
        (await s.Loader.FreeHourOnAirAsync(_st.StationId, s.Store)).Should().Be(H, "un écran inséré à la suite de l'heure libre la prolonge");
        AfterTheShow(EntryOrigin.Filler);
        (await s.Loader.FreeHourOnAirAsync(_st.StationId, s.Store)).Should().BeNull("un bouche-trou : l'heure libre a fini, il comble le trou devant une heure fixe");
    }

    [Fact]
    public async Task A_planned_hour_already_loaded_is_refused_by_the_scheduling_service_with_a_dedicated_exception()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H.AddMinutes(-14), TimeSpan.FromMinutes(15));
        var act = () => s.Svc.SetHourFreeAsync(_st.StationId, H, true, H.AddMinutes(-10));
        (await act.Should().ThrowAsync<LoadedHourFreeException>()).Which.Message.Should().Contain("déjà chargée dans la playlist d'antenne");
    }

    // ------------------------------------------------------------------ evenements a heure fixe

    /// <summary>Hote d'actions du rejeu : insertion dans la playlist comme <see cref="ServerActionHost"/> (ecran pour l'heure de l'evenement, position, timing), PlayNext au moteur.</summary>
    private sealed class SimHost : IActionHost
    {
        private readonly FreeHourStation _st;
        private readonly Playlist _playlist;
        private readonly AirSimulation _sim;

        public SimHost(FreeHourStation st, Playlist playlist, AirSimulation sim) { _st = st; _playlist = playlist; _sim = sim; }

        private int TopIndex() => _playlist.With(list => { int i = list.FindIndex(e => e.IsPending); return i < 0 ? list.Count : i; });

        public Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
        {
            _playlist.Insert(TopIndex(), new PlaylistEntry
            {
                Title = "Jingle d'événement",
                Artist = "",
                FilePath = "sim:8000/jev",
                DurationMs = 8000,
                Cues = new CuePointsDto(0, 8000, null, null, null, null, null, 0),
                Timing = timing,
                FixedTimeUtc = fixedTimeUtc,
                Note = "action"
            });
            return Task.CompletedTask;
        }

        public Task<int> InsertFromSourceAsync(int? categoryId, int? virtualFolderId, int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct) => Task.FromResult(0);

        public async Task<int> InsertListAsync(string list, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, DateTime nominalUtc, CancellationToken ct)
        {
            using var db = _st.Db();
            var logList = await db.LogLists.AsNoTracking().FirstAsync(l => l.Code == list, ct);
            var hour = await db.LogHours.Include(h => h.Entries).FirstAsync(h => h.LogListId == logList.Id && h.HourStartUtc == GridResolver.FloorHour(nominalUtc), ct);
            var entries = hour.Entries.OrderBy(e => e.Position).Select(SchedulingMapping.ToPlaylistEntry).ToList();
            for (int i = 0; i < entries.Count; i++)
            {
                entries[i].Note = logList.Code; entries[i].Screen = logList.Name;
                entries[i].Timing = i == 0 ? timing : EntryTiming.Normal; entries[i].FixedTimeUtc = i == 0 ? fixedTimeUtc : null;
            }
            hour.State = 1;
            await db.SaveChangesAsync(ct);
            int at = TopIndex();
            foreach (var e in entries) _playlist.Insert(at++, e);
            return entries.Count;
        }

        public void PlayNext() => _sim.Engine.PlayNext();
        public void Fade(TimeSpan? fade) => _sim.Engine.FadeCurrent(fade);
        public void Stop(bool fade) => _sim.Engine.FadeCurrent(TimeSpan.FromSeconds(1));
        public void SkipNext() => _sim.Engine.SkipNext();
        public void Resume() => _sim.Engine.ResumeAtCurrentTime();
        public void SetMode(PlayoutMode mode) => _sim.Engine.Mode = mode;
        public void TriggerCart(string? page, int index) { }
        public void StopCarts(bool fade) { }
        public void Log(string level, string message) { }
    }

    /// <summary>Ecran pub « PUB50 » de quatre spots pour l'heure H (liste separee, insere par son evenement).</summary>
    private async Task AddScreenAsync()
    {
        using var db = _st.Db();
        var list = new LogList { StationId = _st.StationId, Code = "PUB50", Name = "Écran pub H50", InsertOffsetMin = 50 };
        db.LogLists.Add(list);
        await db.SaveChangesAsync();
        var spots = await db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Ad).OrderBy(m => m.Id).ToListAsync();
        var screen = new LogHourRow { StationId = _st.StationId, LogListId = list.Id, HourStartUtc = H, ClockName = "Pub", State = 0, PlannedMs = spots.Count * 30_000 };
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

    private static DateTime Local(DateTime utc) => TimeZoneInfo.ConvertTimeFromUtc(utc, Paris);

    /// <summary>
    /// Trois evenements tires a leur heure : PlayNext a H:30 (au milieu de l'emission), l'ecran PUB50 « à heure fixe » a H:50, un jingle a heure fixe a Y:01
    /// (pendant le debordement). Le moteur d'actions est le vrai, l'hote est celui du rejeu, derriere la garde des evenements quand <paramref name="guarded"/>.
    /// </summary>
    private async Task<AirSimulation> WithEventsAsync(Setup s, bool guarded)
    {
        await AddScreenAsync();
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, H, TimeSpan.FromMinutes(5));
        var sim = Air(s.Store.Playlist, H);
        IActionHost host = new SimHost(_st, s.Store.Playlist, sim);
        if (guarded) host = new FreeHourEventHost(host, ct => s.Loader.FreeHourOnAirAsync(_st.StationId, s.Store, ct), s.Incidents.Add, Paris, () => sim.Now);
        var actions = new ActionEngine(host, sim.Clock, Paris, new ActionEngineOptions(Poll: TimeSpan.FromHours(1)));
        if (guarded) actions.EventFired += FreeHourEventHost.EnterEvent;
        actions.SetEvents(new[]
        {
            new ScheduledEvent { Id = 1, Name = "Coupure de :30", Schedule = EventSchedule.Once(Local(H.AddMinutes(30))), Actions = ActionList.ParseText("Fade seconds=1") },
            new ScheduledEvent { Id = 2, Name = "Écran PUB50", Schedule = EventSchedule.Once(Local(H.AddMinutes(50)), leadSeconds: 60), Actions = ActionList.ParseText("InsertList list=PUB50 position=Top timing=Hard") },
            new ScheduledEvent { Id = 3, Name = "Jingle de :01", Schedule = EventSchedule.Once(Local(Y.AddMinutes(1)), leadSeconds: 60), Actions = ActionList.ParseText("InsertMedia file=sim:8000/jev position=Top timing=Hard") },
        });
        s.Actions = actions;
        sim.Engine.PlayNext();
        return sim;
    }

    [Fact]
    public async Task Events_at_a_fixed_time_never_cut_a_free_hour_they_are_shifted_or_skipped_with_a_trace()
    {
        await using var s = await PrepareAsync(freeAtPlanning: true);
        using var sim = await WithEventsAsync(s, guarded: true);
        await RunAsync(sim, s, Y.AddMinutes(10));
        Dump(sim, H, Y.AddMinutes(10));
        foreach (var i in s.Incidents) _out.WriteLine($"incident : {i.Message}");

        var show = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind is EntryEventKind.Ended or EntryEventKind.Cut).Kind.Should().Be(EntryEventKind.Ended, "jamais coupée");
        var showEnd = sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind == EntryEventKind.Ended).AtUtc;
        (showEnd - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), "l'émission passe en entier, le fondu de :30 sauté");
        var spots = sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.Screen == "Écran pub H50").Select(e => e.AtUtc).ToList();
        spots.Should().HaveCount(4, "l'écran de :50 passe en entier");
        (spots[0] - showEnd).Duration().Should().BeLessThan(TimeSpan.FromSeconds(10), "décalé après la ligne à l'antenne : après l'émission (et le jingle de :01, inséré devant lui)");
        sim.Events.Should().Contain(e => e.Kind == EntryEventKind.Started && e.Entry.Title == "Jingle d'événement", "le jingle de :01 passe, sans heure fixe");
        sim.Events.Where(e => e.AtUtc > H.AddSeconds(1) && e.AtUtc < spots[0]).Should().NotContain(e => e.Kind == EntryEventKind.Cut, "rien n'est coupé depuis le top de l'heure libre");
        sim.SilentBlocks.Should().BeEmpty();
        s.Incidents.Should().Contain(i => i.Message == "Événement « Coupure de :30 » de 12:30 pendant l'heure libre de 12 h : « Fade » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.");
        s.Incidents.Should().Contain(i => i.Message.StartsWith("Événement « Écran PUB50 » de 12:50 pendant l'heure libre de 12 h : l'écran « PUB50 » passe sans heure fixe"));
        s.Incidents.Should().Contain(i => i.Message.StartsWith("Événement « Jingle de :01 » de 13:01 pendant l'heure libre de 12 h : l'élément inséré passe sans heure fixe"));
        // L'heure suivante reprend apres l'ecran et le jingle : la garde les compte dans la fin de l'heure libre.
        var resumeAt = showEnd + TimeSpan.FromSeconds(4 * 30 + 8);
        var planned = PlannedAt(_st.Rows(Y), resumeAt);
        (StartOfRow(sim, planned.Id)!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1));
    }

    [Fact]
    public async Task Events_at_a_fixed_time_still_cut_an_ordinary_hour_as_before()
    {
        await using var s = await PrepareAsync(freeAtPlanning: false);
        using var sim = await WithEventsAsync(s, guarded: true);
        await RunAsync(sim, s, H.AddMinutes(52));
        Dump(sim, H.AddMinutes(29), H.AddMinutes(52));

        var show = s.Store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        var stop = sim.Events.Single(e => e.Entry.Id == show.Id && e.Kind is EntryEventKind.Ended or EntryEventKind.Cut);
        (stop.AtUtc - H.AddMinutes(30)).Duration().Should().BeLessThan(TimeSpan.FromSeconds(3), "le fondu de :30 coupe l'heure ordinaire, comme avant");
        var spot = sim.Events.First(e => e.Kind == EntryEventKind.Started && e.Entry.Screen == "Écran pub H50");
        (spot.AtUtc - H.AddMinutes(50)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'écran à heure fixe part à son heure");
        s.Incidents.Should().NotContain(i => i.Message.Contains("pendant l'heure libre"));
    }
}
