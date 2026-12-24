using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Element de mediatheque vu par le programmateur : champs utiles seulement (jamais la forme d'onde),
/// cles normalisees pour les separations, derniere reference connue (diffusion ou planification) pour l'ordre
/// « le moins recemment diffuse d'abord ».
/// </summary>
public sealed class Candidate
{
    public long Id { get; init; }
    public ItemKind Kind { get; init; }
    public string Title { get; init; } = "";
    public string Artist { get; init; } = "";
    public string? Album { get; init; }
    public string TitleKey { get; init; } = "";
    public string ArtistKey { get; init; } = "";
    public string AlbumKey { get; init; } = "";
    public string FilePath { get; init; } = "";
    public int DurationMs { get; init; }
    public CuePointsDto Cues { get; init; } = new(0, null, null, null, null, null, null, 0);
    public int AirLengthMs { get; init; }
    public int FadeOutMs { get; init; } = 3000;
    public int? CategoryId { get; init; }
    public int[] FolderIds { get; init; } = Array.Empty<int>();
    /// <summary>
    /// Categories secondaires (complement ADR-0006 du 2026-11-17) : chacune peut tirer l'element, comme sa categorie principale. Les
    /// regles de categorie (fenetres, budget, plafond par heure) restent celles de <see cref="CategoryId"/> : elles suivent le titre, pas la source.
    /// </summary>
    public int[] SecondaryCategoryIds { get; init; } = Array.Empty<int>();
    public int? Year { get; init; }
    public int? Energy { get; init; }
    public string? Genre { get; init; }
    public string? Mood { get; init; }
    public DateTime? StartDate { get; init; }
    public DateTime? EndDate { get; init; }
    public int DaypartHoursMask { get; init; }
    public int DaypartDaysMask { get; init; }
    /// <summary>Masque 168 h (ADR-0028) ; prioritaire sur les masques heures × jours quand il existe.</summary>
    public string? WeekMask { get; init; }
    public bool IsMissing { get; init; }

    /// <summary>Derniere diffusion ou planification connue (UTC). Mutable : mise a jour par le catalogue.</summary>
    public DateTime? LastRef { get; internal set; }

    public static Candidate From(MediaItem m, int[]? folderIds = null)
    {
        var cues = m.EffectiveCues();
        return new Candidate
        {
            Id = m.Id,
            Kind = m.Kind,
            Title = m.Title,
            Artist = m.Artist,
            Album = m.Album,
            TitleKey = Keys.Title(m.Artist, m.Title),
            ArtistKey = Keys.Artist(m.Artist),
            AlbumKey = Keys.Album(m.AlbumArtist ?? m.Artist, m.Album),
            FilePath = m.FilePath,
            DurationMs = m.DurationMs,
            Cues = cues,
            AirLengthMs = AirLength(m.Kind, m.FilePath, cues, m.DurationMs),
            FadeOutMs = cues.FadeOutMs ?? 3000,
            CategoryId = m.CategoryId,
            FolderIds = folderIds ?? Array.Empty<int>(),
            SecondaryCategoryIds = m.SecondaryCategories.Count == 0 ? Array.Empty<int>() : m.SecondaryCategories.Select(s => s.CategoryId).ToArray(),
            Year = m.Year,
            Energy = m.Energy,
            Genre = m.Genre,
            Mood = m.Mood,
            StartDate = m.StartDate,
            EndDate = m.EndDate,
            DaypartHoursMask = m.DaypartHoursMask,
            DaypartDaysMask = m.DaypartDaysMask,
            WeekMask = m.WeekMask,
            IsMissing = m.IsMissing,
            LastRef = m.LastPlayedAt,
        };
    }

    /// <summary>Temps d'antenne : du cue-in au depart du suivant (segue, sinon cue-out), 0 pour une commande : <see cref="Radio.Automation.AirTime.LineMs"/>, la mesure du moteur.</summary>
    public static int AirLength(ItemKind kind, string? filePath, CuePointsDto cues, int durationMs) => Radio.Automation.AirTime.LineMs(kind, filePath, cues, durationMs);

    /// <summary>Temps d'antenne d'un element jouable (titre, voice track) : <see cref="Radio.Automation.AirTime.LineMs"/>.</summary>
    public static int AirLength(CuePointsDto cues, int durationMs) => Radio.Automation.AirTime.LineMs(ItemKind.Music, null, cues, durationMs);

    /// <summary>Dates de validite et dayparting, en heure locale de la station.</summary>
    public bool IsAvailableAt(DateTime local)
    {
        if (StartDate is { } s && local.Date < s.Date) return false;
        if (EndDate is { } e && local.Date > e.Date) return false;
        if (WeekMask is { Length: WeekMasks.Length } week) return week[WeekMasks.Index(local.DayOfWeek, local.Hour)] == '1';
        if (DaypartHoursMask != 0 && (DaypartHoursMask & (1 << local.Hour)) == 0) return false;
        if (DaypartDaysMask != 0 && (DaypartDaysMask & (1 << (int)local.DayOfWeek)) == 0) return false;
        return true;
    }

    public bool IsSlow(int slowEnergyMax) => Energy is { } e && e <= slowEnergyMax;

    public override string ToString() => $"{Id} {Artist} - {Title}";
}

/// <summary>Cles de separation normalisees (minuscules, sans accents).</summary>
public static class Keys
{
    public static string Artist(string? artist) => RadioDbContext.NormalizeSearchText(artist);
    public static string Title(string? artist, string? title) => RadioDbContext.NormalizeSearchText(artist) + "|" + RadioDbContext.NormalizeSearchText(title);
    public static string Album(string? artist, string? album) => string.IsNullOrWhiteSpace(album) ? "" : RadioDbContext.NormalizeSearchText(artist) + "|" + RadioDbContext.NormalizeSearchText(album);

    /// <summary>Masque de dayparting a partir d'une liste d'heures (0..23).</summary>
    public static int HoursMask(params int[] hours) => hours.Aggregate(0, (m, h) => m | (1 << h));
    public static int DaysMask(params DayOfWeek[] days) => days.Aggregate(0, (m, d) => m | (1 << (int)d));
}

/// <summary>
/// Catalogue en memoire des candidats d'une station, trie par derniere reference croissante (jamais diffuse d'abord),
/// avec resolution des sous-categories et des sous-arbres de dossiers virtuels. Construit une fois par generation.
/// </summary>
public sealed class MediaCatalog
{
    private sealed class ByLastRef : IComparer<Candidate>
    {
        public int Compare(Candidate? x, Candidate? y)
        {
            if (ReferenceEquals(x, y)) return 0;
            int c = (x!.LastRef ?? DateTime.MinValue).CompareTo(y!.LastRef ?? DateTime.MinValue);
            return c != 0 ? c : x.Id.CompareTo(y.Id);
        }
    }

    private readonly SortedSet<Candidate> _ordered = new(new ByLastRef());
    private readonly Dictionary<long, Candidate> _byId = new();
    private readonly Dictionary<int, HashSet<int>> _categoryTree = new();
    private readonly Dictionary<int, HashSet<int>> _folderTree = new();
    private readonly Dictionary<int, string> _categoryNames = new();
    private readonly Dictionary<int, string> _folderNames = new();
    private readonly Dictionary<string, int> _poolSizes = new();

    public MediaCatalog(IEnumerable<Candidate> items, IEnumerable<Category>? categories = null, IEnumerable<VirtualFolder>? folders = null)
    {
        foreach (var c in items)
        {
            if (_byId.TryAdd(c.Id, c)) _ordered.Add(c);
        }
        if (categories is not null)
        {
            var list = categories.ToList();
            foreach (var cat in list)
            {
                _categoryNames[cat.Id] = string.IsNullOrWhiteSpace(cat.Name) ? cat.Code : cat.Name;
                var set = new HashSet<int> { cat.Id };
                // un niveau de sous-categories (modele Category), on descend quand meme recursivement par securite
                var stack = new Stack<int>(new[] { cat.Id });
                while (stack.Count > 0)
                {
                    int id = stack.Pop();
                    foreach (var child in list.Where(x => x.ParentId == id)) if (set.Add(child.Id)) stack.Push(child.Id);
                }
                _categoryTree[cat.Id] = set;
            }
        }
        if (folders is not null)
        {
            var list = folders.ToList();
            foreach (var f in list)
            {
                string prefix = f.Path.TrimEnd('/') + "/";
                _folderNames[f.Id] = f.Path;
                _folderTree[f.Id] = list.Where(x => x.Id == f.Id || x.Path.StartsWith(prefix, StringComparison.Ordinal)).Select(x => x.Id).ToHashSet();
            }
        }
    }

    public int Count => _byId.Count;

    public Candidate? ById(long id) => _byId.GetValueOrDefault(id);

    /// <summary>Nom de la categorie (nom, sinon code) quand le catalogue le connait.</summary>
    public string? CategoryName(int id) => _categoryNames.GetValueOrDefault(id);

    /// <summary>
    /// Source dite a un operateur : « la catégorie MUSIQUE », « le dossier /Musique/80s », « toute la médiathèque », avec ses filtres
    /// (« années 1980-1989 », « énergie 6-10 », genre, humeur). Jamais un identifiant nu quand le nom est connu.
    /// </summary>
    public string Describe(PickSource src)
    {
        var parts = new List<string>();
        if (src.CategoryId is { } c) parts.Add(_categoryNames.TryGetValue(c, out var name) ? $"la catégorie {name}" : $"la catégorie n° {c}");
        if (src.VirtualFolderId is { } f) parts.Add(_folderNames.TryGetValue(f, out var path) ? $"le dossier {path}" : $"le dossier n° {f}");
        string head = parts.Count == 0 ? "toute la médiathèque" : string.Join(" et ", parts);
        var filters = new List<string>();
        if (src.YearFrom is not null || src.YearTo is not null) filters.Add(src.YearFrom is { } yf && src.YearTo is { } yt ? $"années {yf}-{yt}" : src.YearFrom is { } y1 ? $"à partir de {y1}" : $"jusqu'en {src.YearTo}");
        if (src.EnergyMin is not null || src.EnergyMax is not null) filters.Add($"énergie {src.EnergyMin?.ToString() ?? "…"}-{src.EnergyMax?.ToString() ?? "…"}");
        if (!string.IsNullOrEmpty(src.Genre)) filters.Add("genre " + src.Genre);
        if (!string.IsNullOrEmpty(src.Mood)) filters.Add("humeur " + src.Mood);
        return filters.Count == 0 ? head : $"{head} ({string.Join(", ", filters)})";
    }

    /// <summary>Filtres durs de la source (categorie avec sous-categories, dossier avec sous-arbre, annee, energie, genre, humeur).</summary>
    public bool Matches(Candidate c, PickSource src)
    {
        if (src.CategoryId is { } cat)
        {
            // Categorie principale d'abord (seul test pour un titre sans categorie secondaire : chemin d'avant), puis les secondaires.
            var set = _categoryTree.GetValueOrDefault(cat);
            bool inCategory = c.CategoryId is { } cc && (set is null ? cc == cat : set.Contains(cc));
            if (!inCategory)
            {
                foreach (int sc in c.SecondaryCategoryIds) if (set is null ? sc == cat : set.Contains(sc)) { inCategory = true; break; }
                if (!inCategory) return false;
            }
        }
        if (src.VirtualFolderId is { } folder)
        {
            var set = _folderTree.GetValueOrDefault(folder);
            bool inFolder = false;
            foreach (int f in c.FolderIds) if (set is null ? f == folder : set.Contains(f)) { inFolder = true; break; }
            if (!inFolder) return false;
        }
        if (src.YearFrom is { } yf && (c.Year is null || c.Year < yf)) return false;
        if (src.YearTo is { } yt && (c.Year is null || c.Year > yt)) return false;
        if (src.EnergyMin is { } emin && (c.Energy is null || c.Energy < emin)) return false;
        if (src.EnergyMax is { } emax && (c.Energy is null || c.Energy > emax)) return false;
        if (!string.IsNullOrEmpty(src.Genre) && !string.Equals(c.Genre, src.Genre, StringComparison.OrdinalIgnoreCase)) return false;
        if (!string.IsNullOrEmpty(src.Mood) && !string.Equals(c.Mood, src.Mood, StringComparison.OrdinalIgnoreCase)) return false;
        return true;
    }

    /// <summary>Candidats de la source, du moins recemment reference au plus recent.</summary>
    public IEnumerable<Candidate> Matching(PickSource src)
    {
        foreach (var c in _ordered) if (Matches(c, src)) yield return c;
    }

    /// <summary>Taille du bassin d'une source (filtres durs seulement, sans dayparts ni regles), mise en cache.</summary>
    public int PoolSize(PickSource src)
    {
        string key = src.ToString() + "|" + (src.CategoryId?.ToString() ?? "") + "|" + (src.VirtualFolderId?.ToString() ?? "");
        if (!_poolSizes.TryGetValue(key, out int n))
        {
            n = 0;
            foreach (var c in _ordered) if (Matches(c, src)) n++;
            _poolSizes[key] = n;
        }
        return n;
    }

    /// <summary>Enregistre une reference (diffusion ou planification) : l'element recule dans l'ordre de tirage.</summary>
    public void Touch(Candidate c, DateTime atUtc)
    {
        if (c.LastRef is { } last && last >= atUtc) return;
        _ordered.Remove(c);
        c.LastRef = atUtc;
        _ordered.Add(c);
    }
}
