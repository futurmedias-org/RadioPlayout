using System.Globalization;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.RegularExpressions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;

/// <summary>
/// Un scénario rejouable : chaque opération est écrite (nom, arguments JSON), exécutée par le vrai cœur C#, puis suivie de son résultat et de tout ce qu'elle a changé
/// dans la base et dans les playlists.
/// </summary>
internal sealed class Script : IAsyncDisposable
{
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web) { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
    public static string Json(object? v) => JsonSerializer.Serialize(v, Options);

    private readonly Func<RadioDbContext> _db;
    private readonly string _voices;
    private readonly DurableWriter _writer;
    private readonly State _state = new();
    private readonly List<string> _lines = [];
    public readonly List<PlaylistStore> Stores = [];
    public readonly SchedulingService Svc;
    public readonly LogLoader Loader;
    public readonly VoiceTrackService Voices;
    public int Steps { get; private set; }

    public Script(Func<RadioDbContext> db, string voices)
    {
        (_db, _voices) = (db, voices);
        _writer = new DurableWriter(db, interval: TimeSpan.FromMilliseconds(5));
        Svc = new SchedulingService(db);
        Loader = new LogLoader(db, null, i => _lines.Add("i " + Mask($"{i.Kind}|{i.Message}|{i.EntryId}")), Svc);
        Voices = new VoiceTrackService(db, voices);
    }

    public async Task StartAsync(IEnumerable<int> stations)
    {
        foreach (int id in stations)
        {
            var store = new PlaylistStore(id, _db, _writer);
            await store.LoadAsync();
            Stores.Add(store);
        }
        using var db = _db();
        _ = _state.Changes(db, Stores).Count();
    }

    public IReadOnlyList<string> Lines => _lines;
    public RadioDbContext Db() => _db();
    public PlaylistStore Store(int station) => Stores[station - 1];
    public async ValueTask DisposeAsync() => await _writer.DisposeAsync();

    /// <summary>Les textes « le 25/12 à 18:03 » datent de la vraie horloge, les voix sont dans un dossier jetable, le dossier est absolu.</summary>
    private string Mask(string line)
    {
        line = line.Replace(_voices, "$VOIX");
        for (int d = -1; d <= 1; d++)
        {
            string day = Regex.Escape(DateTime.UtcNow.AddDays(d).ToString("dd/MM", CultureInfo.InvariantCulture));
            line = Regex.Replace(line, $@"le {day} (à|\\u00E0) \d\d:\d\d", "le <maintenant>");
        }
        line = Regex.Replace(line, @"\b20\d\d-\d\d-\d\d \d\d:\d\d:\d\dZ", m => string.CompareOrdinal(m.Value, "2031") < 0 ? "<maintenant>" : m.Value);
        line = Regex.Replace(line, "\"(generatedAtUtc|editedAtUtc|updatedAtUtc)\":\"[^\"]*\"", "\"$1\":\"*\"");
        line = Regex.Replace(line, "\"elapsedSeconds\":[^,]*", "\"elapsedSeconds\":0");
        return line.Replace("\n", "\\n");
    }

    public async Task<T?> Do<T>(string name, object args, Func<Task<T>> run)
    {
        Steps++;
        _lines.Add($"> {name} {Mask(Json(args))}");
        T? result = default;
        try
        {
            result = await run();
            _lines.Add("= " + Mask(result is string s ? s : Json(result)));
        }
        catch (Exception ex)
        {
            string type = ex switch
            {
                GenerationBusyException => "busy",
                ScreenMoveCutException => "cut",
                LoadedHourFreeException => "loadedfree",
                KeyNotFoundException => "notfound",
                ArgumentException or FormatException => "argument",
                InvalidOperationException => "invalid",
                _ => ex.GetType().Name,
            };
            _lines.Add($"! {type} {Mask(ex.Message)}");
            if (type.EndsWith("Exception", StringComparison.Ordinal)) Console.WriteLine($"  {name} : {ex}");
        }
        foreach (var store in Stores)
            if (!await store.FlushAsync(TimeSpan.FromSeconds(20))) throw new InvalidOperationException("playlist non écrite");
        using var db = _db();
        foreach (var line in _state.Changes(db, Stores)) _lines.Add(Mask(line));
        return result;
    }

    public Task Sql(string sql) => Do("sql", new { sql }, async () =>
    {
        using var db = _db();
        return await db.Database.ExecuteSqlRawAsync(sql.Replace("{", "{{").Replace("}", "}}"));
    });

    /// <summary>Un fichier WAV de silence (16 bits, mono, 8 kHz), refait à l'identique en Rust.</summary>
    public static byte[] Wav(int ms)
    {
        int size = ms * 8 * 2;
        using var s = new MemoryStream();
        using var w = new BinaryWriter(s);
        w.Write("RIFF"u8);
        w.Write(36 + size);
        w.Write("WAVEfmt "u8);
        w.Write(16);
        w.Write((short)1);
        w.Write((short)1);
        w.Write(8000);
        w.Write(16000);
        w.Write((short)2);
        w.Write((short)16);
        w.Write("data"u8);
        w.Write(size);
        w.Write(new byte[size]);
        return s.ToArray();
    }
}
