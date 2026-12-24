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
/// Creneau d'horloge « Condition » de bout en bout sur SQLite (contrat 1.30, complement ADR-0011 du 2026-11-11) : chaque chemin qui
/// lit une horloge pour derouler une heure (generation, simulation, « Régénérer la suite ») lit aussi les cas, sans Include a ecrire ; une condition
/// dont les cas ont disparu de la base s'ecrit en erreur sur chacun de ces chemins ; un flash venu d'un cas est replace par « Régénérer la suite » et
/// n'est jamais classe « plus prévu par l'horloge ».
/// Horloge du test : heure fixe :00, jingle, remplissage, condition a heure fixe :10 (en semaine de 06:30 a 14:15 : le flash ; sinon rien), remplissage.
/// </summary>
public sealed class ClockConditionGenerationTests : IDisposable
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private readonly TestDatabase _database = new();
    private readonly int _stationId;
    private readonly int _music;
    private readonly long _jingle;
    private readonly long _flash;

    public ClockConditionGenerationTests()
    {
        using var db = Db();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        var inf = new Category { StationId = st.Id, Code = "INF", Name = "Informations", Kind = ItemKind.News };
        db.Categories.AddRange(mus, jin, inf);
        db.SaveChanges();
        _music = mus.Id;
        for (int i = 0; i < 400; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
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
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        var jingle = new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = "/j/0.wav", FilePathHash = RadioDbContext.HashPath("/j/0.wav"), Title = "Jingle", Artist = "", DurationMs = 8000, SearchText = "j" };
        var flash = new MediaItem { StationId = st.Id, CategoryId = inf.Id, Kind = ItemKind.News, FilePath = "/i/flash.wav", FilePathHash = RadioDbContext.HashPath("/i/flash.wav"), Title = "Flash info", Artist = "", DurationMs = 60_000, SearchText = "f" };
        db.MediaItems.AddRange(jingle, flash);
        db.SaveChanges();
        _jingle = jingle.Id;
        _flash = flash.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => _database.Db();
    private SchedulingService Service() => new(Db);

    /// <summary>L'horloge du test, affectee a toute la grille. Le creneau Condition est a <paramref name="flashAtMin"/> minutes, heure fixe.</summary>
    private async Task<ClockDto> ProgramAsync(SchedulingService svc, int flashAtMin = 10, int id = 0)
    {
        var music = new PickSourceDto(_music, null, null, null, null, null, null, null);
        var clock = await svc.SaveClockAsync(new ClockDto(id, _stationId, "COND", "Flash selon l'heure", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null),
            new ClockSlotDto(0, 1, ClockSlotKind.Item, "Jingle", 0, 0, _jingle, null, None, null, null),
            new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null),
            new ClockSlotDto(0, 3, ClockSlotKind.Condition, "Flash", flashAtMin * 60_000, 1, null, null, None, null, null, 1, null, null,
                new[] { new ClockSlotBranchDto(WeekDays, 6 * 60 + 30, 14 * 60 + 15, ClockSlotKind.Item, _flash, null) }),
            new ClockSlotDto(0, 4, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null),
        }));
        if (id == 0)
            await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id))).ToList());
        return clock;
    }

    private static SchedulingService.TailRequest Tail(int atMs, int? untilMs = null, params (long MediaId, int Rank)[] obligations)
        => new(atMs, untilMs, Array.Empty<(long, DateTime)>(), Array.Empty<long>(), null, null, new HashSet<int>(), obligations.ToHashSet(), new HashSet<(long, int)>(), Seed: 5);

    /// <summary>Les cas disparaissent de la base (donnee abimee) : le creneau Condition reste, sans rien.</summary>
    private async Task LoseTheCasesAsync()
    {
        using var db = Db();
        (await db.ClockSlotBranches.ExecuteDeleteAsync()).Should().Be(2);
    }

    [Fact]
    public async Task Generation_reads_the_cases_from_the_database_and_places_the_content_of_the_right_one()
    {
        var svc = Service();
        await ProgramAsync(svc);
        // T0 : lundi 12:00 a Paris. A 12:10, 13:10 et 14:10 le flash est du ; a 15:10 la plage est finie (« Sinon : rien »).
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Seed: 3));
        report.HoursGenerated.Should().Be(4);
        report.Errors.Should().Be(0, string.Join(" | ", report.Conflicts.Select(c => c.Message)));
        var hours = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(4), includeEntries: true);
        foreach (var h in hours.Take(3))
        {
            var flash = h.Entries.Should().ContainSingle(e => e.MediaItemId == _flash, $"heure de {h.HourStartUtc:u}").Which;
            (flash.Kind, flash.Timing, flash.FixedTimeUtc, flash.SourceLabel).Should().Be((ItemKind.News, (int)EntryTiming.Hard, (DateTime?)h.HourStartUtc.AddMinutes(10), "Flash"));
            h.DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);
        }
        hours[3].Entries.Should().NotContain(e => e.MediaItemId == _flash, "15:10 : la plage est finie");
        hours[3].Entries.Count(e => e.Timing != (int)EntryTiming.Normal).Should().Be(1, "le top seulement : le créneau sans contenu ne pose aucune heure");
        hours[3].DeltaMs.Should().BeInRange(-LogGenerator.FillEarlyMs, LogGenerator.FillLateMs);
    }

    [Fact]
    public async Task Simulation_reads_the_cases_too()
    {
        var svc = Service();
        await ProgramAsync(svc);
        var hours = await svc.SimulateAsync(_stationId, T0, T0.AddHours(4), seed: 3);
        hours.Select(h => h.Entries - h.MusicEntries).Should().Equal(new[] { 2, 2, 2, 1 }, "le jingle, et le flash tant que son cas vaut");
        hours.SelectMany(h => h.Conflicts).Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty();
        hours.Should().OnlyContain(h => h.DeltaMs >= -LogGenerator.FillEarlyMs && h.DeltaMs <= LogGenerator.FillLateMs);
    }

    [Fact]
    public async Task The_tail_of_a_loaded_hour_reads_the_cases_and_places_the_flash_at_its_time()
    {
        var svc = Service();
        await ProgramAsync(svc);
        foreach (int atMs in new[] { 0, 3 * 60_000 + 20_000, 9 * 60_000 })
        {
            var tail = await svc.PlanLoadedTailAsync(_stationId, T0, Tail(atMs, null, (_flash, 0)));
            var flash = tail.Plan.Entries.Should().ContainSingle(e => e.MediaItemId == _flash, $"reprise à {atMs} ms").Which;
            (flash.Timing, flash.FixedTimeUtc).Should().Be((EntryTiming.Hard, (DateTime?)T0.AddMinutes(10)));
            tail.MissingObligations.Should().BeEmpty("replacé");
            tail.DroppedObligations.Should().BeEmpty("replacé");
            tail.Plan.Slots.Single(s => s.Position == 3).Kind.Should().Be(ClockSlotKind.Item);
        }
        // Reprise apres 10:00, flash pas encore diffuse : il ouvre la suite.
        var late = await svc.PlanLoadedTailAsync(_stationId, T0, Tail(14 * 60_000, null, (_flash, 0)));
        (late.Plan.Entries[0].MediaItemId, late.Plan.Entries[0].Timing).Should().Be(((long?)_flash, EntryTiming.Normal));
        late.DroppedObligations.Should().BeEmpty();
    }

    [Fact]
    public async Task A_flash_from_a_case_that_finds_no_room_is_missing_never_no_longer_planned_by_the_clock()
    {
        var svc = Service();
        await ProgramAsync(svc);
        // La suite s'arrete a 08:00 (ligne gardee) : le flash de 10:00 ne peut pas y entrer. L'horloge le place a coup sur (son cas vaut a 12:10) :
        // il manque de place avant l'arret, il n'est pas « plus prévu par l'horloge ».
        var tail = await svc.PlanLoadedTailAsync(_stationId, T0, Tail(2 * 60_000, 8 * 60_000, (_flash, 0)));
        tail.Plan.Entries.Should().NotContain(e => e.MediaItemId == _flash);
        tail.MissingObligations.Should().Equal((_flash, 0));
        tail.DroppedObligations.Should().BeEmpty();

        // A 15:00 le cas ne vaut plus (« Sinon : rien ») : la, l'horloge ne le prevoit vraiment plus.
        var later = await svc.PlanLoadedTailAsync(_stationId, T0.AddHours(3), Tail(2 * 60_000, 8 * 60_000, (_flash, 0)));
        later.MissingObligations.Should().BeEmpty();
        later.DroppedObligations.Should().Equal((_flash, 0));
    }

    [Fact]
    public async Task Cases_lost_in_the_database_are_written_as_an_error_on_every_path_that_unrolls_the_clock()
    {
        var svc = Service();
        var clock = await ProgramAsync(svc);
        await LoseTheCasesAsync();
        (await svc.GetClocksAsync(_stationId)).Single().Slots[3].Branches.Should().BeEmpty("le créneau est lu tel qu'il est : une condition sans cas");

        static void ShouldSayIt(IEnumerable<ScheduleConflictDto> conflicts, string path)
        {
            var error = conflicts.Should().ContainSingle(c => c.Severity == ConflictSeverity.Error, path).Which;
            error.Kind.Should().Be(ScheduleConflictKind.ItemUnavailable);
            error.Message.Should().Be("Le créneau « Flash » (condition) n'a aucun cas : rien n'a été programmé pour ce créneau.");
            error.Advice.Should().Contain("HORLOGES");
        }
        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 3));
        ShouldSayIt(report.Conflicts, "génération");
        ShouldSayIt((await svc.GetHourAsync(_stationId, T0))!.Conflicts, "heure enregistrée");
        ShouldSayIt((await svc.SimulateAsync(_stationId, T0, T0.AddHours(1), seed: 3)).Single().Conflicts, "simulation");
        ShouldSayIt((await svc.PlanLoadedTailAsync(_stationId, T0, Tail(60_000))).Plan.Conflicts, "régénérer la suite");

        // Reenregistree depuis un poste a jour avec ses cas : elle se deroule de nouveau.
        await ProgramAsync(svc, id: clock.Id);
        (await svc.SimulateAsync(_stationId, T0, T0.AddHours(1), seed: 3)).Single().Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty();
    }

    [Fact]
    public async Task Replacing_a_line_drawn_by_a_case_draws_again_in_the_source_of_that_case()
    {
        var svc = Service();
        var music = new PickSourceDto(_music, null, null, null, null, null, null, null);
        var loud = music with { EnergyMin = 9, EnergyMax = 10 }; // deux titres sur dix
        var clock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "FORT", "Titre fort selon l'heure", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null),
            new ClockSlotDto(0, 1, ClockSlotKind.Condition, "Ouverture", 0, 0, null, null, None, null, null, 1, null, null,
                new[] { new ClockSlotBranchDto(WeekDays, 6 * 60 + 30, 14 * 60 + 15, ClockSlotKind.Pick, null, loud), ClockConditions.Otherwise(ClockSlotKind.Item, _jingle) }),
            new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null),
        }));
        await svc.SetGridAsync(_stationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, clock.Id))).ToList());
        Dictionary<long, int?> energy;
        using (var db = Db()) energy = await db.MediaItems.AsNoTracking().Where(m => m.StationId == _stationId).ToDictionaryAsync(m => m.Id, m => m.Energy);

        (await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 3))).Errors.Should().Be(0);
        var hour = (await svc.GetHourAsync(_stationId, T0))!;
        energy[hour.Entries[0].MediaItemId!.Value].Should().BeGreaterThanOrEqualTo(9, "le cas tire dans sa source");
        // « Remplacer », plusieurs fois : toujours dans la source du cas (catégorie et filtre d'énergie), jamais dans toute la catégorie.
        for (int seed = 1; seed <= 8; seed++)
        {
            long was = hour.Entries[0].MediaItemId!.Value;
            hour = await svc.ReplaceEntryAsync(_stationId, hour.Entries[0].Id, seed: seed);
            hour.Entries[0].MediaItemId.Should().NotBe(was);
            energy[hour.Entries[0].MediaItemId!.Value].Should().BeGreaterThanOrEqualTo(9, $"remplacement {seed}");
        }
    }

    // ------------------------------------------------------------------ « Régénérer la suite » avec une vraie playlist

    private async Task<(PlaylistStore Store, LogLoader Loader, DurableWriter Writer)> OnAirAsync(SchedulingService svc)
    {
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        (await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10))).HourStartUtc.Should().Be(T0.AddHours(1));
        return (store, loader, writer);
    }

    /// <summary>L'antenne a joue les <paramref name="played"/> premieres lignes de l'heure T0 et joue la suivante depuis 30 s : rend « maintenant ».</summary>
    private static DateTime Air(PlaylistStore store, int played)
    {
        DateTime now = default;
        store.Playlist.Mutate(list =>
        {
            var hour = list.Where(e => e.LogHourUtc == T0).ToList();
            for (int i = 0; i < played; i++)
            {
                hour[i].Status = EntryStatus.Played;
                hour[i].StartedAtUtc = hour[i].ScheduledAtUtc;
                hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength;
            }
            hour[played].Status = EntryStatus.Playing;
            hour[played].StartedAtUtc = hour[played].ScheduledAtUtc;
            now = hour[played].ScheduledAtUtc!.Value + TimeSpan.FromSeconds(30);
        });
        return now;
    }

    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    public async Task Regenerating_the_rest_of_a_loaded_hour_puts_the_flash_of_the_case_back_at_its_time(int played)
    {
        var svc = Service();
        await ProgramAsync(svc);
        var (store, loader, writer) = await OnAirAsync(svc);
        await using var _ = writer;
        var before = store.Playlist.Snapshot().Single(e => e.LogHourUtc == T0 && e.MediaItemId == _flash);
        (before.Timing, before.FixedTimeUtc).Should().Be((EntryTiming.Hard, (DateTime?)T0.AddMinutes(10)));
        DateTime now = Air(store, played);
        now.Should().BeBefore(T0.AddMinutes(9), "le flash de 10:00 est encore à venir");

        var preview = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => now, false, null, "steven", "10.0.0.12");
        preview.Refusal.Should().BeNull();
        preview.Replaced.Should().Contain(l => l.PlaylistEntryId == before.Id, "le flash à venir fait partie de la suite");
        var done = await loader.RegenerateLoadedHourAsync(_stationId, store, T0, () => now, true, preview.PreviewToken, "steven", "10.0.0.12");
        done.Refusal.Should().BeNull("le flash vient d'un cas de l'horloge : il est replacé, jamais « plus prévu »");
        done.Applied.Should().BeTrue();
        done.Added.Should().ContainSingle(l => l.Title == "Flash info").Which.StartUtc.Should().Be(T0.AddMinutes(10));

        var after = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.MediaItemId == _flash).ToList();
        var flash = after.Should().ContainSingle("une fois, pas deux").Which;
        flash.Id.Should().NotBe(before.Id, "la ligne a été tirée à nouveau");
        (flash.Status, flash.Timing, flash.FixedTimeUtc).Should().Be((EntryStatus.Queued, EntryTiming.Hard, (DateTime?)T0.AddMinutes(10)));
        (await svc.GetHourAsync(_stationId, T0))!.Entries.Count(e => e.MediaItemId == _flash).Should().Be(1, "le log de l'heure suit la playlist");
    }
}
