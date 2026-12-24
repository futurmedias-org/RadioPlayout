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
/// « Régénérer la suite » avec le vrai moteur d'antenne (<see cref="AirSimulation"/>) sur la playlist du serveur : l'heure part a son
/// top, la suite est regeneree en cours d'heure pendant que le moteur a deja precharge les lignes suivantes ; ces lignes prechargees et l'element a
/// l'antenne passent tels quels, le moteur enchaine sur la suite tiree, aucune ligne remplacee ne part, le top suivant part a l'heure.
/// Horloge par defaut : heure fixe :00, jingle, remplissage ; repere souple :20, jingle, remplissage ; repere souple :40, jingle, remplissage.
/// </summary>
public sealed class RegenerateLoadedHourAirTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;

    public RegenerateLoadedHourAirTests(ITestOutputHelper output)
    {
        _out = output;
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, jin);
        db.SaveChanges();
        // Fichiers synthetiques du rejeu : « sim:<ms>/<nom> », un signal de la duree du titre.
        for (int i = 0; i < 400; i++)
        {
            int ms = (180 + (i * 7) % 61) * 1000;
            string path = $"sim:{ms}/m{i:D4}";
            db.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = mus.Id,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 60:D3}",
                Album = $"Album {i / 12}",
                Energy = 1 + i % 10,
                DurationMs = ms,
                AutoCueOutMs = ms,
                AutoSegueMs = ms - 4000,
                SearchText = "x",
            });
        }
        for (int j = 0; j < 3; j++)
        {
            string path = $"sim:8000/j{j}";
            db.MediaItems.Add(new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
        }
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);

    [Theory]
    [InlineData(12)]
    [InlineData(33)]
    public async Task On_air_the_preloaded_lines_pass_as_they_were_the_engine_chains_into_the_new_rest_and_the_next_top_leaves_on_time(int minute)
    {
        var svc = new SchedulingService(Db);
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 3));
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        (await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10))).HourStartUtc.Should().Be(T0.AddHours(1));
        long top = store.Playlist.Snapshot().First(e => e.LogHourUtc == T0.AddHours(1)).Id;

        using var sim = new AirSimulation(T0, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(T0.AddMinutes(minute));

        var before = store.Playlist.Snapshot();
        var playing = before.Last(e => e.Status == EntryStatus.Playing);
        var preloaded = before.Where(e => e.LogHourUtc == T0 && e.Status == EntryStatus.Loaded).Select(e => e.Id).ToList();
        _out.WriteLine($"{sim.Now:HH:mm:ss} : a l'antenne « {playing.Title} », prechargees {preloaded.Count}");

        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: false);
        preview.Refusal.Should().BeNull();
        preview.Replaced.Select(r => r.PlaylistEntryId!.Value).Should().NotIntersectWith(preloaded.Append(playing.Id), "ni l'element a l'antenne ni ce que le moteur a deja precharge");
        preview.Kept.Where(k => k.Reason == LoadedHourRegeneration.KeptPreloaded).Select(k => k.PlaylistEntryId!.Value).Should().BeEquivalentTo(preloaded);
        var res = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => sim.Now, confirmed: true, preview.PreviewToken, "steven");
        res.Applied.Should().BeTrue(res.Refusal);
        var replaced = res.Replaced.Select(r => r.PlaylistEntryId!.Value).ToHashSet();
        var added = res.Added.Select(a => a.PlaylistEntryId!.Value).ToList();
        _out.WriteLine($"suite de {res.FromUtc:HH:mm:ss} : {replaced.Count} remplacee(s), {added.Count} tiree(s)");

        sim.RunUntil(T0.AddHours(1).AddSeconds(30));

        foreach (var i in sim.Incidents) _out.WriteLine($"incident : {i.Message}");
        var started = sim.Events.Where(e => e.Kind == EntryEventKind.Started).Select(e => e.Entry.Id).ToList();
        started.Should().NotIntersectWith(replaced, "aucune ligne remplacee ne part");
        preloaded.Append(playing.Id).Should().OnlyContain(id => started.Contains(id), "l'element a l'antenne et les lignes prechargees passent tels quels");
        sim.Events.Should().NotContain(e => e.Entry.Id == playing.Id && e.Kind == EntryEventKind.Skipped);
        added.Should().OnlyContain(id => started.Contains(id), "le moteur enchaine sur toute la suite tiree");
        added.Select(id => sim.StartOf(id)!.Value).Should().BeInAscendingOrder("dans l'ordre de la suite");
        (sim.StartOf(added[0])!.Value - res.FromUtc!.Value).Duration().Should().BeLessThan(TimeSpan.FromSeconds(1), "la suite part la ou l'apercu l'annoncait");
        var topAt = sim.StartOf(top);
        _out.WriteLine($"top suivant a {topAt:HH:mm:ss.fff}");
        topAt.Should().NotBeNull();
        (topAt!.Value - T0.AddHours(1)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top suivant part a HH:00:00");
        sim.Incidents.Should().NotContain(i => i.Message.Contains("depassee"));
    }
}
