using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Test de caracterisation de l'heure libre : une heure ORDINAIRE suit exactement le chemin d'avant. L'heure faite a la main du cas
/// reel (emission de 59:15 partie a +04:05), sans le geste « Heure libre » : l'heure suivante arrive entiere a H:45 avec son top en heure fixe, le top
/// part a l'heure et coupe l'emission. N'utilise que des API anterieures a l'heure libre : il passe a l'identique sur la branche principale.
/// </summary>
public sealed class FreeHourCharacterizationTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime H = T0, Y = T0.AddHours(1);

    public FreeHourCharacterizationTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    [Fact]
    public async Task An_ordinary_hour_that_overruns_is_cut_by_the_next_top_and_the_next_hour_arrives_whole_with_its_top()
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, H, _st.ShowHourXml(TimeSpan.FromSeconds(3555)));
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var incidents = new List<IncidentDto>();
        var loader = new LogLoader(_st.Db, raiseIncident: incidents.Add, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));

        using var sim = new AirSimulation(H, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(45).AddSeconds(10));
        await loader.LoadDueHoursAsync(_st.StationId, store, sim.Now, TimeSpan.FromMinutes(15));

        // L'heure suivante arrive entiere, telle que le log la donne, son top en heure fixe a l'heure.
        var rows = _st.Rows(Y);
        var lines = store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).ToList();
        lines.Select(e => e.Title).Should().Equal(rows.Select(r => r.Title), "toutes les lignes, dans l'ordre du log");
        rows.Should().OnlyContain(r => r.State == 1 && r.PlaylistEntryId != null);
        lines[0].Timing.Should().Be(EntryTiming.Hard);
        lines[0].FixedTimeUtc.Should().Be(Y);
        lines.Skip(1).Select(e => (e.Timing, e.FixedTimeUtc)).Should().Equal(rows.Skip(1).Select(r => ((EntryTiming)r.Timing, r.FixedTimeUtc)), "les heures fixes et souples du log, telles quelles");
        lines.Should().OnlyContain(e => e.Status == EntryStatus.Queued || e.Status == EntryStatus.Loaded);
        incidents.Should().BeEmpty();

        sim.RunUntil(Y.AddMinutes(1));
        var show = store.Playlist.Snapshot().Single(e => e.Title == FreeHourStation.ShowTitle);
        var showStart = sim.StartOf(show.Id)!.Value;
        _out.WriteLine($"emission partie a {showStart:HH:mm:ss.fff}, top suivant a {sim.StartOf(lines[0].Id):HH:mm:ss.fff}");
        (showStart - H - FreeHourStation.ShowOffset).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100));
        (sim.StartOf(lines[0].Id)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top part a l'heure");
        sim.Events.Should().Contain(e => e.Entry.Id == show.Id && e.Kind == EntryEventKind.Cut, "une heure ordinaire est coupee par le top suivant");
    }
}
