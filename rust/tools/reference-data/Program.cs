using System.Globalization;
using System.Text;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Infrastructure;
using Microsoft.EntityFrameworkCore.Metadata;
using Microsoft.EntityFrameworkCore.Migrations;
using MySqlConnector;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;

CultureInfo.DefaultThreadCurrentCulture = CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
string cmd = args[0];
RadioDbContext Open(string provider, string cs) => new(RadioDbOptions.Build(RadioDbOptions.ParseProvider(provider), cs));

switch (cmd)
{
    case "script":
    {
        string dir = args[1]; Directory.CreateDirectory(dir + "/mariadb");
        using var db = Open("mariadb", "Server=localhost;Database=x;User=x;Password=x");
        var migrator = db.GetService<IMigrator>();
        string prev = "0";
        foreach (string id in db.Database.GetMigrations())
        {
            File.WriteAllText($"{dir}/mariadb/{id}.sql", migrator.GenerateScript(prev, id).Replace("\r\n", "\n"));
            prev = id;
        }
        Console.WriteLine(db.GetService<IHistoryRepository>().GetCreateScript());
        using var lite = Open("sqlite", "Data Source=:memory:");
        File.WriteAllText($"{dir}/sqlite.sql", lite.Database.GenerateCreateScript().Replace("\r\n", "\n"));
        break;
    }
    case "init": { using var db = Open(args[1], args[2]); await db.InitializeSchemaAsync(); break; }
    case "fill": { using var db = Open(args[1], args[2]); await Fill.RunAsync(db); break; }
    case "read": { using var db = Open(args[1], args[2]); File.WriteAllText(args[3], await Fill.ReadAsync(db)); break; }
    case "model": { using var db = Open(args[1], args[2]); Console.WriteLine(Fill.Describe(db)); break; }
    case "tags":
        foreach (string f in Directory.EnumerateFiles(args[1]).Order(StringComparer.Ordinal))
        {
            var t = TagReader.Read(f);
            string S(object? o) => o is null ? "null" : o is string s ? "\"" + s.Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace("\r", "\\r") + "\"" : Convert.ToString(o, CultureInfo.InvariantCulture)!;
            Console.WriteLine(Path.GetFileName(f));
            foreach (var p in typeof(FileTags).GetProperties()) Console.WriteLine($"  {p.Name} = {S(p.GetValue(t))}");
        }
        break;
    case "tagwrite":
    {
        using var f = TagLib.File.Create(args[1]);
        var t = f.Tag;
        t.Title = "Été à la mer — n° 2"; t.Performers = new[] { "Zoé Ünal", "Le Chœur" }; t.AlbumArtists = new[] { "Zoé Ünal" }; t.Album = "Hiver";
        t.Composers = new[] { "Ève Noël", "Ł. Żak" }; t.Genres = new[] { "Chanson", "Pop" }; t.Year = 2021; t.BeatsPerMinute = 98; t.Comment = "Ligne 1\nLigne 2 : ça passe";
        try { t.ISRC = "fr-ab1-21-00042"; } catch (Exception) { }
        try { t.Publisher = "Maison d'édition"; } catch (Exception) { }
        try { t.InitialKey = "Am"; } catch (Exception) { }
        f.Save();
        break;
    }
    case "hash":
        foreach (string line in File.ReadAllLines(args[1])) Console.WriteLine(line + "\t" + RadioDbContext.NormalizeSearchText(line) + "\t" + RadioDbContext.HashPath(line));
        break;
    default: throw new ArgumentException(cmd);
}

/// <summary>Lignes de chaque table : defauts, tout rempli, valeurs limites ; et lecture par EF en texte canonique.</summary>
static class Fill
{
    static List<IEntityType> Ordered(RadioDbContext db)
    {
        var all = db.Model.GetEntityTypes().Where(e => !e.IsOwned()).OrderBy(e => e.GetTableName(), StringComparer.Ordinal).ToList();
        var done = new List<IEntityType>();
        while (done.Count < all.Count)
            foreach (var e in all)
                if (!done.Contains(e) && e.GetForeignKeys().All(f => f.PrincipalEntityType == e || done.Contains(f.PrincipalEntityType))) done.Add(e);
        return done;
    }

    public static async Task RunAsync(RadioDbContext db)
    {
        bool sqlite = !db.IsMySql;
        foreach (var e in Ordered(db))
        {
            for (int row = 1; row <= 3; row++)
            {
                object o = Activator.CreateInstance(e.ClrType)!;
                var entry = db.Entry(o);
                foreach (var p in e.GetProperties()) Set(e, p, o, row, sqlite);
                foreach (var nav in e.GetNavigations().Where(n => n.TargetEntityType.IsOwned()))
                {
                    object owned = Activator.CreateInstance(nav.TargetEntityType.ClrType)!;
                    foreach (var p in nav.TargetEntityType.GetProperties().Where(p => !p.IsShadowProperty())) Set(nav.TargetEntityType, p, owned, row, sqlite);
                    nav.PropertyInfo!.SetValue(o, owned);
                }
                db.Add(o);
                await db.SaveChangesAsync();
                db.ChangeTracker.Clear();
            }
        }
    }

    static void Set(IEntityType e, IProperty p, object o, int row, bool sqlite)
    {
        var info = p.PropertyInfo; if (info is null) return;
        var fk = p.GetContainingForeignKeys().FirstOrDefault(f => !f.IsOwnership);
        var type = Nullable.GetUnderlyingType(info.PropertyType) ?? info.PropertyType;
        bool nullable = p.IsNullable;
        if (fk is not null || p.IsPrimaryKey())
        {
            if (nullable && row == 1) return;
            info.SetValue(o, type == typeof(string) ? "cle-" + row : Convert.ChangeType(fk is not null && fk.PrincipalEntityType == e ? row - 1 : row, type));
            return;
        }
        int seed = Math.Abs(p.Name.Aggregate(7, (a, c) => a * 31 + c)) % 900;
        if (row == 1)
        {
            // Defauts du C#, sauf les dates « maintenant » et les textes d'un index unique.
            if (type == typeof(DateTime) && !nullable) info.SetValue(o, new DateTime(2026, 1, 2, 3, 4, 5, DateTimeKind.Utc));
            if (p.IsIndex() && type == typeof(string) && !nullable) info.SetValue(o, "defaut");
            return;
        }
        int max = p.GetMaxLength() ?? 5000;
        object v = type switch
        {
            _ when type == typeof(string) => row == 2 ? Cut($"Été « {p.Name} » {row}", max) : new string('é', Math.Min(max, 300) - 1) + "ß",
            _ when type == typeof(int) => row == 2 ? seed : -seed - 1,
            _ when type == typeof(long) => row == 2 ? 5_000_000_000L + seed : -seed - 1L,
            _ when type == typeof(bool) => row == 2,
            _ when type == typeof(float) => row == 2 ? -12.5f + seed / 7f : 0.1f,
            _ when type == typeof(double) => row == 2 ? -14.123456789012345 + seed : 1e-7,
            _ when type == typeof(DateTime) => row == 2 ? new DateTime(2026, 7, 14, 21, 30, 15, DateTimeKind.Utc).AddTicks(1_234_560 + (sqlite ? 7 : 0)) : new DateTime(1999, 12, 31, 23, 59, 59, DateTimeKind.Unspecified).AddMilliseconds(500),
            _ when type == typeof(DateOnly) => row == 2 ? new DateOnly(2026, 2, 28) : new DateOnly(2000, 2, 29),
            _ when type == typeof(Guid) => row == 2 ? Guid.Parse("a1b2c3d4-e5f6-4789-abcd-ef0123456789") : Guid.Empty,
            _ when type == typeof(byte[]) => row == 2 ? Enumerable.Range(0, 256).Select(i => (byte)i).ToArray() : Array.Empty<byte>(),
            _ when type.IsEnum => Enum.GetValues(type).GetValue(row == 2 ? Enum.GetValues(type).Length - 1 : 0)!,
            _ => throw new NotSupportedException(type.Name),
        };
        info.SetValue(o, v);
    }

    static string Cut(string s, int max) => s.Length > max ? s[..max] : s;

    static string Text(object? v) => v switch
    {
        null => "null",
        string s => "\"" + s + "\"",
        bool b => b ? "true" : "false",
        DateTime d => d.ToString("yyyy-MM-dd'T'HH:mm:ss.fffffff"),
        DateOnly d => d.ToString("yyyy-MM-dd"),
        byte[] b => "x" + Convert.ToHexString(b),
        Enum en => Convert.ToInt64(en).ToString(),
        float f => ((double)f).ToString("R"),
        double d => d.ToString("R"),
        Guid g => g.ToString("D"),
        _ => Convert.ToString(v, CultureInfo.InvariantCulture)!,
    };

    static List<T> Load<T>(RadioDbContext db) where T : class => db.Set<T>().AsNoTracking().IgnoreAutoIncludes().ToList();

    public static Task<string> ReadAsync(RadioDbContext db)
    {
        var sb = new StringBuilder();
        foreach (var e in db.Model.GetEntityTypes().Where(e => !e.IsOwned()).OrderBy(e => e.GetTableName(), StringComparer.Ordinal))
        {
            var rows = (System.Collections.IEnumerable)typeof(Fill).GetMethod("Load", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)!.MakeGenericMethod(e.ClrType).Invoke(null, new object[] { db })!;
            var lines = new List<string>();
            foreach (object o in rows)
            {
                var cols = e.GetProperties().Where(p => p.PropertyInfo is not null).Select(p => (p.GetColumnName(), Text(p.PropertyInfo!.GetValue(o)))).ToList();
                foreach (var nav in e.GetNavigations().Where(n => n.TargetEntityType.IsOwned()))
                {
                    object? owned = nav.PropertyInfo!.GetValue(o);
                    if (owned is null) { cols.Add((nav.Name, "ABSENT")); continue; }
                    foreach (var p in nav.TargetEntityType.GetProperties().Where(p => !p.IsShadowProperty()))
                        cols.Add((p.GetColumnName(StoreObjectIdentifier.Table(e.GetTableName()!, null))!, Text(p.PropertyInfo!.GetValue(owned))));
                }
                lines.Add(string.Join("\n", cols.OrderBy(c => c.Item1, StringComparer.Ordinal).Select(c => $"  {c.Item1} = {c.Item2}")));
            }
            string key = string.Join(",", e.FindPrimaryKey()!.Properties.Select(p => p.GetColumnName()));
            sb.Append($"[{e.GetTableName()}] cle={key}\n");
            foreach (string l in lines.Order(StringComparer.Ordinal)) sb.Append(l).Append("\n  --\n");
        }
        return Task.FromResult(sb.ToString());
    }

    public static string Describe(RadioDbContext db)
    {
        var sb = new StringBuilder();
        foreach (var e in Ordered(db))
        {
            sb.AppendLine($"{e.ClrType.Name} -> {e.GetTableName()}");
            foreach (var p in e.GetProperties()) sb.AppendLine($"    {p.Name} : {p.GetColumnType()} {(p.IsNullable ? "null" : "")} {p.ValueGenerated} conv={p.GetTypeMapping().Converter?.GetType().Name}");
        }
        return sb.ToString();
    }
}
