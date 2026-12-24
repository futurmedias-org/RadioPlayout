using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Log de demonstration en memoire (maquette, jalon 6) : des heures plausibles avec habillage a heure fixe,
/// reperes souples, quelques regles assouplies et une heure trop courte pour montrer les conflits.
/// Les heures passees sont « chargees » (non editables). Remplace par l'API au jalon 11.
/// </summary>
public sealed partial class DemoLogStore : ILogStore
{
    private static readonly (string Artist, string Title, int Sec, int Energy)[] Pool =
    {
        ("Angèle", "Bruxelles je t'aime", 203, 6), ("Stromae", "Alors on danse", 207, 8), ("Daft Punk", "Get Lucky", 248, 7), ("Clara Luciani", "La grenade", 195, 7),
        ("Dua Lipa", "Levitating", 203, 9), ("Indochine", "L'aventurier", 220, 8), ("Zaz", "Je veux", 214, 6), ("The Weeknd", "Blinding Lights", 200, 9),
        ("Aya Nakamura", "Djadja", 172, 7), ("Christine and the Queens", "Tilted", 226, 5), ("Julien Doré", "Coco Câline", 214, 4), ("Vianney", "Je m'en vais", 199, 5),
        ("Louane", "Avenir", 187, 6), ("Orelsan", "La quête", 231, 3), ("Pomme", "On brûlera", 208, 2), ("Eddy de Pretto", "Fête de trop", 205, 4),
        ("Soprano", "Cosmo", 213, 8), ("M", "Je dis aime", 240, 7), ("Téléphone", "Un autre monde", 262, 8), ("Mylène Farmer", "Désenchantée", 315, 6),
        ("Céline Dion", "Pour que tu m'aimes encore", 255, 3), ("Jean-Jacques Goldman", "Encore un matin", 246, 5), ("Calogero", "En apesanteur", 233, 4), ("Francis Cabrel", "Je l'aime à mourir", 216, 2),
        ("Ed Sheeran", "Shape of You", 233, 8), ("Coldplay", "Viva la Vida", 242, 7), ("Adele", "Rolling in the Deep", 228, 6), ("Bruno Mars", "Uptown Funk", 270, 9),
        ("Billie Eilish", "Bad Guy", 194, 6), ("Harry Styles", "As It Was", 167, 7), ("Imagine Dragons", "Believer", 204, 9), ("Sia", "Chandelier", 216, 5),
        ("Kendji Girac", "Andalouse", 199, 8), ("Amir", "J'ai cherché", 199, 7), ("Slimane", "Mon amour", 190, 3), ("Gims", "Bella", 220, 8),
        ("Jain", "Come", 186, 7), ("Feu! Chatterton", "Un monde nouveau", 258, 4), ("La Femme", "Sur la planche", 209, 8), ("Phoenix", "1901", 193, 8),
    };

    private readonly Dictionary<DateTime, LogHourDto> _hours = new();

    // Voix preparees a l'avance (contrat 1.13) : libelles des emplacements de l'horloge STD, heures locales qui en portent, auteur et date de
    // chaque voix (par ligne), marqueurs d'avant la prise du precedent revise par un emplacement rempli (restaures au vidage ou a la reprise).
    private const string VtOpening = "VT après l'ouverture", VtAfterScreen = "VT retour d'écran";
    private const int VoicedFromHour = 7, VoicedToHour = 18;
    private sealed record DemoVoice(long MediaItemId, string RecordedBy, DateTime RecordedAtUtc);
    private readonly Dictionary<long, DemoVoice> _voices = new();
    private readonly Dictionary<long, (long PreviousId, CuePointsDto Cues)> _revisions = new();

    /// <summary>Fichier lisible des voix deja enregistrees de la demonstration (« Écouter ») ; null = pas d'ecoute.</summary>
    public string? VoiceFilePath { get; set; }

    /// <summary>Compte qui enregistre les voix de cette session (« par admin »).</summary>
    public string CurrentUser { get; set; } = "démo";

    /// <summary>
    /// Voice track depose par le magasin local (copie et journal) : fichier, duree, marqueurs, titre ; le remplissage d'un emplacement en deux
    /// temps ne transmet que son identifiant. Null = voix inconnue (duree prevue, sans fichier).
    /// </summary>
    public Func<long, VoiceTrackDto?>? VoiceLookup { get; set; }
    private readonly Dictionary<(int List, DateTime Hour), LogHourDto> _listHours = new();
    private readonly int _seed;
    private long _nextId = 1000;

    // Referentiel de demonstration : horloges, grille avec rotations, exceptions, listes separees.
    private static readonly PickSourceDto NoSource = new(null, null, null, null, null, null, null, null);
    private static ClockSlotDto Slot(int id, int pos, ClockSlotKind kind, string? label = null, int offsetMs = 0, int timing = 0, long? item = null, int? template = null, int? category = null, int? untilMs = null, int? max = null, int block = 1, int? list = null, int? durationMs = null)
        => new(id, pos, kind, label, offsetMs, timing, item, template, category is { } c ? Cat(c) : NoSource, untilMs, max, block, list, durationMs);
    private readonly List<ClockDto> _clocks = new()
    {
        // Horloge standard : top horaire fixe, deux blocs musicaux, ecrans PUB15 et PUB45 recopies dans l'heure a 15:00 et 45:00 (creneaux Ecran),
        // remplissage jusqu'a la fin ; deux emplacements voice track (contrat 1.13) : apres l'ouverture, et au retour de l'ecran H45.
        new(1, 1, "STD", "Standard musique + habillage", "#4A90E2", "Horloge de journée", new[]
        {
            Slot(1, 0, ClockSlotKind.Marker, "Top horaire", 0, 1), Slot(2, 1, ClockSlotKind.Item, "Jingle top horaire", item: 37),
            Slot(3, 2, ClockSlotKind.Template, "Ouverture", block: 1), Slot(24, 3, ClockSlotKind.VoiceTrack, VtOpening, durationMs: 20_000),
            Slot(4, 4, ClockSlotKind.Item, "Jingle court", item: 38),
            Slot(5, 5, ClockSlotKind.Fill, "Bloc 1", untilMs: 15 * 60_000, block: 1), Slot(6, 6, ClockSlotKind.ListInsert, "Écran pub H15", 15 * 60_000, 1, list: 1),
            Slot(7, 7, ClockSlotKind.AutoHook, "Dans un instant", max: 3), Slot(8, 8, ClockSlotKind.Pick, "Hit", category: 2),
            Slot(9, 9, ClockSlotKind.Fill, "Bloc 2", untilMs: 45 * 60_000, block: 2), Slot(10, 10, ClockSlotKind.ListInsert, "Écran pub H45", 45 * 60_000, 1, list: 2),
            Slot(25, 11, ClockSlotKind.VoiceTrack, VtAfterScreen, durationMs: 15_000), Slot(11, 12, ClockSlotKind.Fill, "Fin d'heure", block: 1),
        }),
        new(2, 1, "MATIN", "Matinale (parole + hits)", "#E8A33D", null, new[]
        {
            Slot(12, 0, ClockSlotKind.Item, "Jingle top horaire", item: 37), Slot(26, 1, ClockSlotKind.VoiceTrack, "Bonjour et météo", durationMs: 30_000),
            Slot(13, 2, ClockSlotKind.Pick, "Super hit", category: 1),
            Slot(14, 3, ClockSlotKind.Pick, "Hit", category: 2), Slot(15, 4, ClockSlotKind.Fill, "Jusqu'au flash", untilMs: 30 * 60_000, block: 1),
            Slot(16, 5, ClockSlotKind.Marker, "Flash info", 30 * 60_000, 1), Slot(27, 6, ClockSlotKind.VoiceTrack, "Après le flash"), Slot(17, 7, ClockSlotKind.Fill, "Fin d'heure", block: 2),
        }),
        new(3, 1, "NUIT", "Nuit (gold, sans jingles)", "#6C5CE7", null, new[] { Slot(18, 0, ClockSlotKind.Fill, "Gold en boucle", category: 4) }),
        // Week-end : un creneau « Condition » (contrat 1.30) juge au top, apres le jingle : le samedi et le dimanche de 07:00 a
        // 12:00 un sweeper precis, le dimanche soir de 20:00 a 02:00 (jusqu'au lendemain) un habillage tire dans JINGLE, sinon rien.
        new(4, 1, "WEEKEND", "Week-end (mix long)", "#2ECC71", null, new[]
        {
            Slot(19, 0, ClockSlotKind.Item, "Jingle top horaire", item: 37),
            Slot(28, 1, ClockSlotKind.Condition, "Habillage selon l'heure") with
            {
                Branches = new[]
                {
                    new ClockSlotBranchDto((1 << (int)DayOfWeek.Saturday) | (1 << (int)DayOfWeek.Sunday), 7 * 60, 12 * 60, ClockSlotKind.Item, 41, null),
                    new ClockSlotBranchDto(1 << (int)DayOfWeek.Sunday, 20 * 60, 2 * 60, ClockSlotKind.Pick, null, Cat(6)),
                    ClockConditions.Otherwise(),
                },
            },
            Slot(20, 2, ClockSlotKind.Fill, "Mix", block: 1),
        }),
        new(5, 1, "PUB15", "Écran pub 15", "#E74C3C", null, new[] { Slot(21, 0, ClockSlotKind.Item, "Jingle pub", item: 38), Slot(22, 1, ClockSlotKind.AdBreak, "Écran", max: 6), Slot(23, 2, ClockSlotKind.Item, "Jingle retour", item: 38) }, 1),
    };
    private int _nextClockId = 6, _nextClockSlotId = 100;
    private readonly List<LogListDto> _lists = new() { LogListDto.Main(1), new(1, 1, "PUB15", "Écran pub H15", 15, 1, 95_000), new(2, 1, "PUB45", "Écran pub H45", 45, 2, 80_000) };
    private readonly Dictionary<(int List, int Day, int Hour, string Rotation), (int Clock, int? Seq)> _grid = new();
    // Sequences musicales de demonstration : une suite de categories par bloc, comme les « musictemplates » de mAirList.
    private static PickSourceDto Cat(int id) => new(id, null, null, null, null, null, null, null);
    private readonly List<CategoryDto> _categories = new()
    {
        new(1, 1, "SUPERHIT", "Super hits", ItemKind.Music, "#E74C3C", null), new(2, 1, "HIT", "Hits", ItemKind.Music, "#E8A33D", null),
        new(3, 1, "RECURRENT", "Récurrents", ItemKind.Music, "#2ECC71", null), new(4, 1, "GOLD", "Gold", ItemKind.Music, "#4A90E2", null),
        new(5, 1, "NEW", "Nouveautés", ItemKind.Music, "#6C5CE7", null), new(6, 1, "JINGLE", "Jingles", ItemKind.Jingle, null, null),
        // Categories rangees par dossier, comme une station importee : decennies et genres imbriques, bruitages, pubs, une corbeille
        // mise a part. L'arbre des onglets SÉQUENCES et HORLOGES les montre repliees ; « Musique » cache les bruitages, les pubs et les jingles.
        new(7, 1, "DECENNIES", "Décennies", ItemKind.Music, "#94A3B8", null),
        new(8, 1, "ANNEES80", "Années 80", ItemKind.Music, "#F472B6", 7), new(9, 1, "ANNEES90", "Années 90", ItemKind.Music, "#FB923C", 7),
        new(10, 1, "ANNEES2000", "Années 2000", ItemKind.Music, "#A3E635", 7),
        new(11, 1, "GENRES", "Genres", ItemKind.Music, "#94A3B8", null),
        new(12, 1, "ELECTRO", "Électro", ItemKind.Music, "#22D3EE", 11), new(13, 1, "CLUB", "Club", ItemKind.Music, "#7C3AED", 12),
        new(14, 1, "DEEP", "Deep house", ItemKind.Music, "#0EA5E9", 12), new(15, 1, "POPFR", "Pop française", ItemKind.Music, "#F43F5E", 11),
        new(16, 1, "BRUITAGES", "Bruitages", ItemKind.Jingle, "#64748B", null),
        new(17, 1, "AMBIANCES", "Ambiances", ItemKind.Jingle, "#64748B", 16), new(18, 1, "IMPACTS", "Impacts", ItemKind.Jingle, "#64748B", 16),
        new(19, 1, "PUB", "Pubs", ItemKind.Ad, "#EF4444", null),
        new(20, 1, "CORBEILLE", "_Corbeille", ItemKind.Music, "#6B7280", null),
    };
    private readonly List<MusicTemplateDto> _templates = new()
    {
        new(1, 1, "JOURNEE", "Journée", "Hits en tête, gold en remplissage", new[]
        {
            new MusicTemplateSlotDto(1, 0, null, Cat(1), 1), new MusicTemplateSlotDto(2, 1, null, Cat(2), 1), new MusicTemplateSlotDto(3, 2, null, Cat(5), 1), new MusicTemplateSlotDto(4, 3, null, Cat(2), 1),
            new MusicTemplateSlotDto(5, 4, null, Cat(3), 2), new MusicTemplateSlotDto(6, 5, null, Cat(4), 2), new MusicTemplateSlotDto(7, 6, null, Cat(2), 2),
        }),
        new(2, 1, "NUIT", "Nuit", "Gold et récurrents", new[] { new MusicTemplateSlotDto(8, 0, null, Cat(4), 1), new MusicTemplateSlotDto(9, 1, null, Cat(3), 1), new MusicTemplateSlotDto(10, 2, null, Cat(4), 1) }),
        new(3, 1, "WEEKEND", "Week-end", null, new[] { new MusicTemplateSlotDto(11, 0, null, Cat(2), 1), new MusicTemplateSlotDto(12, 1, null, Cat(4), 1), new MusicTemplateSlotDto(13, 2, null, Cat(1), 1), new MusicTemplateSlotDto(14, 3, null, Cat(3), 2) }),
    };
    private int _nextTemplateId = 4, _nextSlotId = 100;
    // Regles de rotation de demonstration : valeurs par defaut + deux surcharges
    private RotationRulesDto _rules = new(120, 180, 30, true, 3, 15, 30, TrackSeparationMin: 180);
    private readonly Dictionary<int, CategoryRuleDto> _categoryRules = new()
    {
        [5] = new CategoryRuleDto(5, null, 240, null, 240, null, null),
        [4] = new CategoryRuleDto(4, null, null, null, 300, null, null),
        [6] = new CategoryRuleDto(6, 0, 0, null, 0, 0, null),
    };
    // Campagnes de demonstration : spots de la mediatheque de demo (ids 2 et 3 = « Spot Garage du centre », « Spot Festival de l'été »)
    private readonly List<AdCampaignDto> _campaigns = new();
    private int _nextCampaignId = 1;
    private void SeedCampaigns()
    {
        var monday = DateOnly.FromDateTime(DateTime.Today);
        monday = monday.AddDays(-(((int)monday.DayOfWeek + 6) % 7));
        var garage = new List<AdCampaignSlotDto>();
        for (int d = 1; d <= 5; d++) foreach (int h in new[] { 7, 8, 12, 17, 18 }) garage.Add(new AdCampaignSlotDto(d, h, 1));
        _campaigns.Add(new AdCampaignDto(_nextCampaignId++, 1, "Garage du centre — révision", "Garage du centre", 2, monday, monday.AddDays(27), 5, true, "Contrat n° 2026-118", garage, "Spot Garage du centre", 30_000));
        var festival = new List<AdCampaignSlotDto>();
        for (int d = 0; d < 7; d++) foreach (int h in new[] { 9, 11, 13, 16, 19 }) festival.Add(new AdCampaignSlotDto(d, h, 1, h == 16 ? 2 : 1));
        foreach (int h in new[] { 10, 15 }) festival.Add(new AdCampaignSlotDto(6, h, 2));
        _campaigns.Add(new AdCampaignDto(_nextCampaignId++, 1, "Festival de l'été", "Office de tourisme", 3, monday.AddDays(7), monday.AddDays(48), 2, true, null, festival, "Spot Festival de l'été", 25_000));
        _campaigns.Add(new AdCampaignDto(_nextCampaignId++, 1, "Soldes d'hiver (terminée)", "Galerie du Parc", 2, monday.AddDays(-60), monday.AddDays(-30), 1, false, null, new[] { new AdCampaignSlotDto(1, 8, 1) }, "Spot Garage du centre", 30_000));
    }
    private readonly List<GridExceptionDto> _exceptions = new();
    private int _nextExceptionId = 1;

    public DemoLogStore(int seed = 7)
    {
        _seed = seed;
        for (int d = 0; d < 7; d++)
            for (int h = 0; h < 24; h++)
                _grid[(0, d, h, GridRotation.Default)] = d is 0 or 6 ? (4, 3) : h < 6 ? (3, 2) : h < 10 ? (2, 1) : (1, 1);
        for (int h = 6; h < 10; h++) _grid[(0, 5, h, "w2of2")] = (1, 1); // un vendredi sur deux : pas de matinale
        for (int h = 6; h < 20; h++) _grid[(1, 1, h, GridRotation.Default)] = (5, null);
        _exceptions.Add(new GridExceptionDto(_nextExceptionId++, new DateOnly(2026, 12, 25), null, 4, "Noël : programme week-end", 0));
        SeedCampaigns();
    }

    public Task<IReadOnlyList<LogListDto>> GetListsAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<LogListDto>>(_lists.ToList());
    public Task<LogListDto> SaveListAsync(LogListDto list, CancellationToken ct = default)
    {
        var saved = list.Id > 0 ? list : list with { Id = _lists.Max(l => l.Id) + 1 };
        _lists.RemoveAll(l => l.Id == saved.Id);
        _lists.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> DeleteListAsync(int stationId, int listId, CancellationToken ct = default) => Task.FromResult(listId != 0 && _lists.RemoveAll(l => l.Id == listId) > 0);
    public Task<IReadOnlyList<ClockDto>> GetClocksAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<ClockDto>>(_clocks.ToList());
    public Task<ClockDto> SaveClockAsync(ClockDto clock, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(clock.Code)) throw new ArgumentException("Le code de l'horloge est obligatoire");
        var existing = _clocks.FirstOrDefault(c => c.Id == clock.Id) ?? _clocks.FirstOrDefault(c => c.Code.Equals(clock.Code, StringComparison.OrdinalIgnoreCase));
        if (existing is not null) _clocks.Remove(existing);
        var saved = clock with
        {
            Id = existing?.Id ?? _nextClockId++,
            Code = clock.Code.Trim().ToUpperInvariant(),
            // Comme le serveur (contrat 1.30) : les cas d'un creneau Condition sous leur forme enregistree (« Sinon » ajoute s'il manque).
            Slots = clock.Slots.OrderBy(s => s.Position).Select((s, i) => s with { Id = s.Id == 0 ? _nextClockSlotId++ : s.Id, Position = i, Branches = s.Kind == ClockSlotKind.Condition ? ClockConditions.Normalize(s.Branches) : null }).ToList(),
        };
        _clocks.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> DeleteClockAsync(int stationId, int clockId, CancellationToken ct = default)
    {
        if (_grid.Values.Any(v => v.Clock == clockId)) throw new InvalidOperationException("Cette horloge est encore affectée dans la grille : effacez ses cases d'abord.");
        return Task.FromResult(_clocks.RemoveAll(c => c.Id == clockId) > 0);
    }
    public Task<IReadOnlyList<GridAssignmentDto>> GetGridAsync(int stationId, int logListId = 0, CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<GridAssignmentDto>>(_grid.Where(kv => kv.Key.List == logListId).Select(kv => new GridAssignmentDto(kv.Key.Day, kv.Key.Hour, kv.Value.Clock, kv.Key.Rotation, kv.Key.List, kv.Value.Seq)).ToList());
    public Task SetGridAsync(int stationId, IReadOnlyList<GridAssignmentDto> cells, CancellationToken ct = default)
    {
        foreach (var c in cells)
        {
            if (!GridRotation.IsValid(c.Rotation)) throw new ArgumentException("Rotation inconnue : " + c.Rotation);
            var key = (c.LogListId, c.DayOfWeek, c.Hour, c.Rotation.ToLowerInvariant());
            if (c.MusicTemplateId is { } seq && _templates.All(t => t.Id != seq)) throw new ArgumentException($"Séquence musicale #{seq} inconnue");
            if (c.ClockId == 0) _grid.Remove(key); else _grid[key] = (c.ClockId, c.MusicTemplateId);
        }
        return Task.CompletedTask;
    }
    public Task CopyDayAsync(int stationId, int fromDay, int toDay, int logListId = 0, CancellationToken ct = default)
    {
        foreach (var key in _grid.Keys.Where(k => k.List == logListId && k.Day == toDay).ToList()) _grid.Remove(key);
        foreach (var kv in _grid.Where(k => k.Key.List == logListId && k.Key.Day == fromDay).ToList()) _grid[(logListId, toDay, kv.Key.Hour, kv.Key.Rotation)] = kv.Value;
        return Task.CompletedTask;
    }
    public Task<IReadOnlyList<GridExceptionDto>> GetExceptionsAsync(int stationId, int logListId = 0, CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<GridExceptionDto>>(_exceptions.Where(x => x.LogListId == logListId).ToList());
    public Task<GridExceptionDto> AddExceptionAsync(int stationId, GridExceptionDto exception, CancellationToken ct = default)
    {
        _exceptions.RemoveAll(x => x.LogListId == exception.LogListId && x.Date == exception.Date && x.Hour == exception.Hour);
        var saved = exception with { Id = _nextExceptionId++ };
        _exceptions.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> RemoveExceptionAsync(int stationId, int exceptionId, CancellationToken ct = default) => Task.FromResult(_exceptions.RemoveAll(x => x.Id == exceptionId) > 0);

    public Task<RotationRulesDto> GetRulesAsync(int stationId, CancellationToken ct = default) => Task.FromResult(_rules);
    public Task SaveRulesAsync(int stationId, RotationRulesDto rules, CancellationToken ct = default) { _rules = rules; return Task.CompletedTask; }
    public Task<IReadOnlyList<CategoryRuleDto>> GetCategoryRulesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryRuleDto>>(_categoryRules.Values.OrderBy(r => r.CategoryId).ToList());
    public Task SaveCategoryRuleAsync(CategoryRuleDto rule, CancellationToken ct = default)
    {
        if (rule.IsEmpty) _categoryRules.Remove(rule.CategoryId); else _categoryRules[rule.CategoryId] = rule;
        return Task.CompletedTask;
    }

    public Task<IReadOnlyList<AdCampaignDto>> GetCampaignsAsync(int stationId, bool includeEnded = false, CancellationToken ct = default)
    {
        var cutoff = DateOnly.FromDateTime(DateTime.Today).AddDays(-1);
        return Task.FromResult<IReadOnlyList<AdCampaignDto>>(_campaigns.Where(c => includeEnded || c.EndDate >= cutoff).OrderByDescending(c => c.IsActive).ThenBy(c => c.EndDate).ThenBy(c => c.Name).ToList());
    }
    public Task<AdCampaignDto> SaveCampaignAsync(AdCampaignDto campaign, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(campaign.Name)) throw new ArgumentException("Nom de campagne obligatoire.");
        if (campaign.EndDate < campaign.StartDate) throw new ArgumentException("La fin de campagne précède son début.");
        var existing = _campaigns.FirstOrDefault(c => c.Id == campaign.Id);
        if (existing is not null) _campaigns.Remove(existing);
        var saved = campaign with { Id = existing?.Id ?? _nextCampaignId++, MediaTitle = campaign.MediaTitle ?? existing?.MediaTitle ?? $"élément #{campaign.MediaItemId}", MediaDurationMs = campaign.MediaDurationMs ?? existing?.MediaDurationMs ?? 30_000, Slots = campaign.Slots.ToList() };
        _campaigns.Add(saved);
        return Task.FromResult(saved);
    }
    public Task<bool> DeleteCampaignAsync(int stationId, int campaignId, CancellationToken ct = default) => Task.FromResult(_campaigns.RemoveAll(c => c.Id == campaignId) > 0);
    public Task<AdCampaignReportDto> CampaignReportAsync(int stationId, int campaignId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
    {
        var c = _campaigns.FirstOrDefault(x => x.Id == campaignId) ?? throw new ArgumentException($"Campagne #{campaignId} inconnue");
        int booked = 0;
        var plays = new List<AdCampaignPlayDto>();
        for (var t = fromUtc; t < toUtc; t = t.AddHours(1))
        {
            var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(t, DateTimeKind.Utc), TimeZoneInfo.Local);
            var date = DateOnly.FromDateTime(local);
            if (date < c.StartDate || date > c.EndDate) continue;
            int n = c.Slots.Where(s => s.DayOfWeek == (int)local.DayOfWeek && s.Hour == local.Hour).Sum(s => s.Count);
            booked += n;
            if (t < DateTime.UtcNow) for (int i = 0; i < n; i++) plays.Add(new AdCampaignPlayDto(t.AddMinutes(15 + i), c.MediaDurationMs ?? 30_000, "server", null));
        }
        return Task.FromResult(new AdCampaignReportDto(c.Id, c.Name, c.MediaItemId, c.MediaTitle ?? "", fromUtc, toUtc, booked, plays.Count, plays));
    }

    /// <summary>Sequences de la station ; comme un serveur 1.28, chacune dit ce qui la retient (<see cref="DeletesSequences"/> faux : comme un serveur plus ancien, rien).</summary>
    public Task<IReadOnlyList<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<MusicTemplateDto>>(_templates.OrderBy(t => t.Code).Select(WithDeleteBlockers).ToList());
    public Task<IReadOnlyList<CategoryDto>> GetCategoriesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(_categories.ToList());

    // ------------------------------------------------------------------ suppression d'une sequence (contrat 1.28)

    /// <summary>Vrai : la demonstration supprime une sequence comme un serveur 1.28. Faux (tests) : elle joue un serveur plus ancien (pas de DeleteBlockers, suppression jamais faite).</summary>
    public bool DeletesSequences { get; set; } = true;
    public bool DeletesTemplates => DeletesSequences;
    /// <summary>Appels a <see cref="DeleteTemplateAsync"/> (tests).</summary>
    public int TemplateDeleteCalls { get; private set; }

    private MusicTemplateDto WithDeleteBlockers(MusicTemplateDto t) => t with { DeleteBlockers = DeletesSequences ? DeleteBlockers(t) : null };

    /// <summary>
    /// La regle du serveur, avec ses phrases (<see cref="SequenceDeletion.Blockers"/>) : horloges qui citent la sequence dans un creneau, cases de grille
    /// et exceptions de date qui l'affectent, toutes listes et toutes rotations confondues.
    /// </summary>
    private List<string> DeleteBlockers(MusicTemplateDto t) => SequenceDeletion.Blockers(t.Code,
        _clocks.Where(c => c.Slots.Any(s => s.MusicTemplateId == t.Id)).Select(c => c.Code).OrderBy(c => c, StringComparer.OrdinalIgnoreCase).ToList(),
        _grid.Values.Count(v => v.Seq == t.Id), _exceptions.Count(x => x.MusicTemplateId == t.Id));

    /// <summary>Le serveur reverifie au moment de supprimer : une sequence posee sur la grille depuis la liste lue est refusee avec la premiere raison, comme un 409.</summary>
    public Task<MusicTemplateDto> DeleteTemplateAsync(int stationId, int templateId, CancellationToken ct = default)
    {
        if (!DeletesSequences) throw new NotSupportedException(SequenceDeletion.TooOld);
        TemplateDeleteCalls++;
        var seq = _templates.FirstOrDefault(t => t.Id == templateId) ?? throw new ArgumentException($"Séquence n° {templateId} inconnue.");
        var reasons = DeleteBlockers(seq);
        if (reasons.Count > 0) throw new InvalidOperationException(reasons[0]);
        _templates.Remove(seq);
        return Task.FromResult(seq with { DeleteBlockers = Array.Empty<string>() });
    }

    public Task<MusicTemplateDto> SaveTemplateAsync(MusicTemplateDto template, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(template.Code)) throw new ArgumentException("Le code de la séquence est obligatoire");
        if (template.Slots.Count == 0) throw new ArgumentException("Une séquence musicale doit avoir au moins un créneau.");
        // Comme le serveur : le numero d'une sequence supprimee est refuse, jamais recree sous un autre numero.
        if (template.Id > 0 && _templates.All(t => t.Id != template.Id))
            throw new InvalidOperationException($"La séquence {template.Code} (n° {template.Id}) n'existe plus dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer).");
        var existing = _templates.FirstOrDefault(t => t.Id == template.Id) ?? _templates.FirstOrDefault(t => t.Code.Equals(template.Code, StringComparison.OrdinalIgnoreCase));
        if (existing is not null) _templates.Remove(existing);
        var saved = template with
        {
            Id = existing?.Id ?? _nextTemplateId++,
            Code = template.Code.Trim().ToUpperInvariant(),
            Slots = template.Slots.OrderBy(s => s.Block).ThenBy(s => s.Position).Select((s, i) => s with { Id = s.Id == 0 ? _nextSlotId++ : s.Id, Position = i }).ToList(),
            DeleteBlockers = null, // jamais garde : calcule a chaque lecture, comme le serveur
        };
        _templates.Add(saved);
        return Task.FromResult(WithDeleteBlockers(saved));
    }

    public Task<GenerationPreviewDto> PreviewGenerationAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId = 0, CancellationToken ct = default)
    {
        var rows = new List<GenerationPreviewHourDto>();
        for (var t = fromUtc; t < toUtc; t = t.AddHours(1))
        {
            var local = TimeZoneInfo.ConvertTimeFromUtc(t, TimeZoneInfo.Local);
            int clockId = ResolveClock(logListId, local);
            var existing = logListId == 0 ? _hours.GetValueOrDefault(t) : _listHours.GetValueOrDefault((logListId, t));
            rows.Add(new GenerationPreviewHourDto(t, clockId == 0 ? null : clockId, _clocks.FirstOrDefault(c => c.Id == clockId)?.Name, existing is not null, existing?.State ?? -1, existing?.IsManuallyEdited ?? false, null));
        }
        return Task.FromResult(new GenerationPreviewDto(stationId, logListId, fromUtc, toUtc, rows));
    }

    private int ResolveClock(int list, DateTime local)
    {
        var date = DateOnly.FromDateTime(local);
        foreach (var rot in GridRotation.All.OrderByDescending(GridRotation.Specificity))
            if (GridRotation.Matches(rot, date) && _grid.TryGetValue((list, (int)local.DayOfWeek, local.Hour, rot), out var v)) return v.Clock;
        return 0;
    }

    public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId, CancellationToken ct = default)
    {
        if (logListId == 0) return GetHoursAsync(stationId, fromUtc, toUtc, ct);
        return Task.FromResult<IReadOnlyList<LogHourDto>>(_listHours.Where(kv => kv.Key.List == logListId && kv.Key.Hour >= fromUtc && kv.Key.Hour < toUtc).OrderBy(kv => kv.Key.Hour).Select(kv => kv.Value).ToList());
    }

    public async Task<GenerationReportDto> GenerateAsync(int stationId, GenerationRequestDto request, CancellationToken ct = default)
    {
        // Toutes les listes (complement ADR-0020 du 2026-09-30) : les ecrans d'abord, puis la principale, comme le serveur.
        if (request.AllLists == true && _lists.Any(l => l.Id != 0))
        {
            var parts = new List<(LogListDto List, GenerationReportDto Report)>();
            foreach (var l in _lists.Where(l => l.Id != 0)) parts.Add((l, await GenerateOneAsync(stationId, request with { LogListId = l.Id, AllLists = false })));
            parts.Insert(0, (LogListDto.Main(stationId), await GenerateOneAsync(stationId, request with { LogListId = 0, AllLists = false })));
            return new GenerationReportDto(stationId, request.FromUtc, request.ToUtc, parts.Sum(p => p.Report.HoursGenerated), parts.Sum(p => p.Report.HoursSkipped), parts.Sum(p => p.Report.Entries),
                parts.SelectMany(p => p.Report.Conflicts).ToList(), parts.Sum(p => p.Report.ElapsedSeconds),
                parts.Select(p => new GenerationListReportDto(p.List.Id, p.List.Code, p.List.Name, p.Report.HoursGenerated, p.Report.HoursSkipped, p.Report.Entries)).ToList());
        }
        return await GenerateOneAsync(stationId, request);
    }

    private Task<GenerationReportDto> GenerateOneAsync(int stationId, GenerationRequestDto request, CancellationToken ct = default)
    {
        if (request.LogListId == 0)
        {
            if (!request.KeepManual) return GenerateAsync(stationId, request.FromUtc, request.ToUtc, request.Overwrite, ct);
            int gen = 0, skipped = 0, entries = 0;
            var conflicts = new List<ScheduleConflictDto>();
            for (var t = request.FromUtc; t < request.ToUtc; t = t.AddHours(1))
            {
                if (_hours.TryGetValue(t, out var locked) && locked.State == 0 && VoiceLock(locked) is { } voiceLock) { skipped++; conflicts.Add(voiceLock); continue; }
                if (_hours.TryGetValue(t, out var ex) && (ex.State == 1 || !request.Overwrite || ex.IsManuallyEdited))
                {
                    skipped++;
                    if (ex.IsManuallyEdited && ex.State == 0)
                        conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourLocked, ConflictSeverity.Info, t, null, "Cette heure a été modifiée à la main : elle a été conservée telle quelle.",
                            ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourLocked, ConflictSeverity.Info), "démonstration"));
                    continue;
                }
                var h = Generate(stationId, t, (request.Seed ?? Environment.TickCount) + gen);
                _hours[t] = h; gen++; entries += h.Entries.Count; conflicts.AddRange(h.Conflicts);
            }
            return Task.FromResult(new GenerationReportDto(stationId, request.FromUtc, request.ToUtc, gen, skipped, entries, conflicts, 0.3));
        }
        // Liste separee : un ecran pub de 3 spots par heure couverte par la grille de la liste.
        int n = 0, skip = 0, ent = 0;
        for (var t = request.FromUtc; t < request.ToUtc; t = t.AddHours(1))
        {
            var local = TimeZoneInfo.ConvertTimeFromUtc(t, TimeZoneInfo.Local);
            if (ResolveClock(request.LogListId, local) == 0) continue;
            if (_listHours.TryGetValue((request.LogListId, t), out var ex) && (ex.State == 1 || !request.Overwrite)) { skip++; continue; }
            var list = _lists.First(l => l.Id == request.LogListId);
            var entries = new List<LogEntryDto>();
            for (int i = 0; i < 3; i++)
                entries.Add(new LogEntryDto(_nextId++, t, i, 8000 + i, ItemKind.Ad, $"Spot {i + 1} · annonceur {(t.Hour + i) % 9 + 1}", "", $"/pub/spot{i + 1}.wav", 30_000, new CuePointsDto(0, 30_000, null, null, null, null, null, 0), i == 0 ? 1 : 0, i == 0 ? t.AddMinutes(list.InsertOffsetMin ?? 15) : null, t.AddMinutes(list.InsertOffsetMin ?? 15).AddSeconds(30 * i), 30_000, $"PUB · Annonceur {(t.Hour + i) % 9 + 1}", null, 0)); // source comme la generation du serveur : la campagne
            _listHours[(request.LogListId, t)] = new LogHourDto(stationId, t, 5, "Écran pub", DateTime.UtcNow, 90_000, 0, 0, entries, Array.Empty<ScheduleConflictDto>(), request.LogListId, false);
            n++; ent += entries.Count;
        }
        return Task.FromResult(new GenerationReportDto(stationId, request.FromUtc, request.ToUtc, n, skip, ent, Array.Empty<ScheduleConflictDto>(), 0.2));
    }

    public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, int logListId, CancellationToken ct = default)
        => GenerateAsync(stationId, new GenerationRequestDto(hourStartUtc, hourStartUtc.AddHours(1), true, false, null, logListId), ct);

    // ------------------------------------------------------------------ generation suivie (contrat 1.27)

    /// <summary>Comme un serveur 1.27 : la generation se suit heure par heure (ecrans d'abord, puis la principale), la derniere reste lisible une heure.</summary>
    public bool TracksGenerations => true;

    /// <summary>Temps simule par heure tiree (0 : immediat ; une demonstration peut le monter pour voir la barre avancer).</summary>
    public TimeSpan GenerationHourDelay { get; set; } = TimeSpan.Zero;

    private GenerationJobDto? _lastJob;

    public async Task<GenerationReportDto> RunGenerationAsync(int stationId, GenerationRequestDto request, IProgress<GenerationProgress>? progress = null, CancellationToken ct = default)
    {
        if (_lastJob is { State: GenerationJobState.Running } running)
            throw new GenerationInProgressException(TrackedGeneration.Busy(running, TimeZoneInfo.Local, DateTime.UtcNow), running);
        bool all = request.GeneratesAllLists && _lists.Any(l => l.Id != 0);
        var order = all ? _lists.Where(l => l.Id != 0).Append(LogListDto.Main(stationId)).ToList()
            : new List<LogListDto> { _lists.FirstOrDefault(l => l.Id == request.LogListId) ?? LogListDto.Main(stationId) };
        // Plage d'heures de chaque jour (contrat 1.27), dans le fuseau de la demonstration (celui du poste).
        var window = TrackedGeneration.Window(request);
        var hours = new List<DateTime>();
        for (var t = request.FromUtc; t < request.ToUtc; t = t.AddHours(1)) if (TrackedGeneration.InWindow(t, TimeZoneInfo.Local, window)) hours.Add(t);
        var sw = System.Diagnostics.Stopwatch.StartNew();
        var job = new GenerationJobDto("demo-" + Guid.NewGuid().ToString("N")[..8], stationId, GenerationJobState.Running, CurrentUser, null, DateTime.UtcNow, null,
            request with { AllLists = all }, GenerationStep.Preparing, hours.Count * order.Count, 0, order[0].Name, 1, order.Count);
        _lastJob = job;
        progress?.Report(new GenerationProgress(job));
        var parts = new List<(LogListDto List, GenerationReportDto Report)>();
        int done = 0;
        try
        {
            for (int i = 0; i < order.Count; i++)
            {
                var list = order[i];
                int gen = 0, skipped = 0, entries = 0;
                var conflicts = new List<ScheduleConflictDto>();
                foreach (var h in hours)
                {
                    var r = await GenerateOneAsync(stationId, request with { FromUtc = h, ToUtc = h.AddHours(1), LogListId = list.Id, AllLists = false, HourFrom = null, HourTo = null }, ct);
                    gen += r.HoursGenerated; skipped += r.HoursSkipped; entries += r.Entries; conflicts.AddRange(r.Conflicts);
                    job = job with { Step = GenerationStep.Generating, HoursDone = ++done, ListName = list.Name, ListIndex = i + 1, HourUtc = h };
                    _lastJob = job;
                    progress?.Report(new GenerationProgress(job));
                    if (GenerationHourDelay > TimeSpan.Zero) await Task.Delay(GenerationHourDelay, ct);
                }
                parts.Add((list, new GenerationReportDto(stationId, request.FromUtc, request.ToUtc, gen, skipped, entries, conflicts, 0)));
            }
        }
        catch (Exception ex)
        {
            // Jamais « en cours » pour toujours : la generation suivante doit pouvoir partir.
            _lastJob = job with { State = GenerationJobState.Failed, FinishedUtc = DateTime.UtcNow, Error = ex is OperationCanceledException ? "génération de démonstration abandonnée" : ex.Message };
            throw;
        }
        // Le rapport comme celui du serveur : la principale d'abord dans le detail par liste.
        var ordered = parts.Where(p => p.List.IsMain).Concat(parts.Where(p => !p.List.IsMain)).ToList();
        var report = new GenerationReportDto(stationId, request.FromUtc, request.ToUtc, parts.Sum(p => p.Report.HoursGenerated), parts.Sum(p => p.Report.HoursSkipped),
            parts.Sum(p => p.Report.Entries), ordered.SelectMany(p => p.Report.Conflicts).ToList(), sw.Elapsed.TotalSeconds,
            all ? ordered.Select(p => new GenerationListReportDto(p.List.Id, p.List.Code, p.List.Name, p.Report.HoursGenerated, p.Report.HoursSkipped, p.Report.Entries)).ToList() : null);
        _lastJob = job with { State = GenerationJobState.Succeeded, FinishedUtc = DateTime.UtcNow, Step = GenerationStep.Done, HoursDone = job.HoursTotal, Report = report };
        progress?.Report(new GenerationProgress(_lastJob));
        return report;
    }

    public Task<GenerationJobDto?> CurrentGenerationAsync(int stationId, CancellationToken ct = default)
        => Task.FromResult(_lastJob is { } j && (j.State == GenerationJobState.Running || j.FinishedUtc > DateTime.UtcNow.AddHours(-1)) ? j : null);

    public async Task<GenerationJobDto> FollowGenerationAsync(int stationId, GenerationJobDto job, IProgress<GenerationProgress>? progress = null, CancellationToken ct = default)
    {
        while (_lastJob is { State: GenerationJobState.Running } running && running.Id == job.Id)
        {
            progress?.Report(new GenerationProgress(running));
            await Task.Delay(50, ct);
        }
        var last = _lastJob is { } l && l.Id == job.Id ? l : job;
        progress?.Report(new GenerationProgress(last));
        return last;
    }

    // ------------------------------------------------------------------ regenerer la suite d'une heure chargee (contrat 1.26)

    /// <summary>La demonstration se comporte comme un serveur 1.26 ; faux : comme un serveur plus ancien (le geste reste grise, rien n'est appele).</summary>
    public bool RegeneratesLoaded { get; set; } = true;
    /// <summary>Appels de « Régénérer la suite » (apercus compris).</summary>
    public int LoadedRegenerationCalls { get; private set; }
    /// <summary>Jeton recu au dernier appel (la confirmation renvoie celui de l'apercu ; null pour un apercu).</summary>
    public string? LastPreviewToken { get; private set; }

    public bool RegeneratesLoadedHours => RegeneratesLoaded;

    // ------------------------------------------------------------------ log d'une heure chargee et « Recharger l'heure » (contrat 1.35)

    /// <summary>La demonstration se comporte comme un serveur 1.34 ; faux : comme un serveur plus ancien (log d'une heure chargee en lecture seule).</summary>
    public bool EditsLoaded { get; set; } = true;
    /// <summary>Appels de « Recharger l'heure » (apercus compris) et jeton recu au dernier.</summary>
    public int ReloadCalls { get; private set; }
    public string? LastReloadToken { get; private set; }

    public bool EditsLoadedHours => EditsLoaded;

    /// <summary>Edition enregistree : une heure chargee change de version, la version jouee reste (puce « LOG MODIFIÉ »).</summary>
    private LogHourDto StoreEdit(LogHourDto hour)
        => Store(Retime(hour.State == 1 ? hour with { Version = hour.Version + 1, LoadedVersion = hour.LoadedVersion ?? hour.Version } : hour));

    /// <summary>
    /// « Recharger l'heure » de demonstration (memes refus principaux, memes phrases et meme aller-retour du jeton que le serveur) : sans playlist, la
    /// playlist suit le log des la confirmation ; l'heure n'est plus « LOG modifié ».
    /// </summary>
    public Task<LoadedHourReloadDto> ReloadLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
    {
        if (!EditsLoaded) throw new NotSupportedException(LoadedHourReload.TooOld);
        ReloadCalls++;
        LastReloadToken = previewToken;
        if (!_hours.TryGetValue(hourStartUtc, out var hour)) return Task.FromResult(LoadedHourReloadDto.Refused(hourStartUtc, "heure pas encore générée : générez la programmation d'abord"));
        if (hour.State != 1) return Task.FromResult(LoadedHourReloadDto.Refused(hourStartUtc, "heure pas chargée dans la playlist d'antenne"));
        if (!LoadedHourReload.ChangedSinceLoad(hour)) return Task.FromResult(LoadedHourReloadDto.Refused(hourStartUtc, "rien à recharger : la playlist d'antenne suit déjà le LOG de cette heure"));
        string Local(DateTime utc, string format) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), TimeZoneInfo.Local).ToString(format);
        var none = Array.Empty<LoadedHourLineDto>();
        string token = $"demo-reload-{hour.Version}";
        if (!confirmed)
            return Task.FromResult(new LoadedHourReloadDto(hourStartUtc, false, null, null, 0, none, none, none, none, none, none, Array.Empty<string>(), null,
                LoadedHourReload.Question(Local(hourStartUtc, "HH:mm")), LoadedHourReload.Detail(null, 0, none, none, none, none, none, none), token));
        if (previewToken is not null && previewToken != token) return Task.FromResult(LoadedHourReloadDto.Refused(hourStartUtc, LoadedHourReload.PreviewChanged));
        Store(hour with { LoadedVersion = hour.Version });
        return Task.FromResult(new LoadedHourReloadDto(hourStartUtc, true, null, null, 0, none, none, none, none, none, none, Array.Empty<string>(),
            $"heure {Local(hourStartUtc, "HH")}h rechargée"));
    }

    // ------------------------------------------------------------------ heure libre et retrait d'un ecran (contrat 1.29)

    /// <summary>La demonstration se comporte comme un serveur 1.29 ; faux : comme un serveur plus ancien (gestes masques, rien n'est appele).</summary>
    public bool FreeHours { get; set; } = true;
    /// <summary>Appels des deux gestes (marquer ou demarquer, retirer un ecran).</summary>
    public int FreeHourCalls { get; private set; }

    public bool SupportsFreeHours => FreeHours;

    /// <summary>La demonstration marque aussi une heure chargee pas encore commencee, comme un serveur 1.31 ; faux : comme un serveur 1.29 a 1.30.</summary>
    public bool LoadedFreeHours { get; set; } = true;

    public bool SupportsLoadedFreeHours => FreeHours && LoadedFreeHours;

    // ------------------------------------------------------------------ creneau Condition (contrat 1.30)

    /// <summary>La demonstration se comporte comme un serveur 1.30 ; faux : comme un serveur plus ancien (nature grisee, rien n'est envoye).</summary>
    public bool ConditionSlots { get; set; } = true;

    public bool SupportsConditionSlots => ConditionSlots;

    /// <summary>Memes refus et meme effet que le serveur : heure planifiee seulement, heures fixes internes retirees, duree ecrite comme une information.</summary>
    public Task<LogHourDto> SetHourFreeAsync(int stationId, DateTime hourStartUtc, bool isFree, CancellationToken ct = default)
    {
        if (!FreeHours) throw new NotSupportedException(FreeHourRules.TooOld);
        FreeHourCalls++;
        string verb = isFree ? "marquée" : "démarquée";
        HoursIn(1, hourStartUtc, hourStartUtc.AddHours(1));
        // Heure chargee (contrat 1.31) : marquee tant qu'elle n'a pas commence ; la demonstration juge sur l'horloge (le serveur, sur la playlist).
        var hour = SupportsLoadedFreeHours && _hours.TryGetValue(hourStartUtc, out var loaded) && loaded.State == 1
            ? FreeHourOnAirRules.BeforeItsStart(hourStartUtc, DateTime.UtcNow) ? loaded
                : throw new InvalidOperationException($"L'heure de {Local(hourStartUtc):HH} h a déjà commencé à l'antenne : elle ne peut plus être {verb} heure libre.")
            : PlannedHour(hourStartUtc, verb);
        if (hour.IsFree == isFree) return Task.FromResult(hour);
        if ((isFree || hour.State == 1) && _hours.TryGetValue(hourStartUtc.AddHours(1), out var next) && next.State == 1)
            throw new InvalidOperationException($"L'heure qui suit celle de {Local(hourStartUtc):HH} h est déjà chargée dans la playlist d'antenne : {Local(hourStartUtc):HH} h ne peut plus être {verb} heure libre. "
                + (isFree ? "Retirez d'abord l'heure suivante de la playlist (elle reviendra à son heure), puis marquez celle-ci." : "Retirez d'abord l'heure suivante de la playlist, puis réessayez."));
        return Task.FromResult(Store(Retime(hour with { IsFree = isFree, IsManuallyEdited = true, Version = hour.Version + 1, EditedBy = CurrentUser, EditedAtUtc = DateTime.UtcNow })));
    }

    /// <summary>« Retirer l'écran de cette heure » : l'heure de l'ecran est videe dans sa liste, ses copies quittent l'heure principale.</summary>
    public Task<LogHourDto> RemoveScreenFromHourAsync(int stationId, DateTime hourStartUtc, int listId, CancellationToken ct = default)
    {
        if (!FreeHours) throw new NotSupportedException(FreeHourRules.TooOld);
        if (listId == LogListDto.MainId) throw new ArgumentException("La liste principale n'est pas un écran.");
        FreeHourCalls++;
        var hour = PlannedHour(hourStartUtc, null);
        if (_listHours.TryGetValue((listId, hourStartUtc), out var screen))
        {
            if (screen.State == 1) throw new InvalidOperationException($"L'écran de {Local(hourStartUtc):HH} h est déjà passé à l'antenne (inséré par son événement) : il ne peut plus être retiré de l'heure.");
            _listHours[(listId, hourStartUtc)] = screen with { Entries = Array.Empty<LogEntryDto>(), IsManuallyEdited = true, Version = screen.Version + 1, EditedBy = CurrentUser, EditedAtUtc = DateTime.UtcNow, State = 0 };
        }
        if (!hour.Entries.Any(e => e.ScreenListId == listId)) return Task.FromResult(hour);
        return Task.FromResult(Store(Retime(hour with { Entries = hour.Entries.Where(e => e.ScreenListId != listId).ToList() })));
    }

    // ------------------------------------------------------------------ ecrans dans une heure du LOG (contrat 1.34)

    /// <summary>La demonstration se comporte comme un serveur 1.31 ; faux : comme un serveur plus ancien (gestes grises, rien n'est appele).</summary>
    public bool ScreenEdits { get; set; } = true;
    /// <summary>Appels des deux gestes (retirer une ligne d'un ecran, deplacer un ecran).</summary>
    public int ScreenEditCalls { get; private set; }

    public bool SupportsScreenEditsInHour => ScreenEdits;

    /// <summary>Meme regle que le serveur : la copie designee, le meme rang dans l'heure de l'ecran ; une heure fixe passe a la ligne suivante.</summary>
    public Task<LogHourDto> RemoveScreenLineFromHourAsync(int stationId, DateTime hourStartUtc, int listId, long entryId, CancellationToken ct = default)
    {
        if (!ScreenEdits) throw new NotSupportedException(ScreenInHourRules.TooOld);
        ScreenEditCalls++;
        var hour = PlannedHour(hourStartUtc, null);
        var entries = hour.Entries.ToList();
        var copies = ScreenBlocks.Lines(entries, listId, e => e.ScreenListId);
        int k = copies.FindIndex(i => entries[i].Id == entryId);
        if (k < 0) throw new KeyNotFoundException("Cette ligne n'est plus dans l'écran : relisez l'heure.");
        int at = copies[k];
        var gone = entries[at];
        entries.RemoveAt(at);
        if (gone.Timing != 0 && at < entries.Count && entries[at].ScreenListId == listId) entries[at] = entries[at] with { Timing = gone.Timing, FixedTimeUtc = gone.FixedTimeUtc };
        if (_listHours.TryGetValue((listId, hourStartUtc), out var screen) && k < screen.Entries.Count)
            _listHours[(listId, hourStartUtc)] = screen with { Entries = screen.Entries.Where((_, i) => i != k).ToList(), IsManuallyEdited = true, Version = screen.Version + 1, EditedBy = CurrentUser, EditedAtUtc = DateTime.UtcNow };
        return Task.FromResult(Store(Retime(hour with { Entries = entries, IsManuallyEdited = true, Version = hour.Version + 1, EditedBy = CurrentUser, EditedAtUtc = DateTime.UtcNow })));
    }

    /// <summary>Meme regle que le serveur : le bloc entier, jamais au milieu d'un autre ecran ; l'heure fixe reste au meme instant (la ligne qui prend la place en herite).</summary>
    public Task<LogHourDto> MoveScreenInHourAsync(int stationId, DateTime hourStartUtc, int listId, int position, int? expectedVersion, ScreenMoveTiming timing = ScreenMoveTiming.Ask, CancellationToken ct = default)
    {
        if (!ScreenEdits) throw new NotSupportedException(ScreenInHourRules.TooOld);
        ScreenEditCalls++;
        var hour = PlannedHour(hourStartUtc, null);
        if (expectedVersion is { } v && v != hour.Version) throw new InvalidOperationException($"L'heure a été modifiée entre-temps (version {hour.Version}) : relisez-la, puis recommencez.");
        var (entries, heir, cutTitle, cutMs) = PlanMove(hour, listId, position);
        if (cutMs > 0)
        {
            if (timing == ScreenMoveTiming.Ask) throw new InvalidOperationException($"L'heure fixe couperait « {cutTitle} » : choisissez de la garder ou de la rendre souple.");
            if (timing == ScreenMoveTiming.MakeSoft) entries[heir!.Value] = entries[heir.Value] with { Timing = 2 };
        }
        return Task.FromResult(Store(Retime(hour with { Entries = entries, IsManuallyEdited = true, Version = hour.Version + 1, EditedBy = CurrentUser, EditedAtUtc = DateTime.UtcNow })));
    }

    public Task<ScreenMovePreviewDto> PreviewScreenMoveAsync(int stationId, DateTime hourStartUtc, int listId, int position, CancellationToken ct = default)
    {
        if (!ScreenEdits) throw new NotSupportedException(ScreenInHourRules.TooOld);
        var hour = PlannedHour(hourStartUtc, null);
        var fixedAt = hour.Entries.FirstOrDefault(e => e.ScreenListId == listId) is { Timing: not 0 } f ? f.FixedTimeUtc : null;
        var (entries, heir, cutTitle, cutMs) = PlanMove(hour, listId, position);
        return Task.FromResult(new ScreenMovePreviewDto(entries.FindIndex(e => e.ScreenListId == listId), fixedAt,
            heir is { } i ? ViewModels.TimeText.ItemLabel(entries[i].Artist, entries[i].Title) : null, cutTitle, cutMs));
    }

    /// <summary>Meme regle que le serveur : bloc deplace, heure fixe a la ligne qui prend sa place, et la coupure que ce repere ferait (calcul a blanc).</summary>
    private static (List<LogEntryDto> Entries, int? Heir, string? CutTitle, int CutMs) PlanMove(LogHourDto hour, int listId, int position)
    {
        var entries = hour.Entries.ToList();
        var lines = ScreenBlocks.Lines(entries, listId, e => e.ScreenListId);
        if (lines.Count == 0) throw new KeyNotFoundException("L'écran n'est plus dans l'heure : relisez l'heure.");
        if (!ScreenBlocks.IsContiguous(entries, listId, e => e.ScreenListId)) throw new InvalidOperationException("Les lignes de l'écran ne se suivent plus : relisez l'heure.");
        int start = lines[0];
        var block = entries.GetRange(start, lines.Count);
        entries.RemoveRange(start, lines.Count);
        int dest = ScreenBlocks.Snap(entries, position, e => e.ScreenListId, before: position <= start);
        long? heirId = null;
        int timing = block[0].Timing;
        var fixedAt = block[0].FixedTimeUtc;
        if (dest != start && timing != 0)
        {
            if (start < entries.Count && entries[start].Timing == 0) { entries[start] = entries[start] with { Timing = timing, FixedTimeUtc = fixedAt }; heirId = entries[start].Id; }
            block[0] = block[0] with { Timing = 0, FixedTimeUtc = null };
        }
        entries.InsertRange(dest, block);
        int? heir = heirId is { } id ? entries.FindIndex(e => e.Id == id) : null;
        if (heir is not { } h || timing != 1 || h == 0 || fixedAt is not { } f) return (entries, heir, null, 0);
        var dry = entries.ToList();
        dry[h] = dry[h] with { Timing = 0, FixedTimeUtc = null };
        var natural = Retime(hour with { Entries = dry }).Entries[h].ScheduledAtUtc;
        long cut = (long)(natural - f).TotalMilliseconds;
        return cut > 1000 ? (entries, heir, ViewModels.TimeText.ItemLabel(entries[h - 1].Artist, entries[h - 1].Title), (int)cut) : (entries, heir, null, 0);
    }

    private static DateTime Local(DateTime utc) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), TimeZoneInfo.Local);

    /// <summary>Heure principale planifiee, ou le refus du serveur (pas generee, chargee, passee).</summary>
    private LogHourDto PlannedHour(DateTime hourStartUtc, string? freeVerb)
    {
        HoursIn(1, hourStartUtc, hourStartUtc.AddHours(1));
        if (!_hours.TryGetValue(hourStartUtc, out var hour)) throw new ArgumentException("Cette heure n'est pas encore générée : générez la programmation d'abord.");
        string label = $"{Local(hourStartUtc):HH} h";
        string what = freeVerb is null ? "" : $" : elle ne peut plus être {freeVerb} heure libre";
        if (hour.State == 1)
            throw new InvalidOperationException(freeVerb is null ? $"L'heure de {label} est déjà chargée dans la playlist d'antenne : l'écran ne se retire plus d'ici. S'il y est déjà, retirez ses lignes de la playlist d'antenne."
                : $"L'heure de {label} est déjà chargée dans la playlist d'antenne{what}.");
        if (hourStartUtc.AddHours(1) <= DateTime.UtcNow) throw new InvalidOperationException($"L'heure de {label} est passée{what}.");
        return hour;
    }

    /// <summary>L'heure entre dans la playlist d'antenne (demonstration : elle devient « chargée », comme au chargement de H:45).</summary>
    public void MarkLoaded(DateTime hourStartUtc)
    {
        HoursIn(1, hourStartUtc, hourStartUtc.AddHours(1));
        if (_hours.TryGetValue(hourStartUtc, out var h)) _hours[hourStartUtc] = h with { State = 1, LoadedVersion = h.Version };
    }

    /// <summary>
    /// « Régénérer la suite » de demonstration (memes refus, memes phrases et meme aller-retour du jeton d'apercu que le serveur) : sans playlist, l'heure
    /// suit son log ; ce qui est parti est passe, ce qui part dans moins de 20 s est garde, les voix et leurs voisines aussi. La suite va de la premiere
    /// ligne a venir remplacable a la premiere ligne gardee (elle et ce qui la suit ne bougent pas) ; ses titres musicaux sont tires a nouveau,
    /// l'habillage et les ecrans de la suite restent.
    /// </summary>
    public Task<LoadedHourRegenerationDto> RegenerateLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
    {
        if (!RegeneratesLoaded) throw new NotSupportedException(LoadedHourRegeneration.TooOld);
        LoadedRegenerationCalls++;
        LastPreviewToken = previewToken;
        var now = DateTime.UtcNow;
        if (!_hours.TryGetValue(hourStartUtc, out var hour)) return Task.FromResult(LoadedHourRegenerationDto.Refused(hourStartUtc, "heure pas encore générée : générez la programmation d'abord"));
        if (hour.State != 1) return Task.FromResult(LoadedHourRegenerationDto.Refused(hourStartUtc, "heure pas chargée dans la playlist d'antenne : « Régénérer l'heure » la tire à nouveau en entier"));
        if (hourStartUtc.AddHours(1) <= now) return Task.FromResult(LoadedHourRegenerationDto.Refused(hourStartUtc, "heure passée : plus rien à venir"));
        var lines = hour.Entries.OrderBy(e => e.Position).ToList();
        var guard = now + LoadedHourRegeneration.ImminentGuard;
        var reasons = new Dictionary<long, string>();
        for (int i = 0; i < lines.Count; i++)
        {
            var e = lines[i];
            if (e.ScheduledAtUtc <= now) continue;
            if (e.ScheduledAtUtc < guard) reasons[e.Id] = LoadedHourRegeneration.KeptImminent;
            else if ((e.Kind == ItemKind.Voicetrack && e.MediaItemId is not null) || e.Overlay is not null) reasons[e.Id] = LoadedHourRegeneration.KeptVoice;
            if (e.Kind == ItemKind.Voicetrack && e.MediaItemId is not null)
                foreach (int j in new[] { i - 1, i + 1 })
                    if (j >= 0 && j < lines.Count && lines[j].ScheduledAtUtc > now) reasons.TryAdd(lines[j].Id, LoadedHourRegeneration.KeptNextToVoice);
        }
        // La suite : de la premiere ligne a venir remplacable a la premiere ligne gardee qui la suit.
        var future = lines.Where(e => e.ScheduledAtUtc > now).ToList();
        int first = future.FindIndex(e => !reasons.ContainsKey(e.Id));
        var region = first < 0 ? new List<LogEntryDto>() : future.Skip(first).TakeWhile(e => !reasons.ContainsKey(e.Id)).ToList();
        var stop = first < 0 || first + region.Count >= future.Count ? null : future[first + region.Count];
        var after = stop is null ? new List<LogEntryDto>() : future.Skip(first + region.Count + 1).ToList();
        foreach (var e in after) reasons.TryAdd(e.Id, LoadedHourRegeneration.KeptAfterStop);

        LoadedHourLineDto Line(LogEntryDto e, string? reason = null) => new(e.Id, e.Kind, e.Title, e.Artist, e.ScheduledAtUtc, e.AirLengthMs, reason);
        int done = lines.Count(e => e.ScheduledAtUtc <= now);
        var kept = lines.Where(e => reasons.ContainsKey(e.Id)).Select(e => Line(e, reasons[e.Id])).ToList();
        var replaced = region.Where(e => e.Kind == ItemKind.Music && e.ScreenListId is null).ToList();
        string clock = hour.ClockName ?? "Standard";
        if (replaced.Count == 0)
            return Task.FromResult(new LoadedHourRegenerationDto(hourStartUtc, false, "rien à régénérer : tout ce qui reste à venir de cette heure est gardé tel quel", null, clock, hour.MusicTemplateName, done,
                Array.Empty<LoadedHourLineDto>(), kept, Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>()));
        var from = region[0].ScheduledAtUtc;
        DateTime? until = stop?.ScheduledAtUtc;
        string token = $"demo-{hour.Version}-{string.Join(",", region.Select(e => e.Id))}-{stop?.Id}";
        string Local(DateTime utc, string format) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), TimeZoneInfo.Local).ToString(format);
        string? untilLocal = until is { } u ? Local(u, "HH:mm:ss") : null;
        if (!confirmed)
            return Task.FromResult(new LoadedHourRegenerationDto(hourStartUtc, false, null, from, clock, hour.MusicTemplateName, done, replaced.Select(e => Line(e)).ToList(), kept,
                Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>(), null,
                LoadedHourRegeneration.Question(Local(hourStartUtc, "HH:mm")),
                LoadedHourRegeneration.Detail(Local(from, "HH:mm:ss"), replaced.Count, clock, done, kept, untilLocal, stop is null ? null : kept.First(k => k.PlaylistEntryId == stop.Id), after.Count),
                until, after.Count, token));
        if (previewToken is not null && previewToken != token)
            return Task.FromResult(new LoadedHourRegenerationDto(hourStartUtc, false, LoadedHourRegeneration.PreviewChanged, null, clock, hour.MusicTemplateName, done,
                Array.Empty<LoadedHourLineDto>(), kept, Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>()));

        var rng = new Random(unchecked(_seed * 397 + (int)(now.Ticks % 100_000)));
        var used = lines.Select(e => e.Title).ToHashSet();
        var fresh = Pool.Where(p => !used.Contains(p.Title)).OrderBy(_ => rng.Next()).ToList();
        var replacedIds = replaced.Select(e => e.Id).ToHashSet();
        var added = new List<LogEntryDto>();
        int k = 0;
        var entries = lines.Select(e =>
        {
            if (!replacedIds.Contains(e.Id)) return e;
            var p = fresh.Count == 0 ? Pool[rng.Next(Pool.Length)] : fresh[k++ % fresh.Count];
            var n = Music(_nextId++, hourStartUtc, p, e.Position, e.Timing, e.FixedTimeUtc, e.SourceLabel, "régénéré");
            added.Add(n);
            return n;
        }).ToList();
        string span = untilLocal is null ? $"à partir de {Local(from, "HH:mm:ss")}" : $"de {Local(from, "HH:mm:ss")} à {untilLocal}";
        var conflicts = hour.Conflicts.Append(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hourStartUtc, null,
            $"Suite de l'heure régénérée le {Local(now, "dd/MM")} à {Local(now, "HH:mm")} par {CurrentUser} · v{hour.Version + 1} : {replaced.Count} élément(s) remplacé(s) {span}")).ToList();
        var stored = Store(Retime(hour with { Entries = entries, Conflicts = conflicts, Version = hour.Version + 1, EditedBy = CurrentUser, EditedAtUtc = now }));
        var addedLines = stored.Entries.Where(e => added.Any(a => a.Id == e.Id)).Select(e => Line(e)).ToList();
        return Task.FromResult(new LoadedHourRegenerationDto(hourStartUtc, true, null, from, clock, hour.MusicTemplateName, done, replaced.Select(e => Line(e)).ToList(), kept, addedLines,
            Array.Empty<ScheduleConflictDto>(), $"suite de l'heure {Local(hourStartUtc, "HH")}h régénérée {span} : {addedLines.Count} élément(s) tiré(s), {replaced.Count} remplacé(s)"
                + (kept.Count == 0 ? "" : $", {kept.Count} gardé(s)"), UntilUtc: until, Untouched: after.Count));
    }

    public Task<string> ExportHourAsync(int stationId, DateTime hourStartUtc, string format, int logListId = 0, CancellationToken ct = default)
    {
        var hour = (logListId == 0 ? _hours.GetValueOrDefault(hourStartUtc) : _listHours.GetValueOrDefault((logListId, hourStartUtc))) ?? throw new ArgumentException("Heure non générée");
        var sb = new System.Text.StringBuilder();
        if (format.Equals("m3u", StringComparison.OrdinalIgnoreCase))
        {
            sb.Append("#EXTM3U\n");
            foreach (var e in hour.Entries) sb.Append($"#EXTINF:{e.DurationMs / 1000},{e.Artist} - {e.Title}\n{e.FilePath}\n");
        }
        else
        {
            sb.Append($"<LogHour version=\"1\" stationId=\"{stationId}\" hourStartUtc=\"{hourStartUtc:O}\" logListId=\"{logListId}\">\n");
            foreach (var e in hour.Entries) sb.Append($"  <Entry kind=\"{e.Kind}\" title=\"{System.Security.SecurityElement.Escape(e.Title)}\" artist=\"{System.Security.SecurityElement.Escape(e.Artist)}\" filePath=\"{System.Security.SecurityElement.Escape(e.FilePath)}\" durationMs=\"{e.DurationMs}\" timing=\"{e.Timing}\" />\n");
            sb.Append("</LogHour>\n");
        }
        return Task.FromResult(sb.ToString());
    }

    public Task<LogHourDto> ImportHourAsync(int stationId, DateTime hourStartUtc, string content, int logListId = 0, CancellationToken ct = default)
    {
        // Demonstration : les lignes importees remplacent l'heure par des titres du pool (le serveur fait la vraie resolution).
        int count = content.Split('\n').Count(l => l.Length > 0 && !l.StartsWith('#') && !l.TrimStart().StartsWith('<'));
        if (content.TrimStart().StartsWith('<')) count = System.Text.RegularExpressions.Regex.Matches(content, "<Entry ").Count;
        if (count == 0) throw new ArgumentException("Fichier vide ou non reconnu");
        var entries = new List<LogEntryDto>();
        for (int i = 0; i < count; i++) entries.Add(Music(_nextId++, hourStartUtc, Pool[i % Pool.Length], i, 0, null, "import", "importé"));
        var dto = Retime(new LogHourDto(stationId, hourStartUtc, null, "import", DateTime.UtcNow, 0, 0, 0, entries, Array.Empty<ScheduleConflictDto>(), logListId, true));
        if (logListId == 0) _hours[hourStartUtc] = dto; else _listHours[(logListId, hourStartUtc)] = dto;
        return Task.FromResult(dto);
    }

    public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<LogHourDto>>(HoursIn(stationId, fromUtc, toUtc));

    /// <summary>Fin de la programmation de demonstration : minuit (heure locale) apres le lendemain.</summary>
    private static DateTime GeneratedUntilUtc() => LocalMidnightUtc(DateOnly.FromDateTime(DateTime.Now).AddDays(2), TimeZoneInfo.Local);

    /// <summary>Heures de la liste principale de la periode, generees a la premiere lecture (journee courante et lendemain).</summary>
    private List<LogHourDto> HoursIn(int stationId, DateTime fromUtc, DateTime toUtc)
    {
        var list = new List<LogHourDto>();
        for (var t = fromUtc; t < toUtc; t = t.AddHours(1))
        {
            if (!_hours.TryGetValue(t, out var h))
            {
                // Journee courante et lendemain generes (le lendemain en entier : ses voix se preparent la veille) ; au-dela, rien (pour montrer les
                // heures non generees).
                if (t >= GeneratedUntilUtc() || t < DateTime.UtcNow.AddHours(-30)) continue;
                h = Generate(stationId, t, _seed);
                _hours[t] = h;
            }
            list.Add(h);
        }
        return list;
    }

    /// <summary>
    /// Fiche d'un element de la mediatheque de demonstration (poste Avalonia : l'element insere depuis le volet Médiathèque du LOG est
    /// bien celui choisi) ; null = un titre du pool, comme avant.
    /// </summary>
    public Func<long, CancellationToken, Task<MediaDetailDto?>>? MediaLookup { get; set; }

    public async Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default)
    {
        if (!_hours.TryGetValue(hourStartUtc, out var hour) || !(hour.State == 0 || (hour.State == 1 && EditsLoaded))) throw new ArgumentException("Heure non planifiée ou déjà chargée");
        var entries = hour.Entries.ToList();
        int idx = Math.Clamp(position, 0, entries.Count);
        var detail = MediaLookup is { } lookup ? await lookup(mediaItemId, ct) : null;
        if (detail is not null)
        {
            if (detail.IsMissing) throw new ArgumentException("Fichier manquant : cet élément ne se programme pas");
            int air = Radio.Automation.AirTime.LineMs(detail.Kind, detail.FilePath, detail.Cues, detail.DurationMs);
            entries.Insert(idx, new LogEntryDto(_nextId++, hour.HourStartUtc, idx, detail.Id, detail.Kind, detail.Title, detail.Artist, detail.FilePath, detail.DurationMs, detail.Cues,
                0, null, hour.HourStartUtc, air, "manuel", "ajouté à la main", 0));
        }
        else entries.Insert(idx, Music(_nextId++, hour.HourStartUtc, Pool[(int)(Math.Abs(mediaItemId) % Pool.Length)], idx, 0, null, "manuel", "ajouté à la main"));
        // Comme le serveur, l'heure modifiee a la main le dit dans sa ligne d'audit (poste Avalonia, avec la mediatheque de demonstration).
        var edited = detail is null ? hour with { Entries = entries } : hour with { Entries = entries, IsManuallyEdited = true, EditedBy = "démo", EditedAtUtc = DateTime.UtcNow };
        return StoreEdit(edited);
    }

    public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default)
    {
        var (hour, index) = Find(entryId, loadedEdit: true);
        var rng = new Random(unchecked((int)entryId * 31 + 5));
        var old = hour.Entries[index];
        var p = Pool[rng.Next(Pool.Length)];
        var entries = hour.Entries.ToList();
        entries[index] = Music(_nextId++, hour.HourStartUtc, p, old.Position, old.Timing, old.FixedTimeUtc, old.SourceLabel, "remplacé");
        return Task.FromResult(StoreEdit(hour with { Entries = entries }));
    }

    public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default)
    {
        var (hour, index) = Find(entryId, loadedEdit: true);
        var entries = hour.Entries.ToList();
        var removed = entries[index];
        entries.RemoveAt(index);
        if (removed.Timing != 0 && index < entries.Count && entries[index].Timing == 0) entries[index] = entries[index] with { Timing = removed.Timing, FixedTimeUtc = removed.FixedTimeUtc };
        return Task.FromResult(StoreEdit(hour with { Entries = entries }));
    }

    public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default)
    {
        var (hour, index) = Find(entryId, loadedEdit: true);
        var entries = hour.Entries.ToList();
        var e = entries[index];
        entries.RemoveAt(index);
        if (e.Timing != 0)
        {
            if (index < entries.Count && entries[index].Timing == 0) entries[index] = entries[index] with { Timing = e.Timing, FixedTimeUtc = e.FixedTimeUtc };
            e = e with { Timing = 0, FixedTimeUtc = null };
        }
        // Comme le serveur 1.34 : jamais au milieu d'un ecran, avant lui en remontant, apres lui en descendant.
        entries.Insert(ScreenBlocks.Snap(entries, newPosition, x => x.ScreenListId, before: newPosition < index), e);
        return Task.FromResult(StoreEdit(hour with { Entries = entries }));
    }

    public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default)
    {
        int seed = Environment.TickCount;
        int generated = 0, skipped = 0, entries = 0;
        var conflicts = new List<ScheduleConflictDto>();
        for (var t = fromUtc; t < toUtc; t = t.AddHours(1))
        {
            if (_hours.TryGetValue(t, out var existing) && (existing.State == 1 || !overwrite)) { skipped++; continue; }
            if (existing is { State: 0 } && VoiceLock(existing) is { } voiceLock) { skipped++; conflicts.Add(voiceLock); continue; }
            var h = Generate(stationId, t, seed + generated);
            _hours[t] = h;
            generated++;
            entries += h.Entries.Count;
            conflicts.AddRange(h.Conflicts);
        }
        return Task.FromResult(new GenerationReportDto(stationId, fromUtc, toUtc, generated, skipped, entries, conflicts, 0.4));
    }

    public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default)
        => GenerateAsync(stationId, hourStartUtc, hourStartUtc.AddHours(1), true, ct);

    // ------------------------------------------------------------------ voice track libre (complement ADR-0014 du 2026-10-01)

    /// <summary>Pose, deplace ou retire la voix posee pendant une ligne : memes refus que le serveur (commande, voice track, decalage hors de l'element).</summary>
    public Task<LogHourDto> SetOverlayAsync(int stationId, long entryId, VoiceOverlayDto? overlay, CancellationToken ct = default)
    {
        var (hour, index) = Find(entryId);
        var e = hour.Entries[index];
        VoiceOverlayDto? placed = null;
        if (overlay is not null)
        {
            if (!VoiceOverlayRules.CanHost(e.Kind, e.FilePath)) throw new ArgumentException("Cette ligne ne peut pas porter de voix (commande ou voice track).");
            placed = VoiceOverlayRules.Normalize(overlay);
            var errors = VoiceOverlayRules.Validate(placed, e.AirLengthMs);
            if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));
        }
        var entries = hour.Entries.ToList();
        entries[index] = e with { Overlay = placed };
        return Task.FromResult(Store(hour with { Entries = entries, IsManuallyEdited = true, EditedBy = "démo", EditedAtUtc = DateTime.UtcNow }));
    }

    /// <summary>Ligne voice track deposee, inseree avant (elle reprend l'heure de la ligne) ou apres une ligne (marqueurs revises du precedent).</summary>
    public Task<LogHourDto> InsertVoiceTrackAsync(int stationId, long anchorEntryId, bool before, VoiceTrackDto track, CuePointsDto? previousCues, VoiceDuckDto? duck, CancellationToken ct = default)
    {
        var (hour, index) = Find(anchorEntryId);
        var entries = hour.Entries.ToList();
        var anchor = entries[index];
        var vt = new LogEntryDto(_nextId++, hour.HourStartUtc, 0, track.MediaItemId, ItemKind.Voicetrack, track.Title, Radio.Contracts.VoiceTrackConventions.Artist, track.FilePath, track.DurationMs, track.Cues,
            0, null, hour.HourStartUtc, Radio.Automation.AirTime.LineMs(ItemKind.Voicetrack, track.FilePath, track.Cues, track.DurationMs), "VT", "voice track inséré à la main", 0, Duck: duck);
        if (before)
        {
            if (anchor.Timing != 0) { vt = vt with { Timing = anchor.Timing, FixedTimeUtc = anchor.FixedTimeUtc }; entries[index] = anchor with { Timing = 0, FixedTimeUtc = null }; }
            entries.Insert(index, vt);
        }
        else
        {
            if (previousCues is not null)
            {
                var cues = anchor.Cues with { SegueMs = previousCues.SegueMs ?? anchor.Cues.SegueMs, FadeOutMs = previousCues.FadeOutMs ?? anchor.Cues.FadeOutMs };
                entries[index] = anchor with { Cues = cues, AirLengthMs = Radio.Automation.AirTime.LineMs(anchor.Kind, anchor.FilePath, cues, anchor.DurationMs) };
            }
            entries.Insert(index + 1, vt);
        }
        return Task.FromResult(Store(Retime(hour with { Entries = entries, IsManuallyEdited = true, EditedBy = "démo", EditedAtUtc = DateTime.UtcNow })));
    }

    // ------------------------------------------------------------------ voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02)

    /// <summary>
    /// Voix a preparer, comme le serveur : jours locaux, heures qui portent une voix (emplacements vides ou remplis, voix libres, voix posees),
    /// precedent et suivant qui s'entendent a travers les heures contigues (pour le precedent d'un emplacement rempli, ses marqueurs d'avant la
    /// prise), heures chargees, commencees ou passees non modifiables, totaux.
    /// </summary>
    public Task<VoiceTrackScheduleDto> GetVoiceTrackScheduleAsync(int stationId, DateOnly from, int days = 1, CancellationToken ct = default)
    {
        if (days < 1 || days > VoiceSlotRules.MaxDays) throw new ArgumentException($"période invalide : de 1 à {VoiceSlotRules.MaxDays} jours");
        var tz = TimeZoneInfo.Local;
        var now = DateTime.UtcNow;
        var result = new List<VoiceTrackScheduleDayDto>();
        for (int d = 0; d < days; d++)
        {
            var date = from.AddDays(d);
            var hours = HoursIn(stationId, LocalMidnightUtc(date, tz), LocalMidnightUtc(date.AddDays(1), tz));
            var hourDtos = new List<VoiceTrackScheduleHourDto>();
            foreach (var h in hours)
            {
                var ordered = h.Entries.OrderBy(e => e.Position).ToList();
                bool editable = h.State == 0 && h.HourStartUtc > now;
                string? reason = h.State != 0 ? "heure chargée dans la playlist d'antenne" : h.HourStartUtc.AddHours(1) <= now ? "heure passée" : h.HourStartUtc <= now ? "heure commencée" : null;
                var items = new List<VoiceTrackScheduleItemDto>();
                for (int i = 0; i < ordered.Count; i++)
                {
                    var e = ordered[i];
                    var voice = _voices.GetValueOrDefault(e.Id);
                    int offset = (int)(e.ScheduledAtUtc - h.HourStartUtc).TotalMilliseconds;
                    if (e.IsVoiceSlot)
                    {
                        bool empty = e.IsEmptyVoiceSlot;
                        var previous = Context(h, ordered, i, -1);
                        if (!empty && previous is not null && _revisions.TryGetValue(e.Id, out var rev) && rev.PreviousId == previous.LogEntryId) previous = previous with { Cues = rev.Cues };
                        items.Add(new VoiceTrackScheduleItemDto(e.Id, VoiceTrackScheduleKind.Slot, empty ? VoiceTrackScheduleState.ToRecord : VoiceTrackScheduleState.Recorded, h.HourStartUtc,
                            e.Position, offset, e.ScheduledAtUtc, e.SourceLabel, empty ? VoiceSlotRules.Nominal(e.VoiceSlotMs) : e.AirLengthMs, e.VoiceSlotMs, e.MediaItemId,
                            empty ? null : e.Title, voice?.RecordedBy, voice?.RecordedAtUtc, editable, previous, Context(h, ordered, i, +1)));
                    }
                    else if (e.Kind == ItemKind.Voicetrack)
                        items.Add(new VoiceTrackScheduleItemDto(e.Id, VoiceTrackScheduleKind.Free, VoiceTrackScheduleState.Recorded, h.HourStartUtc, e.Position, offset, e.ScheduledAtUtc, null,
                            e.AirLengthMs, null, e.MediaItemId, e.Title, voice?.RecordedBy ?? CurrentUser, voice?.RecordedAtUtc, editable, Context(h, ordered, i, -1), Context(h, ordered, i, +1)));
                    if (e.Overlay is { } o)
                        items.Add(new VoiceTrackScheduleItemDto(e.Id, VoiceTrackScheduleKind.Overlay, VoiceTrackScheduleState.Recorded, h.HourStartUtc, e.Position, offset + o.OffsetMs,
                            e.ScheduledAtUtc.AddMilliseconds(o.OffsetMs), null, o.VoiceMs, null, o.MediaItemId, o.Title, "julie", now.Date.AddDays(-1).AddHours(16), editable,
                            Context(h, ordered, i, -1), Context(h, ordered, i, +1), ToContext(e), o.OffsetMs));
                }
                if (items.Count == 0) continue;
                var local = TimeZoneInfo.ConvertTimeFromUtc(h.HourStartUtc, tz);
                var (toRecord, recorded, toRecordMs, recordedMs) = Totals(items);
                hourDtos.Add(new VoiceTrackScheduleHourDto(h.HourStartUtc, DateOnly.FromDateTime(local), local.Hour, h.State, editable, reason, toRecord, recorded, toRecordMs, recordedMs, items));
            }
            var all = hourDtos.SelectMany(x => x.Items).ToList();
            var (dr, drec, drMs, drecMs) = Totals(all);
            result.Add(new VoiceTrackScheduleDayDto(date, hours.Count, dr, drec, drMs, drecMs, hourDtos));
        }
        var every = result.SelectMany(x => x.Hours).SelectMany(x => x.Items).ToList();
        var (r, rec, rMs, recMs) = Totals(every);
        return Task.FromResult(new VoiceTrackScheduleDto(stationId, "DEMO", tz.Id, from, from.AddDays(days - 1), now, r, rec, rMs, recMs, result));

        static (int, int, int, int) Totals(IReadOnlyList<VoiceTrackScheduleItemDto> items)
            => (items.Count(x => x.State == VoiceTrackScheduleState.ToRecord), items.Count(x => x.State == VoiceTrackScheduleState.Recorded),
                items.Where(x => x.State == VoiceTrackScheduleState.ToRecord).Sum(x => x.DurationMs), items.Where(x => x.State == VoiceTrackScheduleState.Recorded).Sum(x => x.DurationMs));
    }

    /// <summary>Ligne qui s'entend avant (-1) ou apres (+1) la ligne <paramref name="index"/>, a travers les heures contigues ; null sinon.</summary>
    private VoiceTrackContextDto? Context(LogHourDto hour, IReadOnlyList<LogEntryDto> ordered, int index, int step)
    {
        for (int j = index + step; j >= 0 && j < ordered.Count; j += step)
            if (Audible(ordered[j])) return ToContext(ordered[j]);
        if (!_hours.TryGetValue(hour.HourStartUtc.AddHours(step), out var other)) return null;
        var lines = other.Entries.OrderBy(e => e.Position).ToList();
        var found = step < 0 ? lines.LastOrDefault(Audible) : lines.FirstOrDefault(Audible);
        return found is null ? null : ToContext(found);
    }

    private static bool Audible(LogEntryDto e) => e.Kind != ItemKind.Command && !e.IsEmptyVoiceSlot && e.State != 3;

    private static VoiceTrackContextDto ToContext(LogEntryDto e)
        => new(e.Id, e.MediaItemId, e.Kind, e.Title, e.Artist, e.DurationMs, e.Cues, e.AirLengthMs, e.ScheduledAtUtc, e.HourStartUtc);

    private static DateTime LocalMidnightUtc(DateOnly d, TimeZoneInfo tz)
    {
        var local = d.ToDateTime(TimeOnly.MinValue);
        if (tz.IsInvalidTime(local)) local = local.AddHours(1);
        return TimeZoneInfo.ConvertTimeToUtc(local, tz);
    }

    /// <summary>
    /// Remplit un emplacement avec un voice track deja depose : memes refus que le serveur (pas un emplacement, heure chargee, commencee ou
    /// passee), reprise depuis les marqueurs d'avant la prise, revision du precedent qui s'entend dans l'heure, auteur et date retenus.
    /// </summary>
    public Task<LogHourDto> FillVoiceSlotAsync(int stationId, long slotEntryId, VoiceSlotFillRequest request, CancellationToken ct = default)
    {
        var (hour, index) = FindSlot(slotEntryId);
        var entries = hour.Entries.OrderBy(e => e.Position).ToList();
        index = entries.FindIndex(e => e.Id == slotEntryId);
        RestorePrevious(entries, slotEntryId);
        var slot = entries[index];
        var voice = VoiceLookup?.Invoke(request.MediaItemId);
        int duration = voice?.DurationMs ?? VoiceSlotRules.Nominal(slot.VoiceSlotMs);
        var cues = voice?.Cues ?? new CuePointsDto(0, duration, null, null, duration, null, 1000, 0);
        if (request.PreviousCues is { } pc)
            for (int j = index - 1; j >= 0; j--)
            {
                if (!Audible(entries[j])) continue;
                var p = entries[j];
                _revisions[slotEntryId] = (p.Id, p.Cues);
                int? segue = pc.SegueMs ?? p.Cues.SegueMs;
                var revised = p.Cues with { SegueMs = segue, FadeOutMs = pc.FadeOutMs ?? p.Cues.FadeOutMs, IntroEndMs = p.Cues.IntroEndMs is { } ie && segue is { } s && ie > s ? s : p.Cues.IntroEndMs };
                entries[j] = p with { Cues = revised, AirLengthMs = Radio.Automation.AirTime.LineMs(p.Kind, p.FilePath, revised, p.DurationMs) };
                break;
            }
        var at = DateTime.UtcNow;
        var local = TimeZoneInfo.ConvertTimeFromUtc(at, TimeZoneInfo.Local);
        entries[index] = slot with
        {
            MediaItemId = request.MediaItemId,
            Kind = ItemKind.Voicetrack,
            Title = voice?.Title is { Length: > 0 } t ? t : "Voice track",
            Artist = VoiceTrackConventions.Artist,
            FilePath = voice?.FilePath ?? "",
            DurationMs = duration,
            Cues = cues,
            AirLengthMs = Radio.Automation.AirTime.LineMs(ItemKind.Voicetrack, voice?.FilePath ?? "", cues, duration),
            Duck = request.Duck,
            Overlay = null,
            Note = $"voice track enregistré le {local:dd/MM} à {local:HH:mm}",
        };
        _voices[slotEntryId] = new DemoVoice(request.MediaItemId, CurrentUser, at);
        return Task.FromResult(Store(Retime(hour with { Entries = entries, EditedBy = CurrentUser, EditedAtUtc = at })));
    }

    /// <summary>Vide un emplacement : il redevient « à enregistrer » (duree prevue, sans fichier), le precedent retrouve ses marqueurs d'avant la prise.</summary>
    public Task<LogHourDto> ClearVoiceSlotAsync(int stationId, long slotEntryId, CancellationToken ct = default)
    {
        var (hour, _) = FindSlot(slotEntryId);
        var entries = hour.Entries.OrderBy(e => e.Position).ToList();
        int index = entries.FindIndex(e => e.Id == slotEntryId);
        var slot = entries[index];
        if (slot.IsEmptyVoiceSlot) return Task.FromResult(hour);
        RestorePrevious(entries, slotEntryId);
        int ms = VoiceSlotRules.Nominal(slot.VoiceSlotMs);
        entries[index] = slot with
        {
            MediaItemId = null,
            Kind = ItemKind.Voicetrack,
            Title = VoiceSlotRules.Title(slot.SourceLabel),
            Artist = VoiceTrackConventions.Artist,
            FilePath = "",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, ms, null, 0, 0),
            AirLengthMs = ms,
            Duck = null,
            Overlay = null,
            Note = VoiceSlotRules.PendingNote,
        };
        _voices.Remove(slotEntryId);
        return Task.FromResult(Store(Retime(hour with { Entries = entries, EditedBy = CurrentUser, EditedAtUtc = DateTime.UtcNow })));
    }

    /// <summary>Le precedent revise par cet emplacement retrouve ses marqueurs d'avant la prise.</summary>
    private void RestorePrevious(List<LogEntryDto> entries, long slotEntryId)
    {
        if (!_revisions.Remove(slotEntryId, out var rev)) return;
        int i = entries.FindIndex(e => e.Id == rev.PreviousId);
        if (i < 0) return;
        var p = entries[i];
        entries[i] = p with { Cues = rev.Cues, AirLengthMs = Radio.Automation.AirTime.LineMs(p.Kind, p.FilePath, rev.Cues, p.DurationMs) };
    }

    private (LogHourDto Hour, int Index) FindSlot(long entryId)
    {
        foreach (var h in _hours.Values)
        {
            int i = h.Entries.ToList().FindIndex(e => e.Id == entryId);
            if (i < 0) continue;
            var e = h.Entries[i];
            var local = TimeZoneInfo.ConvertTimeFromUtc(h.HourStartUtc, TimeZoneInfo.Local);
            if (!e.IsVoiceSlot) throw new ArgumentException($"La ligne #{entryId} (« {e.Title} ») n'est pas un emplacement voice track : posez une voix libre avant, après ou pendant elle.");
            if (h.State != 0) throw new InvalidOperationException($"L'heure de {local:dd/MM HH:mm} est déjà chargée dans la playlist d'antenne : sa voix ne se prépare plus ici (posez-la dans la playlist).");
            if (h.HourStartUtc <= DateTime.UtcNow) throw new InvalidOperationException($"L'heure de {local:dd/MM HH:mm} est commencée ou passée : sa voix ne se prépare plus.");
            return (h, i);
        }
        throw new ArgumentException($"Ligne de log #{entryId} inconnue");
    }

    /// <summary>Une heure qui porte un emplacement rempli n'est jamais regeneree (comme le serveur) ; la phrase du rapport.</summary>
    private static ScheduleConflictDto? VoiceLock(LogHourDto h)
    {
        int filled = h.Entries.Count(e => e.IsVoiceSlot && !e.IsEmptyVoiceSlot);
        if (filled == 0) return null;
        return new ScheduleConflictDto(ScheduleConflictKind.HourLocked, ConflictSeverity.Info, h.HourStartUtc, null,
            $"Cette heure contient {filled} voix enregistrée{(filled > 1 ? "s" : "")} ({filled} emplacement{(filled > 1 ? "s" : "")} rempli{(filled > 1 ? "s" : "")}) : elle a été conservée telle quelle.",
            "Videz les emplacements (Programmation › VOICE TRACK) pour la régénérer.", "démonstration");
    }

    // ------------------------------------------------------------------

    /// <summary>Ligne de log et son heure ; <paramref name="loadedEdit"/> : remplacer, retirer, deplacer, qu'un serveur 1.34 accepte sur une heure chargee.</summary>
    private (LogHourDto Hour, int Index) Find(long entryId, bool loadedEdit = false)
    {
        foreach (var h in _hours.Values)
        {
            int i = h.Entries.ToList().FindIndex(e => e.Id == entryId);
            if (i >= 0)
            {
                if (h.State == 1 && !(loadedEdit && EditsLoaded)) throw new InvalidOperationException($"L'heure {h.HourStartUtc:HH:mm} UTC est déjà chargée dans la playlist : modifiez la playlist.");
                if (h.Entries[i].ScreenListId is not null) throw new InvalidOperationException($"Cette ligne fait partie de l'écran « {h.Entries[i].ScreenName} » intégré à l'heure : modifiez-la dans la liste de l'écran (sélecteur LISTE), l'heure principale suivra.");
                return (h, i);
            }
        }
        throw new ArgumentException($"Ligne de log #{entryId} inconnue");
    }

    private LogHourDto Store(LogHourDto h)
    {
        _hours[h.HourStartUtc] = h;
        return h;
    }

    private LogHourDto Generate(int stationId, DateTime hourStart, int seed)
    {
        var rng = new Random(seed ^ hourStart.GetHashCode());
        var entries = new List<LogEntryDto>();
        var conflicts = new List<ScheduleConflictDto>();
        bool shortHour = hourStart.Hour % 9 == 4; // une heure sur neuf est trop courte : conflit visible
        long t = 0;
        int pos = 0;
        void Jingle(int timing, int offsetMs)
        {
            if (timing == 1) t = offsetMs; else t = Math.Max(t, offsetMs);
            entries.Add(new LogEntryDto(_nextId++, hourStart, pos++, 9000, ItemKind.Jingle, "Jingle station", "", "/j/jingle.wav", 8000, new CuePointsDto(0, 8000, null, null, null, null, null, 0),
                timing, hourStart.AddMilliseconds(offsetMs), hourStart.AddMilliseconds(t), 8000, "Jingle", null, 0));
            t += 8000;
        }
        void Fill(long target)
        {
            while (target - t > 30_000)
            {
                if (shortHour && target == 3_600_000 && target - t < 200_000) break;
                AddTitle();
            }
        }
        void AddTitle()
        {
            {
                var p = Pool[rng.Next(Pool.Length)];
                bool relaxed = rng.Next(12) == 0;
                int ago = 20 + rng.Next(30);
                string? note = relaxed ? $"séparation artiste réduite de moitié : même artiste il y a {ago} min (minimum 1 h)" : null;
                var e = Music(_nextId++, hourStart, p, pos++, 0, null, "Musique", note);
                e = e with { ScheduledAtUtc = hourStart.AddMilliseconds(t) };
                entries.Add(e);
                if (relaxed)
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, hourStart, e.Position,
                        $"{p.Artist} - {p.Title} : séparation artiste réduite de moitié pour trouver un titre — même artiste il y a {ago} min (minimum 1 h).",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning),
                        $"palier 3/5 · pénalité {50 * (60 - ago) / 60} · budget 0 · 4 éligible(s) sur {Pool.Length} · artiste à {ago} min (fenêtre 60 min, pénalité {50 * (60 - ago) / 60})"));
                t += e.AirLengthMs;
            }
        }
        // Ecran recopie dans l'heure par le creneau Ecran de l'horloge (complement ADR-0011 du 2026-09-30) : ouverture, spots, fermeture, a la suite du bloc.
        void Screen(int listId, string name, params (string Title, string Source, int Sec)[] spots)
        {
            int k = 0;
            foreach (var (title, source, sec) in new[] { ("DECRO PUB BIP", "DECRO PUB BIP", 3) }.Concat(spots).Append(("RACCRO PUB BIP", "RACCRO PUB BIP", 3)))
            {
                int ms = sec * 1000;
                var kind = title.EndsWith("BIP", StringComparison.Ordinal) || source == "PROMO" ? ItemKind.Jingle : ItemKind.Ad;
                entries.Add(new LogEntryDto(_nextId++, hourStart, pos++, 8100 + k, kind, title, "", $"/pub/{listId}-{k}.wav", ms, new CuePointsDto(0, ms, null, null, null, null, null, 0),
                    0, null, hourStart.AddMilliseconds(t), ms, source, null, 0, listId, name));
                t += ms;
                k++;
            }
        }
        // Emplacement voice track (contrat 1.13) : vide (« à enregistrer », duree prevue, sans fichier) ou deja rempli par l'animateur.
        void VoiceSlot(string label, int nominalMs, bool recorded, int voiceMs)
        {
            LogEntryDto e;
            if (!recorded)
                e = new LogEntryDto(_nextId++, hourStart, pos++, null, ItemKind.Voicetrack, VoiceSlotRules.Title(label), VoiceTrackConventions.Artist, "", nominalMs,
                    new CuePointsDto(0, nominalMs, null, null, nominalMs, null, 0, 0), 0, null, hourStart.AddMilliseconds(t), nominalMs, label, VoiceSlotRules.PendingNote, 0, VoiceSlotMs: nominalMs);
            else
            {
                string after = entries.Count > 0 ? entries[^1].Title : "le top";
                var at = DateTime.UtcNow.Date.AddDays(-1).AddHours(17).AddMinutes(pos * 3 % 50);
                long id = 9700 + _nextId;
                e = new LogEntryDto(_nextId++, hourStart, pos++, id, ItemKind.Voicetrack, $"VT : après {after}", VoiceTrackConventions.Artist, VoiceFilePath ?? "", voiceMs,
                    new CuePointsDto(150, voiceMs, null, null, voiceMs, null, 1000, 0), 0, null, hourStart.AddMilliseconds(t), voiceMs - 150, label,
                    $"voice track enregistré le {TimeZoneInfo.ConvertTimeFromUtc(at, TimeZoneInfo.Local):dd/MM} à {TimeZoneInfo.ConvertTimeFromUtc(at, TimeZoneInfo.Local):HH:mm}", 0, VoiceSlotMs: nominalMs);
                _voices[e.Id] = new DemoVoice(id, "julie", at);
            }
            entries.Add(e);
            t += e.AirLengthMs;
        }
        // Voix preparees a l'avance (contrat 1.13) : les heures de 7 h a 18 h portent les deux emplacements de l'horloge STD, apres les deux
        // premiers titres et au retour de l'ecran H45 ; deja remplis dans les heures passees, et une heure sur trois a venir (preparee la veille).
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hourStart, DateTimeKind.Utc), TimeZoneInfo.Local);
        bool voiced = local.Hour is >= VoicedFromHour and <= VoicedToHour;
        bool loaded = hourStart < DateTime.UtcNow.AddHours(-1);
        Jingle(1, 0);
        if (voiced) { AddTitle(); AddTitle(); VoiceSlot(VtOpening, 20_000, recorded: loaded || local.Hour % 3 == 0, 18_400); }
        Fill(14 * 60_000);
        // Une voix posee pendant le deuxieme titre de l'heure (complement ADR-0014 du 2026-10-01) : badge « 🎙 voix 0:12 à 1:30 · −12 dB » sous la ligne.
        if (entries.Count > 2 && entries[2].Kind == ItemKind.Music)
            entries[2] = entries[2] with { Overlay = new VoiceOverlayDto(9900, "/vt/demo-voix.wav", "VT : pendant " + entries[2].Title, 12_400, 150, 12_150, 90_000) };
        Screen(1, "Écran pub H15", ("Garage du centre — révision", "PUB · Garage du centre", 30), ("Festival de l'été", "PUB · Festival de l'été", 25), ("Promo de la station", "PROMO", 20), ("Medley comblage", "MEDLEYS COMBLAGES", 14));
        Fill(20 * 60_000);
        Jingle(2, 20 * 60_000); Fill(40 * 60_000);
        Jingle(2, 40 * 60_000); Fill(44 * 60_000);
        Screen(2, "Écran pub H45", ("Festival de l'été", "PUB · Festival de l'été", 25), ("Garage du centre — révision", "PUB · Garage du centre", 30), ("Medley comblage", "MEDLEYS COMBLAGES", 19));
        if (voiced) VoiceSlot(VtAfterScreen, 15_000, recorded: loaded, 13_900);
        Fill(60 * 60_000);
        var dto = new LogHourDto(stationId, hourStart, 1, "Standard musique + habillage", DateTime.UtcNow, 0, 0, loaded ? 1 : 0, entries, conflicts);
        return Retime(dto);
    }

    private static LogEntryDto Music(long id, DateTime hourStart, (string Artist, string Title, int Sec, int Energy) p, int position, int timing, DateTime? fixedAt, string? source, string? note)
    {
        int dur = p.Sec * 1000;
        var cues = new CuePointsDto(0, dur, 12_000, dur - 15_000, dur - 4_000, null, null, -1.5f);
        return new LogEntryDto(id, hourStart, position, id, ItemKind.Music, p.Title, p.Artist, $"/m/{p.Artist}/{p.Title}.flac", dur, cues, timing, fixedAt, hourStart, dur - 4_000, source, note, 0);
    }

    /// <summary>Recalcule positions, heures projetees et conflits de duree (meme regle que le serveur, simplifiee).</summary>
    private static LogHourDto Retime(LogHourDto h)
    {
        const long tol = 30_000;
        var entries = new List<LogEntryDto>();
        var conflicts = h.Conflicts.Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun or ScheduleConflictKind.MarkerGap or ScheduleConflictKind.MarkerOverrun)).ToList();
        long t = 0;
        int pos = 0;
        foreach (var raw in h.Entries)
        {
            var e = raw with { Position = pos };
            // Heure libre (contrat 1.29) : aucune heure fixe ou souple interne, quelle que soit l'edition ; elle part a son top.
            if (h.IsFree && pos > 0 && e.Timing != 0) e = e with { Timing = 0, FixedTimeUtc = null };
            if (e.Timing != 0 && e.FixedTimeUtc is { } f)
            {
                long offset = (long)(f - h.HourStartUtc).TotalMilliseconds;
                string at = TimeZoneInfo.ConvertTimeFromUtc(f, TimeZoneInfo.Local).ToString("HH:mm:ss");
                string kind = e.Timing == 1 ? "fixe" : "souple";
                string previous = pos > 0 ? (string.IsNullOrEmpty(entries[pos - 1].Artist) ? entries[pos - 1].Title : $"{entries[pos - 1].Artist} - {entries[pos - 1].Title}") : "Le titre avant le repère";
                if (t > offset + tol)
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.MarkerOverrun, e.Timing == 1 ? ConflictSeverity.Warning : ConflictSeverity.Info, h.HourStartUtc, pos,
                        e.Timing == 1 ? $"{previous} déborde de {Fmt(t - offset)} sur le repère fixe de {at} : il sera coupé en fondu." : $"{previous} déborde de {Fmt(t - offset)} sur le repère souple de {at} : le repère sera décalé de {Fmt(t - offset)}.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.MarkerOverrun), $"repère {kind} à +{Fmt(offset)} · fin du précédent à +{Fmt(t)} · débordement {Fmt(t - offset)} · tolérance 30 s"));
                else if (t < offset - tol)
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error, h.HourStartUtc, pos,
                        $"Rien n'est prévu pendant {Fmt(offset - t)} avant le repère {kind} de {at} : silence à l'antenne si le repère attend son heure.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.MarkerGap), $"repère {kind} à +{Fmt(offset)} · fin du précédent à +{Fmt(t)} · trou {Fmt(offset - t)} · tolérance 30 s"));
                t = e.Timing == 1 ? offset : Math.Max(t, offset);
            }
            entries.Add(e with { ScheduledAtUtc = h.HourStartUtc.AddMilliseconds(t) });
            t += e.AirLengthMs;
            pos++;
        }
        long delta = t - 3_600_000;
        string measured = $"planifié {Fmt(t)} · cible 60:00 · écart {(delta >= 0 ? "+" : "−")}{Fmt(Math.Abs(delta))} · tolérance 30 s";
        if (h.IsFree && delta > 0)
        {
            // Comme le serveur : au-dela de 60:00, une heure libre passe en entier ; c'est une information, pas un defaut.
            string resume = TimeZoneInfo.ConvertTimeFromUtc(h.HourStartUtc.AddMilliseconds(t), TimeZoneInfo.Local).ToString("HH:mm:ss");
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, ConflictSeverity.Info, h.HourStartUtc, null, FreeHourRules.Overrun(TimeSpan.FromMilliseconds(t), resume),
                FreeHourRules.OverrunAdvice, $"heure libre · planifié {FreeHourRules.Length(TimeSpan.FromMilliseconds(t))} · cible 60:00 · fin prévue à {resume}"));
        }
        else if (delta > tol)
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, delta > 180_000 ? ConflictSeverity.Warning : ConflictSeverity.Info, h.HourStartUtc, pos - 1,
                $"L'heure planifiée dépasse 60:00 de {Fmt(delta)} : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourOverrun), measured));
        else if (delta < -tol)
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error, h.HourStartUtc, pos == 0 ? null : pos - 1,
                $"Il manque {Fmt(-delta)} pour arriver à 60:00 : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error), measured));
        return h with { Entries = entries, Conflicts = conflicts, PlannedMs = (int)t, DeltaMs = (int)delta };
    }

    private static string Fmt(long ms) => TimeSpan.FromMilliseconds(ms).ToString(@"m\:ss");
}
