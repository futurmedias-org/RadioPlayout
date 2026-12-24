using System.Diagnostics;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Server.Tests;

/// <summary>
/// Exigence : demarrage &lt; 5 s avec 50 000 titres et recherche instantanee. On mesure ici la part "base" :
/// requetes de demarrage (compteurs, categories, premiere page) et recherche sur 50 000 lignes SQLite (fichier).
/// MariaDB avec FULLTEXT est plus rapide encore ; SQLite est le plancher.
/// </summary>
[Trait("Category", "Perf")]
public sealed class PerfTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly string _file = Path.Combine(Path.GetTempPath(), $"radio-perf-{Guid.NewGuid():N}.db");

    public PerfTests(ITestOutputHelper output) => _out = output;

    public void Dispose()
    {
        SqliteConnection.ClearAllPools();
        try { File.Delete(_file); } catch (Exception) { }
    }

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.Sqlite, $"Data Source={_file}"));

    [Fact]
    public async Task Startup_queries_and_search_stay_fast_with_50k_items()
    {
        const int n = 50_000;
        int stationId;
        using (var db = Db())
        {
            await db.Database.EnsureCreatedAsync();
            var st = new Station { Code = "PERF", Name = "Perf" };
            db.Stations.Add(st);
            for (int i = 0; i < 12; i++) db.Categories.Add(new Category { Station = st, Code = "C" + i, Name = "Cat " + i });
            await db.SaveChangesAsync();
            stationId = st.Id;
        }

        // Insertion brute (le scan reel ecrit par lots via EF ; ici on veut juste le volume).
        var swInsert = Stopwatch.StartNew();
        using (var conn = new SqliteConnection($"Data Source={_file}"))
        {
            await conn.OpenAsync();
            using var tx = conn.BeginTransaction();
            using var cmd = conn.CreateCommand();
            cmd.Transaction = tx;
            cmd.CommandText = """
                INSERT INTO MediaItems (StationId, Kind, FilePath, FilePathHash, FileSize, FileModifiedAt, IsMissing, IsEnabled, Title, Artist, Album, Year, SearchText, DurationMs, AddedAt, UpdatedAt, PlayCount, CategoryId, WaveformMsPerColumn, DaypartHoursMask, DaypartDaysMask)
                VALUES ($s, 0, $p, $h, 1000, '2026-01-01', 0, 1, $t, $a, $al, $y, $st, 180000, '2026-01-01', '2026-01-01', 0, $c, 20, 0, 0)
                """;
            var ps = cmd.Parameters.Add("$s", SqliteType.Integer); ps.Value = stationId;
            var pp = cmd.Parameters.Add("$p", SqliteType.Text);
            var ph = cmd.Parameters.Add("$h", SqliteType.Text);
            var pt = cmd.Parameters.Add("$t", SqliteType.Text);
            var pa = cmd.Parameters.Add("$a", SqliteType.Text);
            var pal = cmd.Parameters.Add("$al", SqliteType.Text);
            var py = cmd.Parameters.Add("$y", SqliteType.Integer);
            var pst = cmd.Parameters.Add("$st", SqliteType.Text);
            var pc = cmd.Parameters.Add("$c", SqliteType.Integer);
            string[] artists = { "Angèle", "Stromae", "Dua Lipa", "Daft Punk", "Clara Luciani", "The Weeknd", "Zaho de Sagazan", "Harry Styles", "Aya Nakamura", "Eddy de Pretto" };
            for (int i = 0; i < n; i++)
            {
                string artist = artists[i % artists.Length];
                string title = $"Titre {i} {(i % 7 == 0 ? "éclairs" : "chanson")}";
                string path = $"/music/{i / 1000}/{i}.flac";
                pp.Value = path; ph.Value = RadioDbContext.HashPath(path); pt.Value = title; pa.Value = artist; pal.Value = "Album " + i % 500;
                py.Value = 1980 + i % 45; pst.Value = RadioDbContext.NormalizeSearchText(artist, title); pc.Value = 1 + i % 12;
                await cmd.ExecuteNonQueryAsync();
            }
            tx.Commit();
        }
        _out.WriteLine($"insertion {n} lignes : {swInsert.ElapsedMilliseconds} ms");

        // "Demarrage" : nouveau contexte a froid, compteurs + categories + premiere page.
        var swStart = Stopwatch.StartNew();
        using (var db = Db())
        {
            int total = await db.MediaItems.CountAsync(m => m.StationId == stationId && !m.IsMissing);
            var cats = await db.Categories.Where(c => c.StationId == stationId).ToListAsync();
            var page = await MediaSearch.RunAsync(db, new MediaSearchRequest(stationId, Take: 200));
            total.Should().Be(n);
            cats.Should().HaveCount(12);
            page.Should().HaveCount(200);
        }
        _out.WriteLine($"demarrage (count + categories + page 200) : {swStart.ElapsedMilliseconds} ms");
        swStart.ElapsedMilliseconds.Should().BeLessThan(2000);

        using (var db = Db())
        {
            var sw = Stopwatch.StartNew();
            var hits = await MediaSearch.RunAsync(db, new MediaSearchRequest(stationId, "zaho eclairs", Take: 50));
            _out.WriteLine($"recherche texte (LIKE, 2 mots) : {sw.ElapsedMilliseconds} ms, {hits.Count} resultats");
            hits.Should().NotBeEmpty();
            sw.ElapsedMilliseconds.Should().BeLessThan(500);

            sw.Restart();
            var byYear = await MediaSearch.RunAsync(db, new MediaSearchRequest(stationId, YearFrom: 1990, YearTo: 1995, CategoryId: 3, OrderBy: "year", Take: 100));
            _out.WriteLine($"filtre annee + categorie : {sw.ElapsedMilliseconds} ms, {byYear.Count} resultats");
            byYear.Should().NotBeEmpty();
            sw.ElapsedMilliseconds.Should().BeLessThan(500);
        }
    }
}
