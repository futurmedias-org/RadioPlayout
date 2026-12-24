using System.Globalization;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Station des tests de l'heure libre : fuseau de Paris, musique (titres de 3 a 4 minutes, segue 4 s avant la fin, fichiers
/// synthetiques « sim:&lt;ms&gt;/&lt;nom&gt; » du rejeu d'antenne) et trois jingles de 8 s. Le cas reel : une heure faite a la main (top, promo, titre, promo,
/// puis une emission longue partie a +04:05), importee comme un fichier XML. N'utilise que des API anterieures a l'heure libre : le test de
/// caracterisation tourne aussi sur la branche principale.
/// </summary>
internal sealed class FreeHourStation : IDisposable
{
    private readonly TestDatabase _database;

    public FreeHourStation([System.Runtime.CompilerServices.CallerFilePath] string caller = "")
    {
        _database = new TestDatabase(caller);
        Options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        StationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        var pub = new Category { StationId = st.Id, Code = "PUB", Name = "Publicité", Kind = ItemKind.Ad };
        db.Categories.AddRange(mus, jin, pub);
        db.SaveChanges();
        MusicCategoryId = mus.Id;
        AdCategoryId = pub.Id;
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
        var jingles = new List<MediaItem>();
        for (int j = 0; j < 3; j++)
        {
            string path = $"sim:8000/j{j}";
            var m = new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" };
            jingles.Add(m);
            db.MediaItems.Add(m);
        }
        for (int a = 0; a < 4; a++)
        {
            string path = $"sim:30000/a{a}";
            db.MediaItems.Add(new MediaItem { StationId = st.Id, CategoryId = pub.Id, Kind = ItemKind.Ad, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Spot {a}", Artist = "Annonceur", DurationMs = 30000, SearchText = "s" });
        }
        db.SaveChanges();
        TopId = jingles[0].Id;
    }

    public DbContextOptions<RadioDbContext> Options { get; }
    public int StationId { get; }
    public int MusicCategoryId { get; }
    public int AdCategoryId { get; }
    /// <summary>Jingle de 8 s qui sert de top a l'heure faite a la main.</summary>
    public long TopId { get; }

    public RadioDbContext Db() => new(Options);

    public void Dispose() => _database.Dispose();

    /// <summary>Titre de cloture apres l'emission (facultatif) : la ligne qu'un operateur peut retirer pour finir plus tot.</summary>
    public const string ClosingTitle = "Titre de clôture";

    /// <summary>Titre de l'emission longue de l'heure faite a la main.</summary>
    public const string ShowTitle = "Émission en public";

    /// <summary>Depart de l'emission dans l'heure faite a la main : top 8 s, promo 30 s, titre 177 s, promo 30 s.</summary>
    public static readonly TimeSpan ShowOffset = TimeSpan.FromSeconds(245);

    /// <summary>
    /// L'heure du cas reel, en XML Radio : top (jingle de 8 s, heure fixe au debut de l'heure), promo, titre, promo, puis l'emission de
    /// <paramref name="show"/> (59:15 dans le cas reel : fin a +63:20). <paramref name="extraHardAtMs"/> : une heure fixe interne posee sur le titre
    /// (une heure importee qui en porte), pour verifier qu'une heure libre la retire.
    /// </summary>
    public string ShowHourXml(TimeSpan show, int? extraHardAtMs = null, TimeSpan? closing = null)
    {
        var sb = new StringBuilder("<LogHour version=\"1\">");
        void Entry(string kind, string title, string path, int ms, string timing = "Normal", long? mediaId = null, int? offset = null)
            => sb.Append(CultureInfo.InvariantCulture, $"<Entry kind=\"{kind}\" title=\"{title}\" artist=\"\" filePath=\"{path}\" durationMs=\"{ms}\" timing=\"{timing}\"")
                 .Append(mediaId is { } id ? $" mediaItemId=\"{id}\"" : "").Append(offset is { } o ? $" offsetMs=\"{o}\"" : "").Append(" />");
        Entry("Jingle", "Jingle 0", "sim:8000/j0", 8000, "Hard", TopId, 0);
        Entry("Jingle", "Promo du soir", "sim:30000/promo1", 30000);
        if (extraHardAtMs is { } at) Entry("Music", "Titre d'ouverture", "sim:177000/ouverture", 177000, "Hard", null, at);
        else Entry("Music", "Titre d'ouverture", "sim:177000/ouverture", 177000);
        Entry("Jingle", "Promo de l'émission", "sim:30000/promo2", 30000);
        int ms = (int)show.TotalMilliseconds;
        Entry("Other", ShowTitle, $"sim:{ms}/emission", ms);
        if (closing is { } c) Entry("Music", ClosingTitle, $"sim:{(int)c.TotalMilliseconds}/cloture", (int)c.TotalMilliseconds);
        sb.Append("</LogHour>");
        return sb.ToString();
    }

    /// <summary>
    /// Etat de la playlist pendant l'emission de l'heure <paramref name="hour"/>, comme le moteur le laisse : tout ce qui la precede joue, l'emission a
    /// l'antenne depuis <paramref name="startedUtc"/> (ancre comprise). Pour les tests du chargeur sans rejeu d'antenne.
    /// </summary>
    public static void ShowOnAir(Playlist playlist, DateTime hour, DateTime startedUtc)
    {
        playlist.Mutate(list =>
        {
            foreach (var e in list)
            {
                if (e.LogHourUtc == hour && e.Title == ShowTitle)
                {
                    e.Status = EntryStatus.Playing;
                    e.StartedAtUtc = startedUtc;
                    e.AirAnchorUtc = startedUtc;
                    break;
                }
                if (e.IsDone) continue;
                e.Status = EntryStatus.Played;
                e.StartedAtUtc ??= e.ScheduledAtUtc ?? hour;
                e.EndedAtUtc = e.StartedAtUtc + e.AirLength;
            }
        });
    }

    /// <summary>Lignes de log d'une heure de la liste principale, dans l'ordre.</summary>
    public List<LogEntryRow> Rows(DateTime hour)
    {
        using var db = Db();
        return db.LogEntries.AsNoTracking().Where(e => e.StationId == StationId && e.LogHour!.LogListId == 0 && e.LogHour.HourStartUtc == hour).OrderBy(e => e.Position).ToList();
    }

    /// <summary>Etat d'une heure de la liste principale.</summary>
    public int HourState(DateTime hour)
    {
        using var db = Db();
        return db.LogHours.AsNoTracking().Where(h => h.StationId == StationId && h.LogListId == 0 && h.HourStartUtc == hour).Select(h => h.State).First();
    }
}
