using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.Secours;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Heure libre et flux de secours (complement ADR-0011 du 2026-11-17) : le serveur tombe pendant une heure libre, le secours prend la main avec ce
/// qu'il lit en base (<see cref="SecoursReader"/> : playlist en cours, heures du log pas encore chargees) et sa playlist (<see cref="SecoursPlaylist"/>), sur le
/// vrai moteur en temps simule, repris comme le secours le fait (<see cref="AutomationEngine.ResumeAfterRestart"/>, suite continuee, sans bouche-trou). Rien ne
/// coupe l'heure libre au top : l'heure suivante reprend a sa fin, sur la ligne prevue a cet instant, qu'elle ait ete chargee par le serveur ou non. Une station
/// sans heure libre joue exactement comme avant (le top coupe).
/// </summary>
public sealed class FreeHourSecoursTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime P = T0.AddHours(-1), H = T0, Y = T0.AddHours(1);
    private static readonly TimeSpan RealShow = TimeSpan.FromSeconds(3555); // 59:15, fin a +63:20

    public FreeHourSecoursTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    private sealed record Server(SchedulingService Svc, DurableWriter Writer, PlaylistStore Store, LogLoader Loader) : IAsyncDisposable
    {
        public ValueTask DisposeAsync() => Writer.DisposeAsync();
    }

    private async Task<Server> PrepareAsync(bool free)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, P, H.AddHours(4), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, H, _st.ShowHourXml(RealShow));
        if (free) await svc.SetHourFreeAsync(_st.StationId, H, true, P.AddHours(-1), "test");
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        return new Server(svc, writer, store, new LogLoader(_st.Db, scheduling: svc));
    }

    /// <summary>Le serveur tient l'antenne depuis <paramref name="from"/> (chargeur et garde comme la station), puis tombe a <paramref name="until"/> : playlist ecrite en base.</summary>
    private async Task ServerUntilAsync(Server s, DateTime from, DateTime until)
    {
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, from, TimeSpan.FromMinutes(5));
        using var sim = new AirSimulation(from, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        var nextLoad = sim.Now;
        int version = -1;
        for (var t = sim.Now; t < until;)
        {
            t = t.AddSeconds(1) > until ? until : t.AddSeconds(1);
            sim.RunUntil(t);
            if (sim.Now >= nextLoad) { nextLoad = sim.Now.AddSeconds(30); await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15)); version = -1; }
            if (s.Store.Playlist.Version != version) { version = s.Store.Playlist.Version; await s.Loader.RealignAfterFreeHoursAsync(_st.StationId, s.Store, sim.Now); version = s.Store.Playlist.Version; }
        }
        (await s.Writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
    }

    /// <summary>Le secours prend la main a <paramref name="at"/> et tient l'antenne jusqu'a <paramref name="until"/> ; il relit les heures du log toutes les 30 s, comme en vrai.</summary>
    private async Task<AirSimulation> SecoursAsync(DateTime at, DateTime until)
    {
        var reader = new SecoursReader(_st.Db);
        var info = new SecoursStationInfo(_st.StationId, "RADIO", "Ma radio", Paris);
        var live = await reader.ReadLiveAsync(_st.StationId, at);
        var plan = await reader.ReadPlanAsync(info, at, 3);
        var lines = new SecoursPlaylist();
        lines.Start(live, plan, at);
        var sim = new AirSimulation(at, playlist: lines.Playlist);
        sim.Engine.ResumeAfterRestart(lastAliveUtc: null, fadeIn: TimeSpan.FromMilliseconds(300), scheduleContinued: true);
        var nextPlan = at.AddSeconds(30);
        for (var t = sim.Now; t < until;)
        {
            t = t.AddSeconds(1) > until ? until : t.AddSeconds(1);
            sim.RunUntil(t);
            if (sim.Now < nextPlan) continue;
            nextPlan = sim.Now.AddSeconds(30);
            lines.AddHours((await reader.ReadPlanAsync(info, sim.Now, 3)).Hours, sim.Now);
        }
        foreach (var e in sim.Events.Where(e => e.Kind != EntryEventKind.Ended))
            _out.WriteLine($"{e.AtUtc:HH:mm:ss.fff} {e.Kind,-8} {e.Entry.Title} ({e.Entry.Timing} {e.Entry.FixedTimeUtc:HH:mm:ss})");
        var silent = sim.SilentBlocks.ToList();
        _out.WriteLine($"blocs muets : {silent.Count}{(silent.Count == 0 ? "" : $" ({silent.First():HH:mm:ss.fff} -> {silent.Last():HH:mm:ss.fff})")}");
        return sim;
    }

    private static DateTime? Started(AirSimulation sim, Radio.Server.Data.LogEntryRow row, DateTime hour)
        => sim.Events.FirstOrDefault(e => e.Kind == EntryEventKind.Started && e.Entry.Title == row.Title && e.Entry.LogHourUtc == hour)?.AtUtc;

    /// <summary>L'emission n'est jamais coupee, l'heure Y reprend a +63:20 sur la ligne prevue a cet instant, son top ne passe pas, aucun silence.</summary>
    private void ShowPassesWholeAndTheNextHourResumesAtItsEnd(AirSimulation sim)
    {
        sim.Events.Where(e => e.Entry.Title == FreeHourStation.ShowTitle).Should().NotContain(e => e.Kind == EntryEventKind.Cut, "rien ne coupe l'heure libre au top");
        var end = sim.Events.Single(e => e.Entry.Title == FreeHourStation.ShowTitle && e.Kind == EntryEventKind.Ended).AtUtc;
        var resumeAt = Y.AddSeconds(200);
        (end - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), "l'émission passe en entier");
        var rows = _st.Rows(Y);
        var planned = rows.Last(r => r.ScheduledAtUtc <= resumeAt);
        var at = Started(sim, planned, Y);
        at.Should().NotBeNull($"la ligne prévue à la fin (« {planned.Title} ») passe");
        (at!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
        sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.LogHourUtc == Y && e.AtUtc < resumeAt.AddSeconds(-1)).Should().BeEmpty("ni le top ni rien de prévu avant la reprise ne passe");
        sim.SilentBlocks.Should().BeEmpty("jamais de silence : la ligne de reprise enchaîne au segue de l'émission");
    }

    [Fact]
    public async Task The_secours_taking_over_during_a_free_hour_before_the_next_hour_is_loaded_never_cuts_it_at_the_top()
    {
        await using var s0 = await PrepareAsync(free: true);
        await ServerUntilAsync(s0, H, H.AddMinutes(30));
        _st.HourState(Y).Should().Be(0, "l'heure suivante n'est pas encore chargée : le secours la prend dans le log");
        using var sim = await SecoursAsync(H.AddMinutes(30), Y.AddMinutes(10));
        ShowPassesWholeAndTheNextHourResumesAtItsEnd(sim);
    }

    [Fact]
    public async Task The_secours_taking_over_after_the_next_hour_was_aligned_by_the_server_plays_the_same_chronology()
    {
        await using var s0 = await PrepareAsync(free: true);
        await ServerUntilAsync(s0, H, H.AddMinutes(50));
        _st.HourState(Y).Should().Be(1, "chargée calée par le serveur à H:45");
        using var sim = await SecoursAsync(H.AddMinutes(50), Y.AddMinutes(10));
        ShowPassesWholeAndTheNextHourResumesAtItsEnd(sim);
    }

    [Fact]
    public async Task The_secours_taking_over_before_the_free_hour_is_loaded_plays_it_from_its_top_and_resumes_the_next_hour_at_its_end()
    {
        await using var s0 = await PrepareAsync(free: true);
        await ServerUntilAsync(s0, P, P.AddMinutes(40));
        _st.HourState(H).Should().Be(0, "l'heure libre n'est pas encore chargée");
        using var sim = await SecoursAsync(P.AddMinutes(40), Y.AddMinutes(10));
        var top = sim.Events.First(e => e.Kind == EntryEventKind.Started && e.Entry.LogHourUtc == H);
        (top.AtUtc - H).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "l'heure libre part à son top");
        sim.Events.Where(e => e.Entry.LogHourUtc == H).Should().NotContain(e => e.Kind == EntryEventKind.Cut);
        // Le trou avant le top de l'heure libre (pas de bouche-trou sur le secours) n'est pas l'objet du test : silence verifie apres le top.
        sim.SilentBlocks.Where(t => t >= H).Should().BeEmpty();
        var end = sim.Events.Single(e => e.Entry.Title == FreeHourStation.ShowTitle && e.Kind == EntryEventKind.Ended).AtUtc;
        (end - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1));
        var planned = _st.Rows(Y).Last(r => r.ScheduledAtUtc <= Y.AddSeconds(200));
        (Started(sim, planned, Y)!.Value - Y.AddSeconds(200)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
    }

    [Fact]
    public async Task The_server_coming_back_during_the_overrun_after_the_secours_resumes_the_show_and_the_next_hour_at_its_end()
    {
        // Le serveur tombe a H:30 (heure suivante pas encore chargee), le secours tient l'antenne jusqu'a Y+1 min, pendant le debordement, puis le serveur revient :
        // il reprend la ou le secours en est (suite continuee), charge l'heure suivante calee sur la fin de l'emission ; rien ne coupe, aucun top.
        await using var s0 = await PrepareAsync(free: true);
        await ServerUntilAsync(s0, H, H.AddMinutes(30));
        using (var secours = await SecoursAsync(H.AddMinutes(30), Y.AddMinutes(1)))
            secours.Events.Should().NotContain(e => e.Entry.Title == FreeHourStation.ShowTitle && e.Kind == EntryEventKind.Cut);

        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(_st.Db, scheduling: s0.Svc);
        using var sim = new AirSimulation(Y.AddMinutes(1), playlist: store.Playlist);
        sim.Engine.ResumeAfterRestart(H.AddMinutes(30), TimeSpan.FromSeconds(1), scheduleContinued: true);
        var nextLoad = sim.Now;
        int version = -1;
        for (var t = sim.Now; t < Y.AddMinutes(10);)
        {
            t = t.AddSeconds(1);
            if (sim.Now >= nextLoad) { nextLoad = sim.Now.AddSeconds(30); await loader.LoadDueHoursAsync(_st.StationId, store, sim.Now, TimeSpan.FromMinutes(15)); version = -1; }
            sim.RunUntil(t);
            if (store.Playlist.Version != version) { version = store.Playlist.Version; await loader.RealignAfterFreeHoursAsync(_st.StationId, store, sim.Now); version = store.Playlist.Version; }
        }
        foreach (var e in sim.Events.Where(e => e.Kind != EntryEventKind.Ended)) _out.WriteLine($"{e.AtUtc:HH:mm:ss.fff} {e.Kind,-8} {e.Entry.Title}");

        sim.Events.First(e => e.Kind == EntryEventKind.Started).Entry.Title.Should().Be(FreeHourStation.ShowTitle, "l'émission reprend là où le secours l'a menée");
        sim.Events.Where(e => e.Entry.Title == FreeHourStation.ShowTitle).Should().NotContain(e => e.Kind == EntryEventKind.Cut);
        var resumeAt = Y.AddSeconds(200);
        var planned = _st.Rows(Y).Last(r => r.ScheduledAtUtc <= resumeAt);
        (Started(sim, planned, Y)!.Value - resumeAt).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'heure suivante reprend à la fin de l'émission");
        sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.LogHourUtc == Y && e.AtUtc < resumeAt.AddSeconds(-1)).Should().BeEmpty("ni le top ni rien de prévu avant la reprise");
        sim.SilentBlocks.Where(t => t > Y.AddMinutes(1).AddSeconds(2)).Should().BeEmpty();
    }

    [Fact]
    public async Task Without_a_free_hour_the_secours_plays_the_next_top_at_its_hour_exactly_as_before()
    {
        await using var s0 = await PrepareAsync(free: false);
        await ServerUntilAsync(s0, H, H.AddMinutes(30));
        var plan = await new SecoursReader(_st.Db).ReadPlanAsync(new SecoursStationInfo(_st.StationId, "RADIO", "Ma radio", Paris), H.AddMinutes(30), 3);
        plan.FreeHours.Should().BeEmpty();
        plan.Hours.Should().OnlyContain(h => !h.IsFree);
        using var sim = await SecoursAsync(H.AddMinutes(30), Y.AddMinutes(10));
        var cut = sim.Events.Single(e => e.Entry.Title == FreeHourStation.ShowTitle && e.Kind is EntryEventKind.Cut or EntryEventKind.Ended);
        cut.Kind.Should().Be(EntryEventKind.Cut, "heure ordinaire : le top de l'heure suivante coupe l'émission, comme avant");

        (sim.Events.First(e => e.Kind == EntryEventKind.Started && e.Entry.LogHourUtc == Y).AtUtc - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top part à son heure");
    }
}
