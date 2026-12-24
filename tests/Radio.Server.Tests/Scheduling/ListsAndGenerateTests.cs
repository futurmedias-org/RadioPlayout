using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Cote service : grille par liste et rotation, listes separees, KeepManual, apercu, import / export.</summary>
public sealed class ListsAndGenerateTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly int _musicCat;
    private readonly int _jingleCat;

    public ListsAndGenerateTests()
    {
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
        _musicCat = mus.Id;
        _jingleCat = jin.Id;
        Seed(db, 300, 40);
    }

    private void Seed(RadioDbContext db, int titles, int artists, int jingles = 3)
    {
        for (int i = 0; i < titles; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = _stationId,
                CategoryId = _musicCat,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % artists:D3}",
                Album = $"Album {i / 12}",
                Year = 1980 + i % 45,
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        for (int j = 0; j < jingles; j++)
        {
            string path = $"/j/{j}.wav";
            db.MediaItems.Add(new MediaItem { StationId = _stationId, CategoryId = _jingleCat, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
        }
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);
    private SchedulingService Service() => new(Db);

    [Fact]
    public async Task Grid_cells_are_keyed_by_rotation_and_list_and_zero_clears_them()
    {
        var svc = Service();
        var std = await svc.CreateDefaultProgrammingAsync(_stationId);
        var alt = await svc.SaveClockAsync(new ClockDto(0, _stationId, "ALT", "Alternative", null, null, Array.Empty<ClockSlotDto>()));
        await svc.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 8, alt.Id, "w2of2") });
        var grid = await svc.GetGridAsync(_stationId);
        grid.Should().HaveCount(7 * 24 + 1);
        grid.Should().Contain(g => g.DayOfWeek == 1 && g.Hour == 8 && g.Rotation == "w2of2" && g.ClockId == alt.Id);
        grid.Should().Contain(g => g.DayOfWeek == 1 && g.Hour == 8 && g.Rotation == "default" && g.ClockId == std.Id, "la case par defaut reste");

        await svc.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 8, 0, "w2of2") });
        (await svc.GetGridAsync(_stationId)).Should().HaveCount(7 * 24);

        var bad = () => svc.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 8, std.Id, "w9of2") });
        await bad.Should().ThrowAsync<ArgumentException>().WithMessage("*Rotation*");
        var badList = () => svc.SetGridAsync(_stationId, new[] { new GridAssignmentDto(1, 8, std.Id, "default", 42) });
        await badList.Should().ThrowAsync<ArgumentException>().WithMessage("*Liste*");

        await svc.CopyDayAsync(_stationId, 1, 2);
        (await svc.GetGridAsync(_stationId)).Where(g => g.DayOfWeek == 2).Should().HaveCount(24);
    }

    [Fact]
    public async Task Separate_lists_have_their_own_grid_hours_and_generation()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        (await svc.GetListsAsync(_stationId)).Should().ContainSingle().Which.IsMain.Should().BeTrue();

        var pub = await svc.SaveListAsync(new LogListDto(0, _stationId, "pub15", "Écran pub H15", 15, 1));
        pub.Id.Should().BeGreaterThan(0);
        pub.Code.Should().Be("PUB15");
        (await svc.GetListsAsync(_stationId)).Should().HaveCount(2);

        // Horloge de l'ecran pub : deux jingles (la mediatheque de test n'a pas de pubs) a heure fixe H+15.
        long jingle = (await Db().MediaItems.Where(m => m.Kind == ItemKind.Jingle).Select(m => m.Id).FirstAsync());
        var pubClock = await svc.SaveClockAsync(new ClockDto(0, _stationId, "PUB", "Écran pub", "#E74C3C", null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Item, "spot 1", 15 * 60_000, 1, jingle, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null),
            new ClockSlotDto(0, 1, ClockSlotKind.Item, "spot 2", 0, 0, jingle, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null),
        }, pub.Id));
        pubClock.LogListId.Should().Be(pub.Id);
        var cells = Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(6, 14).Select(h => new GridAssignmentDto(d, h, pubClock.Id, "default", pub.Id))).ToList();
        await svc.SetGridAsync(_stationId, cells);
        (await svc.GetGridAsync(_stationId, pub.Id)).Should().HaveCount(7 * 14);
        (await svc.GetGridAsync(_stationId)).Should().HaveCount(7 * 24, "la grille principale n'a pas bouge");

        var main = await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1));
        var ads = await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 1, LogListId: pub.Id));
        main.HoursGenerated.Should().Be(3);
        ads.HoursGenerated.Should().Be(3);
        var adHours = await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), includeEntries: true, logListId: pub.Id);
        adHours.Should().HaveCount(3).And.OnlyContain(h => h.LogListId == pub.Id && h.Entries.Count == 2);
        adHours[0].Entries[0].FixedTimeUtc.Should().Be(T0.AddMinutes(15));
        (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), includeEntries: true)).Should().OnlyContain(h => h.LogListId == 0 && h.Entries.Count > 2);

        // L'edition d'une heure pub ne touche pas la principale, et inversement.
        var edited = await svc.RemoveEntryAsync(_stationId, adHours[0].Entries[1].Id);
        edited.LogListId.Should().Be(pub.Id);
        edited.IsManuallyEdited.Should().BeTrue();
        (await svc.GetHourAsync(_stationId, T0))!.IsManuallyEdited.Should().BeFalse();

        // Suppression de la liste : grille, heures et lignes disparaissent ; l'horloge revient en liste principale.
        (await svc.DeleteListAsync(_stationId, pub.Id)).Should().BeTrue();
        (await svc.GetGridAsync(_stationId, pub.Id)).Should().BeEmpty();
        (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true, pub.Id)).Should().BeEmpty();
        (await svc.GetClocksAsync(_stationId)).Single(c => c.Code == "PUB").LogListId.Should().Be(0);
        var del = () => svc.DeleteListAsync(_stationId, 0);
        await del.Should().ThrowAsync<ArgumentException>();
    }

    [Fact]
    public async Task Keep_manual_preserves_hand_edited_hours_and_preview_tells_what_will_happen()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Seed: 1));
        var h1 = (await svc.GetHourAsync(_stationId, T0.AddHours(1)))!;
        await svc.RemoveEntryAsync(_stationId, h1.Entries[2].Id);
        var editedIds = (await svc.GetHourAsync(_stationId, T0.AddHours(1)))!.Entries.Select(e => e.Id).ToList();
        // Une heure chargee en playlist : verrouillee.
        using (var db = Db()) { var row = await db.LogHours.FirstAsync(h => h.HourStartUtc == T0.AddHours(3)); row.State = 1; await db.SaveChangesAsync(); }

        var preview = await svc.PreviewAsync(_stationId, T0, T0.AddHours(6));
        preview.Hours.Should().HaveCount(6);
        preview.Hours[0].Should().Match<GenerationPreviewHourDto>(p => p.Exists && p.State == 0 && !p.IsManuallyEdited && p.ClockName != null);
        preview.Hours[1].IsManuallyEdited.Should().BeTrue();
        preview.Hours[3].State.Should().Be(1);
        preview.Hours[4].Exists.Should().BeFalse();
        preview.Hours[4].ClockId.Should().NotBeNull("la grille couvre l'heure meme si rien n'est genere");

        var report = await svc.GenerateAsync(_stationId, T0, T0.AddHours(6), new GenerationOptions(Overwrite: true, Seed: 2, KeepManual: true));
        report.HoursGenerated.Should().Be(4, "0, 2, 4 et 5 ; 1 conservee (manuelle), 3 verrouillee");
        report.HoursSkipped.Should().Be(2);
        report.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.HourLocked && c.Message.Contains("conservée"));
        (await svc.GetHourAsync(_stationId, T0.AddHours(1)))!.Entries.Select(e => e.Id).Should().Equal(editedIds, "l'heure modifiee a la main est intacte");

        var again = await svc.GenerateAsync(_stationId, T0.AddHours(1), T0.AddHours(2), new GenerationOptions(Overwrite: true, Seed: 3, KeepManual: false));
        again.HoursGenerated.Should().Be(1);
        (await svc.GetHourAsync(_stationId, T0.AddHours(1)))!.IsManuallyEdited.Should().BeFalse("regeneree : repart propre");
    }

    [Fact]
    public async Task Export_then_import_round_trips_an_hour_in_xml_and_m3u_resolves_paths()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(1), new GenerationOptions(Seed: 1));
        var original = (await svc.GetHourAsync(_stationId, T0))!;

        string xml = await svc.ExportHourAsync(_stationId, T0, "xml");
        xml.Should().Contain("<LogHour").And.Contain("mediaItemId=");
        string m3u = await svc.ExportHourAsync(_stationId, T0, "m3u");
        m3u.Should().StartWith("#EXTM3U").And.Contain("#EXT-X-RADIO-TIMING:Hard,0");

        // Import XML dans une autre heure (non generee) : memes elements, meme ordre, heure fixe relative conservee.
        var imported = await svc.ImportHourAsync(_stationId, T0.AddHours(30), xml);
        imported.Entries.Select(e => e.MediaItemId).Should().Equal(original.Entries.Select(e => e.MediaItemId));
        imported.Entries[0].Timing.Should().Be((int)EntryTiming.Hard);
        imported.Entries[0].FixedTimeUtc.Should().Be(T0.AddHours(30));
        imported.IsManuallyEdited.Should().BeTrue();
        imported.ClockName.Should().Be("import");

        // Import M3U : resolution par chemin ; un chemin inconnu devient un element hors mediatheque, sans casser l'heure.
        string m3uPlus = m3u + "#EXTINF:120,Inconnu - Hors base\n/nulle/part.mp3\n";
        var fromM3u = await svc.ImportHourAsync(_stationId, T0.AddHours(31), m3uPlus);
        fromM3u.Entries.Should().HaveCount(original.Entries.Count + 1);
        fromM3u.Entries.Take(original.Entries.Count).Select(e => e.MediaItemId).Should().Equal(original.Entries.Select(e => e.MediaItemId));
        fromM3u.Entries.Last().MediaItemId.Should().BeNull();
        fromM3u.Entries.Last().Note.Should().Contain("hors médiathèque");

        var bad = () => svc.ImportHourAsync(_stationId, T0.AddHours(32), "n'importe quoi");
        await bad.Should().ThrowAsync<FormatException>();
    }

    [Fact]
    public void Exchange_formats_are_pure_and_reject_newer_versions()
    {
        var hour = new LogHourDto(1, T0, 1, "Test", T0, 0, 0, 0, new[]
        {
            new LogEntryDto(1, T0, 0, 10, ItemKind.Jingle, "Top", "", "/j/top.wav", 5000, new CuePointsDto(0, 5000, null, null, null, null, null, 0), 1, T0, T0, 5000, "Jingle", null, 0),
            new LogEntryDto(2, T0, 1, 11, ItemKind.Music, "Titre \"A\" & B", "Artiste <X>", "/m/a.flac", 200_000, new CuePointsDto(0, 200_000, null, null, null, null, null, 0), 0, null, T0.AddSeconds(5), 196_000, "Musique", "note", 0),
        }, Array.Empty<ScheduleConflictDto>());
        var back = LogHourExchange.FromXml(LogHourExchange.ToXml(hour));
        back.Should().HaveCount(2);
        back[1].Title.Should().Be("Titre \"A\" & B");
        back[1].Artist.Should().Be("Artiste <X>");
        back[0].Timing.Should().Be(EntryTiming.Hard);
        back[0].OffsetMs.Should().Be(0);
        var m3u = LogHourExchange.FromM3u(LogHourExchange.ToM3u(hour));
        m3u.Should().HaveCount(2);
        m3u[1].Artist.Should().Be("Artiste <X>");
        m3u[1].DurationMs.Should().Be(200_000);
        var newer = () => LogHourExchange.FromXml("<LogHour version=\"9\" />");
        newer.Should().Throw<FormatException>();
    }
}
