using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Base SQLite de test (TestDatabase) : schema, contraintes, recherche, marqueurs effectifs.</summary>
public sealed class SqliteDbTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;

    public SqliteDbTests()
    {
        _options = _database.Options;
        using var db = new RadioDbContext(_options);
        db.Database.EnsureCreated();
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);

    private static MediaItem Item(int stationId, string artist, string title, string path, ItemKind kind = ItemKind.Music) => new()
    {
        StationId = stationId,
        Artist = artist,
        Title = title,
        Kind = kind,
        FilePath = path,
        FilePathHash = RadioDbContext.HashPath(path),
        DurationMs = 180_000,
        SearchText = RadioDbContext.NormalizeSearchText(artist, title),
    };

    [Fact]
    public async Task Station_code_is_unique()
    {
        using var db = Db();
        db.Stations.Add(new Station { Code = "RADIO", Name = "Ma radio" });
        await db.SaveChangesAsync();
        db.Stations.Add(new Station { Code = "RADIO", Name = "Autre" });
        var act = () => db.SaveChangesAsync();
        await act.Should().ThrowAsync<DbUpdateException>();
    }

    [Fact]
    public async Task Same_file_path_cannot_be_inserted_twice_in_a_station_but_can_in_another()
    {
        using var db = Db();
        var a = new Station { Code = "A", Name = "A" };
        var b = new Station { Code = "B", Name = "B" };
        db.Stations.AddRange(a, b);
        await db.SaveChangesAsync();
        db.MediaItems.Add(Item(a.Id, "x", "y", @"C:\music\a.mp3"));
        db.MediaItems.Add(Item(b.Id, "x", "y", @"C:\music\a.mp3"));
        await db.SaveChangesAsync();
        db.MediaItems.Add(Item(a.Id, "x", "y", @"c:\MUSIC\a.mp3")); // meme chemin, casse differente (Windows)
        var act = () => db.SaveChangesAsync();
        if (OperatingSystem.IsWindows()) await act.Should().ThrowAsync<DbUpdateException>();
    }

    [Fact]
    public async Task Search_normalizes_accents_and_case_and_filters_kind()
    {
        using var db = Db();
        var st = new Station { Code = "S", Name = "S" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        db.MediaItems.AddRange(
            Item(st.Id, "Angèle", "Bruxelles je t'aime", "/m/1.flac"),
            Item(st.Id, "Stromae", "Alors on danse", "/m/2.flac"),
            Item(st.Id, "ID", "Jingle Angèle promo", "/m/3.wav", ItemKind.Jingle));
        await db.SaveChangesAsync();

        var all = await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, "angele"));
        all.Select(m => m.FilePath).Should().BeEquivalentTo("/m/1.flac", "/m/3.wav");

        var music = await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, "ANGÈLE bruxelles", Kind: ItemKind.Music));
        music.Should().ContainSingle().Which.Artist.Should().Be("Angèle");

        var none = await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, "angele stromae"));
        none.Should().BeEmpty("tous les mots sont requis");
    }

    [Fact]
    public async Task Search_excludes_missing_and_expired_by_default()
    {
        using var db = Db();
        var st = new Station { Code = "S", Name = "S" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        var missing = Item(st.Id, "a", "missing", "/m/1.mp3"); missing.IsMissing = true;
        var expired = Item(st.Id, "a", "expired", "/m/2.mp3"); expired.EndDate = DateTime.UtcNow.AddDays(-1);
        var future = Item(st.Id, "a", "future", "/m/3.mp3"); future.StartDate = DateTime.UtcNow.AddDays(1);
        var ok = Item(st.Id, "a", "ok", "/m/4.mp3");
        db.MediaItems.AddRange(missing, expired, future, ok);
        await db.SaveChangesAsync();

        (await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id))).Select(m => m.Title).Should().BeEquivalentTo("ok");
        (await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, IncludeMissing: true, IncludeExpired: true))).Should().HaveCount(4);
    }

    [Fact]
    public async Task Virtual_folders_are_independent_of_disk_and_filter_search()
    {
        using var db = Db();
        var st = new Station { Code = "S", Name = "S" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        var root = new VirtualFolder { StationId = st.Id, Name = "Musique", Path = "/Musique" };
        var classiques = new VirtualFolder { StationId = st.Id, Name = "Classiques", Path = "/Musique/Classiques", Parent = root };
        db.VirtualFolders.AddRange(root, classiques);
        var i1 = Item(st.Id, "a", "1", "/x/1.mp3");
        var i2 = Item(st.Id, "a", "2", "/y/2.mp3");
        db.MediaItems.AddRange(i1, i2);
        await db.SaveChangesAsync();
        db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = classiques.Id, MediaItemId = i2.Id });
        await db.SaveChangesAsync();

        var inClassiques = await MediaSearch.RunAsync(db, new MediaSearchRequest(st.Id, VirtualFolderId: classiques.Id));
        inClassiques.Should().ContainSingle().Which.Id.Should().Be(i2.Id);
        classiques.Path.Should().StartWith(root.Path);
    }

    [Fact]
    public void Effective_cues_prefer_manual_over_automatic_over_default()
    {
        var m = new MediaItem { DurationMs = 200_000, AutoCueInMs = 120, AutoCueOutMs = 199_000, AutoSegueMs = 190_000, ReplayGainDb = -4.5 };
        var c = m.EffectiveCues();
        c.CueInMs.Should().Be(120);
        c.CueOutMs.Should().Be(199_000);
        c.SegueMs.Should().Be(190_000);
        c.GainDb.Should().BeApproximately(-4.5f, 1e-4f);

        m.CueInMs = 0; m.SegueMs = 185_000; m.GainOverrideDb = -2;
        c = m.EffectiveCues();
        c.CueInMs.Should().Be(0);
        c.SegueMs.Should().Be(185_000);
        c.GainDb.Should().BeApproximately(-2f, 1e-4f);

        new MediaItem { DurationMs = 1000 }.EffectiveCues().CueOutMs.Should().Be(1000, "sans analyse, le cue-out est la duree");
    }

    [Fact]
    public void Search_text_normalization_strips_accents_and_punctuation()
    {
        RadioDbContext.NormalizeSearchText("Zaho de Sagazan", "La symphonie des éclairs (Live)").Should().Be("zaho de sagazan la symphonie des eclairs live");
        RadioDbContext.NormalizeSearchText(null, "  ").Should().Be("");
    }

    [Fact]
    public async Task Deleting_a_station_cascades_to_its_items()
    {
        using var db = Db();
        var st = new Station { Code = "S", Name = "S" };
        db.Stations.Add(st);
        await db.SaveChangesAsync();
        db.MediaItems.Add(Item(st.Id, "a", "b", "/m/1.mp3"));
        db.Categories.Add(new Category { StationId = st.Id, Code = "CLASSIQUES", Name = "Classiques" });
        await db.SaveChangesAsync();
        db.Stations.Remove(st);
        await db.SaveChangesAsync();
        (await db.MediaItems.CountAsync()).Should().Be(0);
        (await db.Categories.CountAsync()).Should().Be(0);
    }

    [Fact]
    public async Task Contexts_used_in_parallel_each_write_through_their_own_connection()
    {
        // L'API, l'ecrivain differe et l'automation ecrivent en meme temps. Sur une connexion partagee : « database is locked » a l'ouverture
        // d'un contexte, « nested transactions », HTTP 500 au hasard.
        int stationId;
        using (var db = Db())
        {
            var st = new Station { Code = "S", Name = "S" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
        }
        await Task.WhenAll(Enumerable.Range(0, 8).Select(w => Task.Run(async () =>
        {
            for (int i = 0; i < 25; i++)
            {
                using var db = Db();
                await using var tx = await db.Database.BeginTransactionAsync();
                db.MediaItems.Add(Item(stationId, "a", $"{w}-{i}", $"/m/{w}/{i}.mp3"));
                await db.SaveChangesAsync();
                await tx.CommitAsync();
                (await db.MediaItems.CountAsync(m => m.StationId == stationId)).Should().BeGreaterThan(i);
            }
        })));
        using (var db = Db()) (await db.MediaItems.CountAsync()).Should().Be(200);
    }

    [Fact]
    public void Production_sqlite_uses_wal_waits_for_the_write_lock_and_keeps_full_sync()
    {
        string file = Path.Combine(Path.GetTempPath(), $"radio-prod-{Guid.NewGuid():N}.db");
        string cs = $"Data Source={file};Default Timeout=12";
        try
        {
            using var db = new RadioDbContext(RadioDbOptions.Build(DbProvider.Sqlite, cs));
            db.Database.EnsureCreated();
            db.Database.OpenConnection();
            string Pragma(string name)
            {
                using var cmd = db.Database.GetDbConnection().CreateCommand();
                cmd.CommandText = "PRAGMA " + name;
                return Convert.ToString(cmd.ExecuteScalar(), System.Globalization.CultureInfo.InvariantCulture)!;
            }
            Pragma("journal_mode").Should().Be("wal");
            Pragma("busy_timeout").Should().Be("12000", "« Default Timeout » de la chaine de connexion, en millisecondes");
            Pragma("synchronous").Should().Be("2", "FULL : une ligne validee survit a une coupure de courant");
        }
        finally
        {
            SqliteConnection.ClearPool(new SqliteConnection(cs));
            foreach (string f in new[] { file, file + "-wal", file + "-shm" }) File.Delete(f);
        }
    }
}
