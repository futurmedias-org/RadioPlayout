using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Tests.Scheduling;

/// <summary>Fabriques de candidats, horloges et bibliotheques synthetiques pour les tests de programmation.</summary>
internal static class SchedulingTestData
{
    public static readonly DateTime T0 = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc); // lundi 21/09/2026 12:00 Paris

    public static Candidate Cand(long id, string artist, string title, int seconds = 200, string? album = null, int? energy = null, int? category = 1,
        int[]? folders = null, int? year = null, string? genre = null, DateTime? lastRef = null, int hoursMask = 0, int daysMask = 0,
        DateTime? start = null, DateTime? end = null, ItemKind kind = ItemKind.Music, bool missing = false, string? weekMask = null)
    {
        var cues = new CuePointsDto(0, seconds * 1000, null, null, null, null, null, 0);
        return new Candidate
        {
            Id = id,
            Kind = kind,
            Title = title,
            Artist = artist,
            Album = album,
            TitleKey = Keys.Title(artist, title),
            ArtistKey = Keys.Artist(artist),
            AlbumKey = Keys.Album(artist, album),
            FilePath = $"/m/{id}.flac",
            DurationMs = seconds * 1000,
            Cues = cues,
            AirLengthMs = Candidate.AirLength(kind, $"/m/{id}.flac", cues, seconds * 1000),
            CategoryId = category,
            FolderIds = folders ?? Array.Empty<int>(),
            Year = year,
            Energy = energy,
            Genre = genre,
            LastRef = lastRef,
            DaypartHoursMask = hoursMask,
            DaypartDaysMask = daysMask,
            StartDate = start,
            EndDate = end,
            IsMissing = missing,
            WeekMask = weekMask,
        };
    }

    /// <summary>Bibliotheque : n titres repartis sur `artists` artistes, durees 180-240 s, categorie 1, energie 1..10 cyclique.</summary>
    public static List<Candidate> Library(int n, int artists = 40, int category = 1, long firstId = 1)
    {
        var list = new List<Candidate>(n);
        for (int i = 0; i < n; i++)
        {
            long id = firstId + i;
            list.Add(Cand(id, $"Artiste {i % artists:D3}", $"Titre {i:D4}", 180 + (i * 7) % 61, album: $"Album {i / 12}", energy: 1 + i % 10, category: category, year: 1980 + i % 45));
        }
        return list;
    }

    /// <summary>Regles de test ; la separation piste suit le titre sauf mention contraire (track = -1), budget de penalite 0 = regles dures.</summary>
    public static RotationRules Rules(int artist = 60, int title = 180, int album = 30, bool slow = true, int window = 15, int tol = 30, int track = -1, int maxPenalty = 0)
        => new() { StationId = 1, ArtistSeparationMin = artist, TitleSeparationMin = title, AlbumSeparationMin = album, NoConsecutiveSlow = slow, RandomWindowPercent = window, HourToleranceSec = tol, TrackSeparationMin = track < 0 ? title : track, MaxPenalty = maxPenalty };

    public static PickSource Src(int? category = 1, int? folder = null, int? yearFrom = null, int? yearTo = null, int? energyMin = null, int? energyMax = null, string? genre = null)
        => new() { CategoryId = category, VirtualFolderId = folder, YearFrom = yearFrom, YearTo = yearTo, EnergyMin = energyMin, EnergyMax = energyMax, Genre = genre };

    public static ClockSlot Marker(int pos, int offsetMs, int timing = 1) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Marker, OffsetMs = offsetMs, Timing = timing };
    public static ClockSlot Item(int pos, long mediaId, string? label = null, int timing = 0, int offsetMs = 0) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Item, MediaItemId = mediaId, Label = label, Timing = timing, OffsetMs = offsetMs };
    public static ClockSlot Pick(int pos, PickSource src, string? label = null) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Pick, Source = src, Label = label };
    public static ClockSlot Fill(int pos, PickSource src, int? untilMs = null, int? maxItems = null, int? templateId = null) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Fill, Source = src, FillUntilMs = untilMs, MaxItems = maxItems, MusicTemplateId = templateId };
    public static ClockSlot AdBreak(int pos, string? label = "Écran", int? maxItems = null) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.AdBreak, Label = label, MaxItems = maxItems };
    public static ClockSlot Template(int pos, int templateId) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Template, MusicTemplateId = templateId };
    /// <summary>Creneau Template sans sequence propre : celle de la case de grille, bloc donne.</summary>
    public static ClockSlot GridTemplate(int pos, int block = 1) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Template, MusicTemplateId = null, Block = block };
    /// <summary>Remplissage sur la sequence de la grille (source vide), bloc donne.</summary>
    public static ClockSlot GridFill(int pos, int block = 1, int? untilMs = null) => new() { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Fill, Source = new PickSource(), Block = block, FillUntilMs = untilMs };

    /// <summary>Lundi a vendredi (bit n = System.DayOfWeek n).</summary>
    public const int WeekDays = 0b0111110;

    /// <summary>Creneau Condition (contrat 1.30) : ses cas dans l'ordre donne, heure fixe (1) ou souple (2) optionnelle.</summary>
    public static ClockSlot Condition(int pos, IEnumerable<ClockSlotBranch> cases, int timing = 0, int offsetMs = 0, string? label = null)
    {
        var slot = new ClockSlot { Id = 100 + pos, Position = pos, Kind = ClockSlotKind.Condition, Timing = timing, OffsetMs = offsetMs, Label = label };
        int at = 0;
        foreach (var c in cases) { c.Position = at++; slot.Branches.Add(c); }
        return slot;
    }

    /// <summary>Un cas : jours, plage en minutes du jour, puis son contenu (element fixe, titre tire dans une source, ou rien).</summary>
    public static ClockSlotBranch When(int days, int fromMinute, int toMinute, long? item = null, PickSource? pick = null, string? label = null)
        => new() { DaysMask = days, FromMinute = fromMinute, ToMinute = toMinute, Kind = item is not null ? ClockSlotKind.Item : pick is not null ? ClockSlotKind.Pick : null, MediaItemId = item, Source = pick ?? new PickSource(), Label = label };

    /// <summary>Le cas « Sinon » : tous les jours, toute la journee.</summary>
    public static ClockSlotBranch Otherwise(long? item = null, PickSource? pick = null, string? label = null) => When(ClockConditions.AllDays, 0, ClockConditions.DayMinutes, item, pick, label);

    public static Clock Clock(string code, params ClockSlot[] slots) => new() { Id = 1, StationId = 1, Code = code, Name = code, Slots = slots.ToList() };

    /// <summary>Horloge standard : heure fixe :00, jingle, remplissage, repere souple :20, jingle, remplissage, repere souple :40, jingle, remplissage.</summary>
    public static Clock StandardClock(long jingleId, PickSource music)
        => Clock("STD",
            Marker(0, 0, 1), Item(1, jingleId, "Jingle"), Fill(2, music),
            Marker(3, 20 * 60_000, 2), Item(4, jingleId, "Jingle"), Fill(5, music),
            Marker(6, 40 * 60_000, 2), Item(7, jingleId, "Jingle"), Fill(8, music));

    public static GenerationContext Context(IEnumerable<Candidate> items, RotationRules? rules = null, int seed = 42, IEnumerable<Category>? categories = null,
        IEnumerable<VirtualFolder>? folders = null, IReadOnlyDictionary<int, MusicTemplate>? templates = null, IReadOnlyDictionary<int, CategoryRule>? catRules = null, TimeZoneInfo? tz = null,
        IReadOnlyList<CampaignBooking>? campaigns = null)
        => new()
        {
            Catalog = new MediaCatalog(items, categories, folders),
            History = new SeparationIndex(),
            Rules = rules ?? Rules(),
            Rng = new Random(seed),
            Campaigns = campaigns ?? Array.Empty<CampaignBooking>(),
            Templates = templates ?? new Dictionary<int, MusicTemplate>(),
            CategoryRules = catRules ?? new Dictionary<int, CategoryRule>(),
            TimeZone = tz ?? Paris,
        };

    public static readonly TimeZoneInfo Paris = GridResolver.FindTimeZone("Europe/Paris");
}
