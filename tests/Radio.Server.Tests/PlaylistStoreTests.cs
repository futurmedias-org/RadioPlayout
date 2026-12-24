using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Persistance differentielle de la playlist : une transition d'etat reecrit une ligne, pas toute la playlist.</summary>
public sealed class PlaylistStoreTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;

    public PlaylistStoreTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        db.Stations.Add(new Station { Code = "PL", Name = "Playlist" });
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    private static PlaylistEntry Entry(int i) => new() { Title = "Titre " + i, Artist = "A", FilePath = $"/m/{i}.flac", DurationMs = 180_000, Cues = new CuePointsDto(0, 180_000, null, null, null, null, null, 0) };

    [Fact]
    public async Task Only_changed_rows_are_rewritten_and_removed_pending_rows_are_deleted()
    {
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(1, Db, writer);
        var pl = await store.LoadAsync();
        for (int i = 0; i < 300; i++) pl.Append(Entry(i));
        (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db()) (await db.PlaylistEntries.CountAsync()).Should().Be(300);

        await Task.Delay(20);
        var t0 = DateTime.UtcNow;
        await Task.Delay(20);
        long target = pl.Snapshot()[5].Id;
        pl.Mutate(list => { var e = list.First(x => x.Id == target); e.Status = EntryStatus.Playing; e.StartedAtUtc = DateTime.UtcNow; });
        (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
        {
            var touched = await db.PlaylistEntries.Where(r => r.UpdatedAtUtc > t0).ToListAsync();
            touched.Should().ContainSingle().Which.Id.Should().Be(target);
            touched[0].Status.Should().Be((int)EntryStatus.Playing);
        }

        // Retrait d'un element en attente : sa ligne disparait, les suivants changent de sequence (et eux seuls sont reecrits).
        await Task.Delay(20);
        var t1 = DateTime.UtcNow;
        await Task.Delay(20);
        long removed = pl.Snapshot()[10].Id;
        pl.Remove(removed).Should().BeTrue();
        (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
        {
            (await db.PlaylistEntries.AnyAsync(r => r.Id == removed)).Should().BeFalse();
            (await db.PlaylistEntries.CountAsync(r => r.UpdatedAtUtc > t1)).Should().Be(289, "les elements apres la position 10 changent de sequence");
            (await db.PlaylistEntries.CountAsync()).Should().Be(299);
        }
    }

    /// <summary>
    /// Banc a 3 stations, « Base de données DÉGRADÉ, 7 écriture(s) en attente » : chaque playlist numerote ses lignes depuis 1, la cle primaire ne valait que pour l'identifiant.
    /// La ligne de la deuxieme station etait refusee (doublon), restait en tete de sa file et tout ce qui suivait attendait : playlist, as-run, incidents.
    /// </summary>
    [Fact]
    public async Task Two_stations_can_number_their_lines_alike_in_one_database()
    {
        int second;
        using (var db = Db())
        {
            var st = new Station { Code = "PL2", Name = "Playlist 2" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            second = st.Id;
        }
        await using var w1 = new DurableWriter(Db);
        await using var w2 = new DurableWriter(Db);
        var p1 = await new PlaylistStore(1, Db, w1).LoadAsync();
        var p2 = await new PlaylistStore(second, Db, w2).LoadAsync();
        for (int i = 0; i < 7; i++) { p1.Append(Entry(i)); p2.Append(Entry(100 + i)); }
        (await w1.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        (await w2.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue("les lignes de la deuxieme station ne doivent pas rester en file");
        w2.IsDegraded.Should().BeFalse("la base repond : rien n'est degrade");
        w2.Dropped.Should().Be(0, "aucune ligne n'est perdue");

        long same = p1.Snapshot()[3].Id;
        p2.Snapshot()[3].Id.Should().Be(same, "chaque playlist numerote ses lignes");
        p2.Mutate(list => list.First(x => x.Id == same).Note = "seulement la deuxieme");
        (await w2.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        using (var db = Db())
        {
            (await db.PlaylistEntries.CountAsync(r => r.StationId == 1)).Should().Be(7);
            (await db.PlaylistEntries.CountAsync(r => r.StationId == second)).Should().Be(7);
            (await db.PlaylistEntries.SingleAsync(r => r.StationId == 1 && r.Id == same)).Note.Should().NotBe("seulement la deuxieme", "chacune ne touche que ses lignes");
            (await db.PlaylistEntries.SingleAsync(r => r.StationId == second && r.Id == same)).Note.Should().Be("seulement la deuxieme");
        }
    }

    /// <summary>SQLite n'a pas de migrations (ADR-0007) : une base anterieure change de cle a « migrate », sans perdre ses lignes ni ses index.</summary>
    [Fact]
    public async Task An_older_sqlite_database_gets_the_new_key_and_keeps_its_lines()
    {
        using (var db = Db())
        {
            string[] statements = System.Text.RegularExpressions.Regex.Split(db.Database.GenerateCreateScript(), @";\s*\r?\n");
            string create = statements.Single(s => s.Contains("CREATE TABLE \"PlaylistEntries\""));
            string old = System.Text.RegularExpressions.Regex.Replace(create, @"CONSTRAINT ""PK_PlaylistEntries"" PRIMARY KEY \(""StationId"", ""Id""\),?", "")
                .Replace("\"Id\" INTEGER NOT NULL", "\"Id\" INTEGER NOT NULL CONSTRAINT \"PK_PlaylistEntries\" PRIMARY KEY");
            old = System.Text.RegularExpressions.Regex.Replace(old, @",\s*\)\s*$", ")");
            await db.Database.ExecuteSqlRawAsync("DROP TABLE \"PlaylistEntries\"");
            await db.Database.ExecuteSqlRawAsync(old);
            foreach (string index in statements.Where(s => s.Contains("ON \"PlaylistEntries\""))) await db.Database.ExecuteSqlRawAsync(index);
            db.PlaylistEntries.Add(new PlaylistEntryRow { Id = 5, StationId = 1, Title = "Gardee", Artist = "A", FilePath = "/m/a.flac", DurationMs = 1000 });
            await db.SaveChangesAsync();
            (await KeyColumnsAsync(db)).Should().Equal(new[] { "Id" }, "la base du test a bien l'ancienne forme");
        }

        for (int pass = 0; pass < 2; pass++)
        {
            using var db = Db();
            await db.InitializeSchemaAsync();
            (await KeyColumnsAsync(db)).Should().BeEquivalentTo(new[] { "StationId", "Id" });
            (await db.PlaylistEntries.AsNoTracking().SingleAsync()).Title.Should().Be("Gardee");
            await using var indexes = db.Database.GetDbConnection().CreateCommand();
            await db.Database.OpenConnectionAsync();
            indexes.CommandText = "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'PlaylistEntries' AND name LIKE 'IX_%'";
            Convert.ToInt32(await indexes.ExecuteScalarAsync()).Should().Be(2, "les index sont recrees");
        }
    }

    private static async Task<List<string>> KeyColumnsAsync(RadioDbContext db)
    {
        await db.Database.OpenConnectionAsync();
        await using var command = db.Database.GetDbConnection().CreateCommand();
        command.CommandText = "SELECT name FROM pragma_table_info('PlaylistEntries') WHERE pk > 0";
        var names = new List<string>();
        await using var reader = await command.ExecuteReaderAsync();
        while (await reader.ReadAsync()) names.Add(reader.GetString(0));
        return names;
    }

    [Fact]
    public async Task Origin_and_log_hour_survive_a_restart()
    {
        var hour = new DateTime(2026, 9, 25, 19, 0, 0, DateTimeKind.Utc);
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(1, Db, writer).LoadAsync();
            pl.InsertHour(hour, new[] { Entry(1), Entry(2) });
            var manual = Entry(3);
            manual.Origin = EntryOrigin.Manual;
            pl.Append(manual);
            (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        }
        await using var writer2 = new DurableWriter(Db);
        var reloaded = (await new PlaylistStore(1, Db, writer2).LoadAsync()).Snapshot();
        reloaded.Select(e => (e.Origin, e.LogHourUtc)).Should().Equal((EntryOrigin.Log, hour), (EntryOrigin.Log, hour), (EntryOrigin.Manual, (DateTime?)null));
        reloaded[0].LogHourUtc!.Value.Kind.Should().Be(DateTimeKind.Utc);
        PlaylistStore.ToDto(reloaded[2]).Origin.Should().Be((int)EntryOrigin.Manual, "le poste qui prend l'antenne en studio local garde le marqueur (contrat 1.4)");
        PlaylistStore.FromDto(PlaylistStore.ToDto(reloaded[0])).LogHourUtc.Should().Be(hour);
    }

    [Fact]
    public async Task The_on_air_line_stays_on_air_across_a_restart_with_its_resume_anchor()
    {
        // Complement ADR-0008 du 2026-10-03 : avant, LoadAsync marquait la ligne a l'antenne « interrompu (redemarrage) » (jouee) et la
        // reprise lancait la suivante ; elle reste a l'antenne pour que la premiere prise d'antenne la reprenne a sa position.
        var started = new DateTime(2026, 10, 1, 19, 41, 7, 250, DateTimeKind.Utc);
        long playing, loaded;
        await using (var writer = new DurableWriter(Db))
        {
            var pl = await new PlaylistStore(1, Db, writer).LoadAsync();
            var done = Entry(0); done.Status = EntryStatus.Played; done.StartedAtUtc = started.AddMinutes(-3); done.EndedAtUtc = started;
            var a = Entry(1); a.Status = EntryStatus.Playing; a.StartedAtUtc = started; a.AirAnchorUtc = started.AddMilliseconds(40); a.AirStoppedAtUtc = started.AddSeconds(67);
            var b = Entry(2); b.Status = EntryStatus.Loaded;
            pl.Append(done); playing = pl.Append(a).Id; loaded = pl.Append(b).Id;
            (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue();
        }
        await using var writer2 = new DurableWriter(Db);
        var reloaded = (await new PlaylistStore(1, Db, writer2).LoadAsync()).Snapshot();
        var onAir = reloaded.Single(e => e.Id == playing);
        onAir.Status.Should().Be(EntryStatus.Playing, "plus jamais marquee jouee au chargement");
        onAir.Note.Should().BeNull();
        onAir.StartedAtUtc.Should().Be(started);
        onAir.AirAnchorUtc.Should().Be(started.AddMilliseconds(40));
        onAir.AirAnchorUtc!.Value.Kind.Should().Be(DateTimeKind.Utc);
        onAir.AirStoppedAtUtc.Should().Be(started.AddSeconds(67));
        reloaded.Single(e => e.Id == loaded).Status.Should().Be(EntryStatus.Queued, "precharge = de nouveau en attente (inchange)");
        using var db = Db();
        (await db.PlaylistEntries.SingleAsync(r => r.Id == playing)).Status.Should().Be((int)EntryStatus.Playing, "rien n'est reecrit avant la reprise : un second arret retrouve la ligne");
    }
}
