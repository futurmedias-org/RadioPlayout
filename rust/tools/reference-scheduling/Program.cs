using System.Diagnostics;
using System.Globalization;
using System.IO.Compression;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

/// <summary>
/// Écrit les journées de référence : chaque scénario remplit une base SQLite, puis le vrai Radio.Server.Core programme, génère, modifie, charge et joue ses heures (graines et
/// horloge fixées). Le fichier (texte compressé, à lire avec « zcat ») contient la base de départ, les opérations, leur résultat et tout ce qu'elles ont changé ;
/// les tests Rust refont les mêmes opérations sur la même base.
/// <para>« dotnet run -c Release -- bench » mesure la génération d'une journée.</para>
/// <para>« dotnet run -c Release -- hasard dossier 100 160 » écrit d'autres journées, une par graine : le test Rust « extra » les rejoue (RADIO_REFERENCE_EXTRA=dossier).</para>
/// </summary>
internal static class Program
{
    private sealed record Case(string Name, ulong Seed, string[] Zones, DateTime Start, int Hours, int Edits, int Ticks);

    private static readonly Case[] Scenarios =
    [
        new("paris-printemps", 1, ["Europe/Paris", "America/New_York"], Utc(2031, 3, 29, 22), 26, 40, 14), // la nuit où 2 h n'existe pas
        new("paris-automne", 2, ["Europe/Paris"], Utc(2031, 10, 25, 21), 26, 40, 20),                      // la nuit où 2 h passe deux fois
        new("new-york", 3, ["America/New_York", "Europe/Paris"], Utc(2031, 3, 9, 3), 24, 40, 14),
        new("inde", 4, ["Asia/Kolkata"], Utc(2031, 6, 2, 18), 24, 45, 20),                                 // des heures locales à la demie
        new("sydney", 5, ["Australia/Sydney", "UTC"], Utc(2031, 4, 5, 12), 24, 40, 14),
        new("mois", 6, ["Europe/Paris"], Utc(2031, 7, 31, 20), 24, 50, 20),
        new("edition", 7, ["Europe/Paris"], Utc(2031, 5, 12, 4), 14, 160, 0),
        new("antenne", 8, ["Europe/Paris"], Utc(2031, 5, 16, 4), 24, 5, 70),
        new("antenne-2", 9, ["Europe/London"], Utc(2031, 9, 1, 10), 20, 5, 70),
        new("reunion", 10, ["Indian/Reunion", "Europe/Paris"], Utc(2031, 12, 31, 12), 24, 60, 16),
    ];

    private static DateTime Utc(int y, int mo, int d, int h) => new(y, mo, d, h, 0, 0, DateTimeKind.Utc);

    private static async Task Main(string[] args)
    {
        // Le serveur tourne en culture invariante.
        CultureInfo.DefaultThreadCurrentCulture = CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        if (args is ["bench", ..])
        {
            await Bench();
            return;
        }
        if (args is ["hasard", var extra, var first, var last])
        {
            for (ulong seed = ulong.Parse(first, CultureInfo.InvariantCulture); seed <= ulong.Parse(last, CultureInfo.InvariantCulture); seed++) await Write(extra, Random(seed));
            return;
        }
        string dir = args.Length > 0 ? args[0] : "../../crates/radio-server-core/tests/golden/scheduling";
        foreach (var s in Scenarios.Where(s => args.Length < 2 || args.Skip(1).Contains(s.Name))) await Write(dir, s);
    }

    private static async Task Write(string dir, Case s)
    {
        Directory.CreateDirectory(dir);
        var sw = Stopwatch.StartNew();
        var text = new StringBuilder();
        var (steps, ops) = await Record(s.Seed, s.Zones, s.Start, s.Hours, s.Edits, s.Ticks, text);
        await using (var file = File.Create(Path.Combine(dir, s.Name + ".gz")))
        await using (var gz = new GZipStream(file, CompressionLevel.SmallestSize))
            await gz.WriteAsync(Encoding.UTF8.GetBytes(text.ToString()));
        Console.WriteLine($"{s.Name} : {steps} opérations, {text.Length / 1024} Kio, {sw.ElapsedMilliseconds} ms ; {ops}");
    }

    /// <summary>Une journée au hasard de sa graine : fuseaux, début (souvent une nuit de changement d'heure) et nombre d'opérations.</summary>
    private static Case Random(ulong seed)
    {
        var r = new Rng(seed);
        string[] zones = ["Europe/Paris", "Europe/London", "America/New_York", "Asia/Kolkata", "Australia/Sydney", "Australia/Lord_Howe", "America/Sao_Paulo", "UTC"];
        DateTime[] starts = [Utc(2031, 3, 29, 20), Utc(2031, 10, 25, 20), Utc(2031, 3, 8, 20), Utc(2031, 11, 1, 22), Utc(2031, 4, 5, 8), Utc(2031, 10, 4, 10), Utc(2032, 2, 28, 18), Utc(2031, 6, 10, 0)];
        string first = zones[r.Below(zones.Length)], second = zones[r.Below(zones.Length)];
        return new($"hasard-{seed}", seed, r.One(2) ? [first] : [first, second], starts[r.Below(starts.Length)].AddHours(r.Below(5)), 14 + r.Below(14), 10 + r.Below(80), r.Below(50));
    }

    private static async Task<(int Steps, string Ops)> Record(ulong seed, string[] zones, DateTime start, int hours, int edits, int ticks, StringBuilder text)
    {
        string folder = Directory.CreateTempSubdirectory("reference-scheduling").FullName;
        try
        {
            string connection = $"Data Source={Path.Combine(folder, "radio.db")}";
            var options = new DbContextOptionsBuilder<RadioDbContext>().UseSqlite(connection).Options;
            RadioDbContext Db() => new(options);
            var r = new Rng(seed);
            List<StationWorld> stations;
            using (var db = Db())
            {
                await db.InitializeSchemaAsync();
                stations = World.Build(db, r, zones, start);
            }
            foreach (var sql in World.Dump(connection)) text.Append("D ").Append(sql).Append('\n');
            await using var script = new Script(Db, Path.Combine(folder, "voix"));
            await script.StartAsync(stations.Select(s => s.Id));
            await new Scenario(script, r, stations, start).Run(hours, edits, ticks);
            foreach (var line in script.Lines) text.Append(line).Append('\n');
            var count = script.Lines.Where(l => l.StartsWith("> ", StringComparison.Ordinal)).GroupBy(l => l.Split(' ')[1]).OrderBy(g => g.Key).Select(g => $"{g.Key} {g.Count()}");
            var refused = script.Lines.Where(l => l.StartsWith("! ", StringComparison.Ordinal)).Count();
            return (script.Steps, string.Join(", ", count) + $", refus {refused}");
        }
        finally
        {
            Microsoft.Data.Sqlite.SqliteConnection.ClearAllPools();
            Directory.Delete(folder, true);
        }
    }

    /// <summary>Une journée de 24 h, toutes les listes, sur la base « edition » agrandie (le test Rust « timings » fait la même).</summary>
    private static async Task Bench()
    {
        string folder = Directory.CreateTempSubdirectory("reference-scheduling").FullName;
        string connection = $"Data Source={Path.Combine(folder, "radio.db")}";
        var options = new DbContextOptionsBuilder<RadioDbContext>().UseSqlite(connection).Options;
        RadioDbContext Db() => new(options);
        var r = new Rng(7);
        var start = Utc(2031, 5, 12, 4);
        List<StationWorld> stations;
        using (var db = Db())
        {
            await db.InitializeSchemaAsync();
            stations = World.Build(db, r, ["Europe/Paris"], start);
        }
        await using (var script = new Script(Db, Path.Combine(folder, "voix")))
        {
            await script.StartAsync([1]);
            await new Scenario(script, r, stations, start).Programming();
        }
        await Copies.Multiply(Db, 60);
        if (Environment.GetEnvironmentVariable("RADIO_REF_BENCH_DB") is { Length: > 0 } copy)
        {
            using var db = Db();
            await db.Database.ExecuteSqlRawAsync("PRAGMA wal_checkpoint(TRUNCATE)");
            File.Copy(Path.Combine(folder, "radio.db"), copy, true);
        }
        var svc = new SchedulingService(Db);
        for (int i = 0; i < 6; i++)
        {
            var sw = Stopwatch.StartNew();
            var report = await svc.GenerateAsync(1, start, start.AddDays(1), new GenerationOptions(Seed: 42, AllLists: true));
            Console.WriteLine($"journée {i} : {sw.ElapsedMilliseconds} ms, {report.Entries} éléments");
        }
        Directory.Delete(folder, true);
    }
}

internal static class Copies
{
    /// <summary>Une grande médiathèque : chaque titre recopié sous d'autres noms.</summary>
    public static async Task Multiply(Func<RadioDbContext> open, int times)
    {
        for (int i = 1; i < times; i++)
        {
            using var db = open();
            foreach (var m in await db.MediaItems.AsNoTracking().Where(m => m.Id <= 200 && m.Kind == ItemKind.Music).ToListAsync())
            {
                m.Id = 0;
                m.Title += " " + i.ToString(CultureInfo.InvariantCulture);
                m.Artist += " " + (i % 9).ToString(CultureInfo.InvariantCulture);
                m.FilePath += "." + i.ToString(CultureInfo.InvariantCulture);
                m.FilePathHash = RadioDbContext.HashPath(m.FilePath);
                db.MediaItems.Add(m);
            }
            await db.SaveChangesAsync();
        }
    }
}
