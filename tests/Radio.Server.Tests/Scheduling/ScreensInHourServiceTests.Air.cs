using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Ecrans retouches depuis l'heure rejoues sur le vrai moteur d'antenne en temps simule (<see cref="AirSimulation"/>) : un spot retire
/// ne part jamais, les autres lignes de l'ecran passent toutes, reliees a leur ligne de playlist (facturation), un ecran deplace passe en entier a sa
/// nouvelle place, la ligne qui a herite de son heure fixe part a cet instant, et jamais de silence.
/// </summary>
public sealed partial class ScreensInHourServiceTests
{
    /// <summary>Fichiers synthetiques du simulateur (« sim:&lt;ms&gt;/… ») pour toute la mediatheque de la station.</summary>
    private async Task UseSimulatedFilesAsync()
    {
        using var db = Db();
        foreach (var m in await db.MediaItems.Where(x => x.StationId == _stationId).ToListAsync())
        {
            m.FilePath = $"sim:{m.DurationMs}/{m.Id}";
            m.FilePathHash = RadioDbContext.HashPath(m.FilePath);
        }
        await db.SaveChangesAsync();
    }

    [Fact]
    public async Task On_air_a_removed_spot_never_plays_and_a_moved_screen_plays_whole_at_its_new_place_linked_for_billing()
    {
        await SetupAsync();
        await UseSimulatedFilesAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));

        // Retrait du deuxieme rang de l'ecran de :15, deplacement de l'ecran de :45 trois lignes plus haut.
        var copies15 = (await RowsAsync(LogListDto.MainId, T0)).Where(r => r.ScreenListId == _pub15).ToList();
        var removal = await svc.RemoveScreenLineFromHourAsync(_stationId, T0, _pub15, copies15[1].Id, Before, "test");
        var lines = removal.Hour.Entries.ToList();
        int s45 = lines.FindIndex(e => e.ScreenListId == _pub45);
        var heir = lines[ScreenBlocks.Range(lines, s45, e => e.ScreenListId).End];
        // Choix par defaut du poste quand le repere couperait : l'heure devient souple, rien n'est coupe.
        (await svc.PreviewScreenMoveAsync(_stationId, T0, _pub45, s45 - 3, Before)).CutMs.Should().BeGreaterThan(0, "en heure fixe, la ligne d'avant serait coupee");
        var moved = await svc.MoveScreenInHourAsync(_stationId, T0, _pub45, s45 - 3, removal.Hour.Version, Before, "test", timing: ScreenMoveTiming.MakeSoft);
        moved.Entries.Single(e => e.Id == heir.Id).FixedTimeUtc.Should().Be(T0.AddMinutes(45));
        moved.Entries.Single(e => e.Id == heir.Id).Timing.Should().Be(2, "heure souple");
        var screen15 = await RowsAsync(_pub15, T0);
        var screen45 = await RowsAsync(_pub45, T0);
        screen15.Should().HaveCount(copies15.Count - 1);

        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            var loader = new LogLoader(Db);
            await loader.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-1), TimeSpan.FromMinutes(5));
            using var sim = new AirSimulation(T0, stepMs: 40, playlist: store.Playlist);
            sim.Engine.PlayNext();
            sim.RunUntil(T0.AddMinutes(49));

            var all = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0).ToList();
            var byId = all.ToDictionary(e => e.Id);
            // Ecran de :15 : exactement ses lignes restantes, dans l'ordre, toutes jouees, chacune reliee a sa ligne de l'ecran.
            all.Where(e => e.Note == "PUB15").Select(e => e.MediaItemId).Should().Equal(screen15.Select(r => r.MediaItemId), "le spot retire n'est pas a l'antenne");
            foreach (var r in await RowsAsync(_pub15, T0))
            {
                var p = byId[r.PlaylistEntryId!.Value];
                p.MediaItemId.Should().Be(r.MediaItemId);
                p.Status.Should().Be(EntryStatus.Played, $"« {r.Title} » est passe");
                sim.StartOf(p.Id).Should().NotBeNull();
            }
            sim.Events.Where(e => e.Kind == EntryEventKind.Started && e.Entry.Note == "PUB15").Select(e => e.Entry.MediaItemId).Should().Equal(screen15.Select(r => r.MediaItemId),
                "le moteur a lance chaque ligne de l'ecran une fois, dans l'ordre");
            (sim.StartOf(all.First(e => e.Note == "PUB15").Id)!.Value - T0.AddMinutes(15)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(100), "l'ecran garde son heure fixe");

            // Ecran de :45 deplace : en entier, avant la ligne qui a herite de son heure fixe, laquelle part a :45.
            var p45 = all.Where(e => e.Note == "PUB45").ToList();
            p45.Select(e => e.MediaItemId).Should().Equal(screen45.Select(r => r.MediaItemId));
            p45.Should().OnlyContain(e => e.Status == EntryStatus.Played);
            foreach (var r in await RowsAsync(_pub45, T0)) byId[r.PlaylistEntryId!.Value].MediaItemId.Should().Be(r.MediaItemId);
            var heirLine = all.Single(e => e.Title == heir.Title && e.Timing == EntryTiming.Soft && e.FixedTimeUtc == T0.AddMinutes(45));
            int h = all.IndexOf(heirLine);
            var beforeHeir = sim.Events.Single(e => e.Entry.Id == all[h - 1].Id && e.Kind is EntryEventKind.Ended or EntryEventKind.Cut);
            beforeHeir.Kind.Should().Be(EntryEventKind.Ended, "heure souple : la ligne d'avant va au bout, rien n'est coupe");
            sim.StartOf(heirLine.Id)!.Value.Should().BeOnOrAfter(T0.AddMinutes(45), "jamais avant son heure");
            sim.Events.Where(e => e.Entry.LogHourUtc == T0 && e.AtUtc >= T0.AddMinutes(40) && e.AtUtc < T0.AddMinutes(48)).Should().NotContain(e => e.Kind == EntryEventKind.Cut, "aucune coupure avec le choix par defaut");
            sim.StartOf(p45[^1].Id)!.Value.Should().BeBefore(T0.AddMinutes(45), "l'ecran passe a sa nouvelle place, avant :45");
            sim.SilentBlocks.Should().BeEmpty("jamais de silence");
        }
    }
}
