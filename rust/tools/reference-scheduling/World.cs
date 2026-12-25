using System.Globalization;
using System.Text;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Metadata;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;

/// <summary>Tirage xorshift64 : la même graine donne toujours la même base et le même scénario.</summary>
internal sealed class Rng(ulong seed)
{
    private ulong _s = seed * 0x9E3779B97F4A7C15UL + 0x1234567;
    public ulong Next()
    {
        _s ^= _s << 13;
        _s ^= _s >> 7;
        _s ^= _s << 17;
        return _s;
    }
    public int Below(int n) => (int)((Next() >> 11) % (ulong)n);
    public bool One(int n) => Below(n) == 0;
    public int Range(int from, int to) => from + Below(to - from + 1);
    public T Pick<T>(params T[] values) => values[Below(values.Length)];
    public T Of<T>(IReadOnlyList<T> values) => values[Below(values.Count)];
    public int? Maybe(int oneIn, int from, int to) => One(oneIn) ? Range(from, to) : null;
}

/// <summary>Une station et ses éléments, tels que le scénario les connaît.</summary>
internal sealed class StationWorld
{
    public int Id;
    public required string TimeZone;
    public int Mus, Gold, Slow, Jin, Pub, Inf, Vt, Cmd;
    public List<int> Folders = [];
    public List<long> Music = [], Jingles = [], Spots = [], News = [], Others = [];
    public List<string> Genres = [];
    public List<int> Templates = [], Clocks = [];
    public List<(int Id, string Code, int Clock)> Screens = [];
}

/// <summary>Bibliothèque, historique et événements de départ ; la programmation, elle, est faite par le scénario.</summary>
internal static class World
{
    private static readonly string[] Artists =
    [
        "Étienne Daho", "Daft Punk", "AC/DC", "The Beatles", "Beatles", "Björk", "P!nk", "Stromae", "Angèle", "Zaz", "M83", "Air", "Noir Désir", "Téléphone", "Indochine", "Queen",
        "Queen feat. David Bowie", "David Bowie", "Simon & Garfunkel", "Earth, Wind & Fire", "Œil de Lynx", "ŒIL DE LYNX", "Phoenix", "Justice", "Cassius", "Moby", "U2", "Prince", "Sade",
        "Dido", "Coldplay", "Muse", "Gorillaz", "Blur", "Oasis", "Pulp", "Suède", "Air ", "l'Impératrice", "L’Impératrice", "Polo & Pan", "Ben l'Oncle Soul", "", "İstanbul", "Straße",
    ];
    private static readonly string[] Words = ["Été", "Nuit", "Love", "Song", "Soleil", "Bleu", "Danse", "Rêve", "Retour", "Ville", "Cœur", "Feu", "Hiver", "Train", "Mer", "Lune"];
    public static readonly string[] Genres = ["Pop", "Rock", "Électro", "Jazz", "pop"];
    public static readonly string[] Moods = ["Calme", "Joyeux", "Pop", "Sombre"];

    public static List<StationWorld> Build(RadioDbContext db, Rng r, IReadOnlyList<string> zones, DateTime start)
    {
        var stations = new List<StationWorld>();
        foreach (var zone in zones)
        {
            var st = new Station { Code = "ST" + (stations.Count + 1).ToString(CultureInfo.InvariantCulture), Name = "Station " + zone, TimeZone = zone };
            db.Stations.Add(st);
            db.SaveChanges();
            stations.Add(Fill(db, r, st, start));
        }
        return stations;
    }

    private static StationWorld Fill(RadioDbContext db, Rng r, Station st, DateTime start)
    {
        var w = new StationWorld { Id = st.Id, TimeZone = st.TimeZone };
        int Cat(string code, ItemKind kind)
        {
            var c = new Category { StationId = st.Id, Code = code, Name = "Catégorie " + code, Kind = kind };
            db.Categories.Add(c);
            db.SaveChanges();
            return c.Id;
        }
        (w.Mus, w.Gold, w.Slow) = (Cat("MUS", ItemKind.Music), Cat("GOLD", ItemKind.Music), Cat("SLOW", ItemKind.Music));
        (w.Jin, w.Pub, w.Inf, w.Vt, w.Cmd) = (Cat("JIN", ItemKind.Jingle), Cat("PUB", ItemKind.Ad), Cat("INF", ItemKind.News), Cat("VT", ItemKind.Voicetrack), Cat("CMD", ItemKind.Command));
        foreach (var name in new[] { "Été", "Nuit" })
        {
            var f = new VirtualFolder { StationId = st.Id, Name = name, Path = "/" + name };
            db.VirtualFolders.Add(f);
            db.SaveChanges();
            w.Folders.Add(f.Id);
        }
        int n = 0;
        long Add(ItemKind kind, int? cat, string artist, string title, int ms, Action<MediaItem>? more = null)
        {
            string path = kind switch
            {
                ItemKind.Stream => $"http://flux.exemple/{st.Id}/{n}",
                ItemKind.Command => "command:PlayNext",
                _ => $"/m/{st.Id}/{n:D4}.flac",
            };
            n++;
            var m = new MediaItem
            {
                StationId = st.Id,
                CategoryId = cat,
                Kind = kind,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(kind == ItemKind.Command ? path + n.ToString(CultureInfo.InvariantCulture) : path),
                Title = title,
                Artist = artist,
                DurationMs = ms,
                SearchText = "x",
                AddedAt = new DateTime(2031, 2, 3, 10, 0, 0, DateTimeKind.Utc),
            };
            more?.Invoke(m);
            db.MediaItems.Add(m);
            db.SaveChanges();
            return m.Id;
        }

        int music = r.Range(90, 230);
        for (int i = 0; i < music; i++)
        {
            int ms = r.Range(125, 330) * 1000 + r.Below(1000);
            string artist = r.Of(Artists), title = $"{r.Of(Words)} {r.Of(Words)}" + (r.One(3) ? "" : " " + i.ToString(CultureInfo.InvariantCulture)) + (r.One(20) ? " (Live)" : "") + (r.One(25) ? " [Radio Edit]" : "");
            int cat = r.Pick(w.Mus, w.Mus, w.Mus, w.Gold, w.Slow);
            w.Music.Add(Add(ItemKind.Music, r.One(60) ? null : cat, artist, title, ms, m =>
            {
                m.Album = r.One(4) ? null : "Album " + r.Below(25).ToString(CultureInfo.InvariantCulture);
                m.Year = r.One(6) ? null : r.Range(1965, 2030);
                m.Genre = r.One(6) ? null : r.Of(Genres);
                m.Mood = r.One(5) ? null : r.Of(Moods);
                m.Energy = r.One(8) ? null : r.Range(1, 10);
                m.AutoCueInMs = r.Maybe(3, 0, 900);
                m.AutoCueOutMs = r.One(4) ? null : ms - r.Below(3000);
                m.AutoSegueMs = r.One(4) ? null : ms - r.Range(1000, 9000);
                m.CueInMs = r.Maybe(12, 0, 4000);
                m.CueOutMs = r.One(15) ? ms - r.Below(20_000) : null;
                m.SegueMs = r.One(12) ? ms - r.Below(15_000) : null;
                m.IntroEndMs = r.Maybe(3, 1000, 25_000);
                m.OutroStartMs = r.One(5) ? ms - r.Range(2000, 20_000) : null;
                m.FadeOutMs = r.Maybe(6, 0, 8000);
                m.FadeInMs = r.Maybe(15, 0, 2000);
                m.ReplayGainDb = r.One(3) ? r.Range(-90, 30) / 8.0 : null;
                m.LoudnessLufs = r.One(3) ? -r.Range(40, 180) / 8.0 : null;
                m.GainOverrideDb = r.One(12) ? r.Range(-24, 24) / 4.0 : null;
                m.IsEnabled = !r.One(40);
                m.IsMissing = r.One(40);
                if (r.One(15)) m.DaypartHoursMask = (1 << r.Below(24)) | (1 << r.Below(24)) | 0xFF;
                if (r.One(15)) m.DaypartDaysMask = r.Range(1, 127);
                if (r.One(15)) m.WeekMask = string.Concat(Enumerable.Range(0, 168).Select(_ => r.One(4) ? '0' : '1'));
                if (r.One(20)) m.StartDate = start.Date.AddDays(r.Range(-2, 2));
                if (r.One(20)) m.EndDate = start.Date.AddDays(r.Range(-1, 3)).AddHours(r.Below(24));
                m.LastPlayedAt = r.One(3) ? start.AddMinutes(-r.Range(1, 6000)) : null;
                m.PlayCount = r.Below(30);
            }));
        }
        for (int i = 0; i < 6; i++) w.Jingles.Add(Add(ItemKind.Jingle, w.Jin, "", $"Jingle {i}", r.Range(2000, 9000)));
        int spots = r.Range(5, 12);
        for (int i = 0; i < spots; i++) w.Spots.Add(Add(ItemKind.Ad, w.Pub, r.One(2) ? "Annonceur" : "", $"Spot n°{i}", r.Range(10, 45) * 1000 + r.Below(500), m => m.EndDate = r.One(10) ? start.AddDays(1) : null));
        for (int i = 0; i < 2; i++) w.News.Add(Add(ItemKind.News, w.Inf, "Rédaction", $"Journal {i}", r.Range(60, 240) * 1000));
        w.Others.Add(Add(ItemKind.Stream, w.Inf, "", "Direct du stade", 300_000));
        w.Others.Add(Add(ItemKind.Command, w.Cmd, "", "Passer au suivant", 0));
        w.Others.Add(Add(ItemKind.Voicetrack, w.Vt, "Animateur", "Voix du soir", 12_500, m => m.SegueMs = 11_000));
        w.Others.Add(Add(ItemKind.Voicetrack, w.Vt, "Animateur", "Voix du matin", 7_250));
        w.Others.Add(Add(ItemKind.Bed, null, "", "Tapis", 60_000, m => (m.LoopInMs, m.LoopOutMs) = (1000, 59_000)));

        foreach (var id in w.Music)
        {
            if (r.One(6)) db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = w.Folders[0], MediaItemId = id });
            if (r.One(8)) db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = w.Folders[1], MediaItemId = id });
        }
        db.SaveChanges();
        foreach (var id in w.Music)
        {
            int own = db.MediaItems.Where(m => m.Id == id).Select(m => m.CategoryId).First() ?? 0;
            if (r.One(10) && own != w.Gold) db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = id, CategoryId = w.Gold });
        }
        db.SaveChanges();

        // Passages de la veille et des dernières heures.
        var at = start.AddHours(-30);
        while (at < start)
        {
            long id = r.Of(w.Music);
            var m = db.MediaItems.AsNoTracking().First(x => x.Id == id);
            bool free = r.One(15);
            db.AsRun.Add(new AsRunEntry
            {
                StationId = st.Id,
                MediaItemId = free ? null : id,
                Kind = ItemKind.Music,
                Title = free ? "Titre du direct" : m.Title,
                Artist = m.Artist,
                StartedAtUtc = at,
                EndedAtUtc = at.AddMilliseconds(m.DurationMs),
                PlayedMs = r.One(12) ? 4000 : m.DurationMs,
                ClientKey = $"{st.Id}:{at.Ticks.ToString(CultureInfo.InvariantCulture)}",
            });
            at = at.AddMilliseconds(m.DurationMs + 60_000 * r.Below(8));
        }
        db.SaveChanges();
        return w;
    }

    /// <summary>L'événement qui insère un écran à sa minute.</summary>
    public static string InsertEvent(int station, string code, string minutes, int second, int daysMask, int offsetSeconds, bool enabled)
    {
        string xml = new ActionList("Écran " + code, new PlayoutAction[] { new InsertListAction(code, OffsetSeconds: offsetSeconds) }).ToXml().Replace("\r", "").Replace("\n", " ");
        return "INSERT INTO `Events` (`StationId`,`Name`,`IsEnabled`,`ScheduleKind`,`DaysMask`,`HoursMask`,`Minutes`,`Second`,`LeadSeconds`,`ActionsXml`,`UpdatedAtUtc`) VALUES " +
            FormattableString.Invariant($"({station},'Écran {code}',{(enabled ? 1 : 0)},{(int)(daysMask == 0 ? ScheduleKind.Daily : ScheduleKind.Weekly)},{daysMask},{0xFFFFFF},'{minutes}',{second},0,'{xml}','2026-01-01 00:00:00')");
    }

    /// <summary>La base de départ en instructions INSERT, lues par SQLite et par MariaDB.</summary>
    public static IEnumerable<string> Dump(string connectionString)
    {
        using var c = new SqliteConnection(connectionString);
        c.Open();
        foreach (var table in new[] { "Stations", "Categories", "VirtualFolders", "MediaItems", "VirtualFolderItems", "MediaItemCategories", "AsRun", "Events" })
        {
            using var cmd = c.CreateCommand();
            cmd.CommandText = $"SELECT * FROM \"{table}\"";
            using var rd = cmd.ExecuteReader();
            var rows = new List<string>();
            string? head = null;
            while (rd.Read())
            {
                head ??= $"INSERT INTO `{table}` ({string.Join(", ", Enumerable.Range(0, rd.FieldCount).Select(i => $"`{rd.GetName(i)}`"))}) VALUES ";
                rows.Add("(" + string.Join(",", Enumerable.Range(0, rd.FieldCount).Select(i => Literal(rd.GetValue(i)))) + ")");
            }
            foreach (var chunk in rows.Chunk(40)) yield return head + string.Join(",", chunk);
        }
    }

    private static string Literal(object v) => v switch
    {
        DBNull => "NULL",
        string s when s.Contains('\\') || s.Contains('\n') => throw new InvalidOperationException("texte non portable : " + s),
        string s => "'" + s.Replace("'", "''") + "'",
        IFormattable f => f.ToString(null, CultureInfo.InvariantCulture),
        _ => throw new InvalidOperationException(v.GetType().Name),
    };
}

/// <summary>État des tables écrites par la programmation, une ligne de texte par ligne de table, et ses changements d'une étape à l'autre.</summary>
internal sealed class State
{
    private Dictionary<string, string> _last = new();

    public IEnumerable<string> Changes(RadioDbContext db, IReadOnlyList<PlaylistStore> stores)
    {
        var now = new Dictionary<string, string>();
        void Rows<T>(IQueryable<T> rows, params string[] key) where T : class
        {
            // Les colonnes de la table, types possédés compris, dans l'ordre de leur nom.
            var type = db.Model.FindEntityType(typeof(T))!;
            var table = StoreObjectIdentifier.Table(type.GetTableName()!);
            var columns = type.GetProperties().Select(p => (Name: p.GetColumnName(), Read: (Func<object, object?>)(row => p.GetGetter().GetClrValue(row)))).ToList();
            foreach (var nav in type.GetNavigations().Where(n => n.TargetEntityType.IsOwned()))
                foreach (var p in nav.TargetEntityType.GetProperties().Where(p => !p.IsPrimaryKey()))
                    columns.Add((p.GetColumnName(table)!, row => p.GetGetter().GetClrValue(nav.GetGetter().GetClrValue(row)!)));
            columns = columns.OrderBy(c => c.Name, StringComparer.Ordinal).ToList();
            foreach (var row in rows.AsNoTracking())
            {
                var text = new StringBuilder();
                var id = new List<string>();
                foreach (var (name, read) in columns)
                {
                    var v = Text(read(row));
                    if (key.Contains(name)) id.Add(v!.PadLeft(6, '0'));
                    else if (v is not null) text.Append(' ').Append(name).Append('=').Append(v);
                }
                now[$"{typeof(T).Name} {string.Join(' ', id)}"] = text.ToString();
            }
        }
        Rows(db.Clocks, "Id");
        Rows(db.ClockSlots, "Id");
        Rows(db.ClockSlotBranches, "Id");
        Rows(db.MusicTemplates, "Id");
        Rows(db.MusicTemplateSlots, "Id");
        Rows(db.GridAssignments, "Id");
        Rows(db.GridExceptions, "Id");
        Rows(db.LogLists, "Id");
        Rows(db.RotationRules, "StationId");
        Rows(db.CategoryRules, "CategoryId");
        Rows(db.AdCampaigns, "Id");
        Rows(db.AdCampaignSlots, "Id");
        Rows(db.LogHours, "Id");
        Rows(db.LogEntries, "Id");
        Rows(db.SyncVersions, "StationId", "Domain");
        Rows(db.Incidents, "Id");
        foreach (var m in db.MediaItems.Where(m => m.Kind == ItemKind.Voicetrack || m.Kind == ItemKind.Music).Select(m => new { m.Id, m.Title, m.FilePath, m.SegueMs, m.CueInMs, m.CueOutMs, m.CategoryId }))
            now[$"Media {m.Id:D6}"] = $" {m.Title}|{m.FilePath}|{m.CueInMs}|{m.CueOutMs}|{m.SegueMs}|{m.CategoryId}";
        for (int s = 0; s < stores.Count; s++)
        {
            var list = stores[s].Playlist.Snapshot();
            now[$"Playlist {s + 1}"] = " " + string.Join(' ', list.Select(e => e.Id));
            foreach (var e in list) now[$"Playlist {s + 1} {e.Id:D6}"] = Line(e);
        }
        foreach (var k in now.Keys.Union(_last.Keys).OrderBy(k => k, StringComparer.Ordinal).ToList())
        {
            var (before, after) = (_last.GetValueOrDefault(k), now.GetValueOrDefault(k));
            if (before != after) yield return after is null ? "- " + k : "+ " + k + after;
        }
        _last = now;
    }

    private static string Line(PlaylistEntry e)
    {
        var parts = new List<string> { $" {e.Status}/{e.Timing}/{e.Origin}/{e.Kind}", $"{e.Artist}|{e.Title}|{e.FilePath}" };
        void Add(string name, object? v)
        {
            if (Text(v) is { } t) parts.Add(name + "=" + t);
        }
        Add("media", e.MediaItemId);
        Add("dur", e.DurationMs);
        Add("fade", e.FadeOutMs);
        Add("cues", Script.Json(e.Cues));
        Add("fixed", e.FixedTimeUtc);
        Add("sched", e.ScheduledAtUtc);
        Add("start", e.StartedAtUtc);
        Add("end", e.EndedAtUtc);
        Add("hour", e.LogHourUtc);
        Add("screen", e.Screen);
        Add("note", e.Note);
        Add("overlay", e.Overlay is null ? null : Script.Json(e.Overlay));
        Add("duck", e.Duck is null ? null : Script.Json(e.Duck));
        Add("anchor", e.AirAnchorUtc);
        Add("stopped", e.AirStoppedAtUtc);
        return string.Join(' ', parts);
    }

    /// <summary>Une valeur en texte ; les dates écrites par la vraie horloge (avant les scénarios, en 2031) deviennent « * ».</summary>
    public static string? Text(object? v) => v switch
    {
        null => null,
        DateTime d => d.Year < 2031 ? "*" : d.ToString("yyyy-MM-ddTHH:mm:ss.fffffff", CultureInfo.InvariantCulture),
        DateOnly d => d.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture),
        bool b => b ? "1" : "0",
        Enum e => Convert.ToInt32(e, CultureInfo.InvariantCulture).ToString(CultureInfo.InvariantCulture),
        string s => s.Replace("\n", "\\n"),
        IFormattable f => f.ToString(null, CultureInfo.InvariantCulture),
        _ => throw new InvalidOperationException(v.GetType().Name),
    };
}
