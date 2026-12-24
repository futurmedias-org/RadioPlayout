using System.IO;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Mediatheque de demonstration en memoire (sans serveur) : categories, dossiers, une soixantaine d'elements avec dates
/// de passage, historique synthetique, mise a jour des fiches conservee le temps de la session. Les fichiers de RADIO_DEMO_MEDIA
/// sont repartis sur les elements pour que la pre-ecoute fonctionne. Ajout de fichiers simule (ADR-0035) : progression par paliers,
/// duree lue par le decodeur du poste (fourni par le client) quand le fichier est lisible, doublon par nom de fichier, suppression definitive (memes phrases que le serveur), fiche hors diffusion = fiche desactivee.
/// Categories creees et supprimees comme sur un serveur 1.25 (memes regles, memes refus), sauf les horloges, sequences et racines de scan qu'elle n'a pas.
/// </summary>
public sealed class DemoMediaStore : IMediaStore
{
    /// <summary>Pause entre deux paliers de progression de l'envoi simule (0 dans les tests).</summary>
    public TimeSpan UploadStepDelay { get; set; } = TimeSpan.FromMilliseconds(120);
    private long _nextId;
    private readonly List<CategoryDto> _categories = new()
    {
        new(1, 1, "CURRENT", "Nouveautés", ItemKind.Music, "#3B82F6", null), new(2, 1, "RECURRENT", "Récurrents", ItemKind.Music, "#2563EB", null),
        new(3, 1, "GOLD", "Gold", ItemKind.Music, "#D97706", null), new(4, 1, "CLUB", "Club", ItemKind.Music, "#7C3AED", 3),
        new(5, 1, "ID", "Identifiants", ItemKind.Id, "#10B981", null), new(6, 1, "SWEEPER", "Sweepers", ItemKind.Sweeper, "#059669", null),
        new(7, 1, "PUB", "Publicité", ItemKind.Ad, "#EF4444", null), new(8, 1, "NEWS", "Info", ItemKind.News, "#F59E0B", null), new(9, 1, "BED", "Tapis", ItemKind.Bed, "#6B7280", null),
        // Dossiers imbriques (« Bruitages » et ses sous-dossiers) : chevrons de l'arbre ; « Émissions spéciales » est vide (masquee par defaut).
        new(10, 1, "BRUITAGES", "Bruitages", ItemKind.Jingle, "#64748B", null), new(11, 1, "AMBIANCES", "Ambiances", ItemKind.Jingle, "#64748B", 10),
        new(12, 1, "IMPACTS", "Impacts", ItemKind.Jingle, "#64748B", 10), new(13, 1, "FOULE", "Foule", ItemKind.Jingle, "#64748B", 11),
        new(14, 1, "EMISSIONS", "Émissions spéciales", ItemKind.Music, "#0EA5E9", null),
    };
    private readonly List<VirtualFolderDto> _folders = new() { new(1, 1, null, "Sélection semaine", "/Sélection semaine"), new(2, 1, null, "Été 2026", "/Été 2026") };
    private int _nextFolderId = 3;
    private readonly Dictionary<long, MediaDetailDto> _items = new();
    /// <summary>Appartenances aux dossiers virtuels : un element peut etre dans plusieurs dossiers.</summary>
    private readonly HashSet<(int Folder, long Item)> _members = new();

    /// <summary>Lecture de la duree d'un fichier ajoute (decodeur du poste, null = illisible) ; sans lecteur, la duree est estimee sur la taille.</summary>
    private readonly Func<string, int?>? _durationReader;

    public DemoMediaStore(IReadOnlyList<string>? demoFiles = null, Func<string, int?>? durationReader = null)
    {
        _durationReader = durationReader;
        (string Artist, string Title, int Sec, int Cat, int Year)[] music =
        {
            ("Dua Lipa", "Houdini", 185, 1, 2023), ("The Weeknd", "Blinding Lights", 200, 2, 2019), ("Angèle", "Bruxelles je t'aime", 194, 3, 2021), ("Stromae", "Alors on danse", 207, 3, 2009),
            ("Harry Styles", "As It Was", 167, 2, 2022), ("Aya Nakamura", "Djadja", 170, 3, 2018), ("Clara Luciani", "Respire encore", 213, 1, 2021), ("Zaho de Sagazan", "La symphonie des éclairs", 231, 1, 2023),
            ("Daft Punk", "Get Lucky", 248, 3, 2013), ("Eddy de Pretto", "Kid", 185, 2, 2018), ("Vianney", "D'or et d'étain", 188, 1, 2024), ("Tove Lo", "Des fleurs (feat. Stromae)", 166, 1, 2024),
            ("Olivia Dean", "Man I Need", 182, 1, 2025), ("Mosimann", "Soon (feat. Gaëtan Roussel)", 147, 1, 2025), ("Martin Garrix", "Repeat It (feat. Ed Sheeran)", 188, 4, 2025), ("Jérémy Frérot", "Frérot", 160, 1, 2025),
            ("DJ Goja", "Mi Chico", 124, 4, 2025), ("Adèle Castillon", "Été avec toi", 185, 1, 2025), ("Nade", "Toucher du doigt", 180, 2, 2024), ("Dominic Fike", "Babydoll", 97, 2, 2018),
            ("BTS", "SWIM", 154, 2, 2025), ("Simia", "Dehors", 181, 1, 2025), ("Oliver Malcolm", "Ghosts", 204, 2, 2023), ("Teddy Swims", "Mr. Know It All", 195, 1, 2025),
            ("Petit Biscuit", "soft bleeding", 173, 4, 2024), ("Luiza", "La Vida Loca", 183, 1, 2025), ("Fredz", "Si on revenait en arrière", 133, 1, 2025), ("Pierre de Maere", "Je pense à vous", 171, 2, 2024),
            ("Yodelice", "What's The Cure?", 164, 1, 2025), ("Jessie Reyez", "N.Y.F.F.", 134, 2, 2025), ("Demi Lovato", "Low Rise Jeans", 204, 1, 2025), ("Nerlov", "Merci", 216, 3, 2020),
            ("Cecilia Pascal", "Villain", 152, 1, 2025), ("Indochine", "L'aventurier", 220, 3, 1982), ("Téléphone", "Un autre monde", 262, 3, 1984), ("Mylène Farmer", "Désenchantée", 315, 3, 1991),
        };
        (string Title, int Sec, int Cat, ItemKind Kind)[] imaging =
        {
            ("Jingle top horaire", 8, 5, ItemKind.Id), ("Jingle court", 4, 5, ItemKind.Id), ("Slogan C — Star Lighter", 8, 5, ItemKind.Id), ("Rapid ID — Creators Hero", 4, 5, ItemKind.Id),
            ("Le son de votre été", 6, 6, ItemKind.Sweeper), ("Sweeper court K", 4, 6, ItemKind.Sweeper), ("Sweeper slogan K", 3, 6, ItemKind.Sweeper),
            ("Tunnel pub 09:15 — 4 spots", 118, 7, ItemKind.Ad), ("Spot Garage du centre", 30, 7, ItemKind.Ad), ("Spot Festival de l'été", 25, 7, ItemKind.Ad),
            ("Flash info national", 180, 8, ItemKind.News), ("Tapis météo 60 s", 60, 9, ItemKind.Bed), ("Tapis info 90 s", 90, 9, ItemKind.Bed),
            ("Ambiance plage", 30, 11, ItemKind.Jingle), ("Ambiance stade", 25, 13, ItemKind.Jingle), ("Applaudissements", 8, 13, ItemKind.Jingle),
            ("Impact grave", 3, 12, ItemKind.Jingle), ("Whoosh rapide", 2, 12, ItemKind.Jingle),
        };
        var rng = new Random(11);
        long id = 1;
        var now = DateTime.UtcNow;
        foreach (var m in music)
        {
            int dur = m.Sec * 1000;
            bool missing = id == 11;
            var cues = new CuePointsDto(0, dur, 8_000 + rng.Next(0, 20_000), dur - 15_000, dur - 4_000, null, 3000, -1.5f);
            _items[id] = new MediaDetailDto(id, 1, ItemKind.Music, m.Cat, _categories.First(c => c.Id == m.Cat).Name, m.Title, m.Artist, null, null, m.Year, "Pop", null, null, null, null, null, "fr", 100 + rng.Next(40), null, rng.Next(3, 10), null,
                true, missing, null, null, 0, 0, null, DemoFile(demoFiles, id), 5_000_000 + rng.Next(3_000_000), dur, 44100, 2, 320, "mp3", -12.5 + rng.NextDouble() * 4, 6 + rng.NextDouble() * 4, -0.8, -3.2 + rng.NextDouble() * 2, now.AddDays(-30),
                cues, now.AddDays(-rng.Next(10, 400)), now.AddDays(-rng.Next(0, 10)), now.AddHours(-rng.Next(1, 300)), rng.Next(0, 80), new List<string>());
            if (m.Cat == 1 && id % 3 == 0) _members.Add((1, id));
            if (m.Year >= 2024 && id % 4 == 0) _members.Add((2, id));
            id++;
        }
        foreach (var i in imaging)
        {
            int dur = i.Sec * 1000;
            _items[id] = new MediaDetailDto(id, 1, i.Kind, i.Cat, _categories.First(c => c.Id == i.Cat).Name, i.Title, i.Kind == ItemKind.Ad ? "Pub" : i.Kind == ItemKind.News ? "Info" : "Radio Démo", null, null, null, null, null, null, null, null, null, null, null, null, null, null,
                true, false, null, null, 0, 0, null, DemoFile(demoFiles, id), 800_000, dur, 48000, 2, null, "wav", -16, 3, -1, 0, now.AddDays(-60),
                new CuePointsDto(0, dur, null, null, dur - 500, null, 200, 0), now.AddDays(-200), now.AddHours(-rng.Next(1, 48)), now.AddHours(-1), rng.Next(50, 900), new List<string>());
            id++;
        }
        _nextId = id;
    }

    private static string DemoFile(IReadOnlyList<string>? files, long id) => files is { Count: > 0 } ? files[(int)(id % files.Count)] : $"/srv/audio/demo/{id}.mp3";

    public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default)
    {
        var live = _items.Values.Where(m => !m.IsMissing && m.IsEnabled).ToList();
        var nodes = new List<MediaTreeNodeDto> { new("all", null, "Tout", live.Count, Filter: "live"), new("categories", null, "Catégories", live.Count(m => m.CategoryId != null)) };
        foreach (var c in _categories)
        {
            int count = live.Count(m => InCategory(m.CategoryId, c.Id)); // comme le serveur : un dossier compte ses sous-dossiers
            int secondary = live.Count(m => !InCategory(m.CategoryId, c.Id) && Secondary(m).Any(s => InCategory(s, c.Id))); // contrat 1.33 : titres aussi dans cette categorie
            nodes.Add(new MediaTreeNodeDto("cat:" + c.Id, c.ParentId is { } p ? "cat:" + p : "categories", $"{c.Code} · {c.Name}", count, CategoryId: c.Id, Color: c.Color, SecondaryCount: secondary));
        }
        nodes.Add(new MediaTreeNodeDto("folders", null, "Dossiers", _members.Count));
        foreach (var f in _folders) nodes.Add(new MediaTreeNodeDto("fol:" + f.Id, f.ParentId is { } parent ? "fol:" + parent : "folders", f.Name, _members.Count(m => m.Folder == f.Id), FolderId: f.Id));
        nodes.Add(new MediaTreeNodeDto("kinds", null, "Types", live.Count));
        foreach (var g in live.GroupBy(m => m.Kind).OrderBy(g => g.Key)) nodes.Add(new MediaTreeNodeDto("kind:" + g.Key, "kinds", KindLabel(g.Key), g.Count(), Kind: g.Key));
        int missing = _items.Values.Count(m => m.IsMissing), disabled = _items.Values.Count(m => !m.IsEnabled && !m.IsMissing);
        nodes.Add(new MediaTreeNodeDto("special", null, "États", missing + disabled));
        nodes.Add(new MediaTreeNodeDto("recent", "special", "Ajoutés depuis 7 jours", _items.Values.Count(m => m.AddedAt >= DateTime.UtcNow.AddDays(-7)), Filter: "recent"));
        nodes.Add(new MediaTreeNodeDto("missing", "special", "Fichiers manquants", missing, Filter: "missing"));
        nodes.Add(new MediaTreeNodeDto("trash", "special", "Hors diffusion (ancienne corbeille)", disabled, Filter: "trash"));
        return Task.FromResult(new MediaTreeDto(1, live.Count, nodes));
    }

    /// <summary>La categorie <paramref name="category"/> est-elle <paramref name="root"/> ou l'une de ses sous-categories ?</summary>
    private bool InCategory(int? category, int root)
    {
        for (int guard = 0; category is { } id && guard < 32; guard++)
        {
            if (id == root) return true;
            category = _categories.FirstOrDefault(c => c.Id == id)?.ParentId;
        }
        return false;
    }

    private static string KindLabel(ItemKind k) => k switch { ItemKind.Music => "Musique", ItemKind.Id => "Identifiants", ItemKind.Sweeper => "Sweepers", ItemKind.Ad => "Publicité", ItemKind.News => "Info", ItemKind.Bed => "Tapis", ItemKind.Jingle => "Jingles", ItemKind.Voicetrack => "Voice tracks", _ => "Autres" };

    public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default)
    {
        IEnumerable<MediaDetailDto> s = _items.Values;
        s = q.Filter switch
        {
            "missing" => s.Where(m => m.IsMissing),
            "disabled" or "trash" => s.Where(m => !m.IsEnabled),
            "expired" => s.Where(m => m.EndDate is { } e && e < DateTime.UtcNow),
            "recent" => s.Where(m => m.AddedAt >= DateTime.UtcNow.AddDays(-7)),
            "all" => s,
            _ => s.Where(m => !m.IsMissing && m.IsEnabled),
        };
        if (q.Kind is { } k) s = s.Where(m => m.Kind == k);
        if (q.CategoryId is { } c) s = s.Where(m => InCategory(m.CategoryId, c) || (q.IncludeSecondary && Secondary(m).Any(x => InCategory(x, c))));
        if (q.FolderId is { } f) s = s.Where(m => _members.Contains((f, m.Id)));
        if (!string.IsNullOrWhiteSpace(q.Text))
        {
            var tokens = q.Text.ToLowerInvariant().Split(' ', StringSplitOptions.RemoveEmptyEntries);
            s = s.Where(m => tokens.All(t => (m.Artist + " " + m.Title + " " + m.Album).Contains(t, StringComparison.OrdinalIgnoreCase)));
        }
        Func<MediaDetailDto, object?> key = q.OrderBy switch { "title" => m => m.Title, "year" => m => m.Year ?? 0, "added" => m => m.AddedAt, "lastplayed" => m => m.LastPlayedAt ?? DateTime.MinValue, "duration" => m => m.DurationMs, "album" => m => (m.Album ?? "") + m.Artist + m.Title, "kind" => m => ((int)m.Kind).ToString("00") + m.Artist + m.Title, _ => m => m.Artist + "" + m.Title };
        var ordered = (q.Descending ? s.OrderByDescending(key) : s.OrderBy(key)).ToList();
        var page = ordered.Skip(q.Skip).Take(q.Take).Select(ToItem).ToList();
        return Task.FromResult(new MediaPageDto(ordered.Count, q.Skip, page));
    }

    private static MediaItemDto ToItem(MediaDetailDto d) => new(d.Id, d.StationId, d.Kind, d.CategoryId, d.Title, d.Artist, d.Album, d.Year, d.DurationMs, d.Cues, d.LoudnessLufs, d.FilePath, d.IsMissing, d.AddedAt, d.LastPlayedAt, d.PlayCount, d.StartDate, d.EndDate,
        Secondary(d).ToList());

    private static IReadOnlyList<int> Secondary(MediaDetailDto d) => d.SecondaryCategoryIds ?? Array.Empty<int>();

    /// <summary>La categorie <paramref name="category"/> admet-elle un element de cette nature en secondaire (<see cref="MediaCategoryRules.CanAlsoBelong"/>) ?</summary>
    private bool Admits(ItemKind kind, int category) => _categories.FirstOrDefault(c => c.Id == category) is not { } c || MediaCategoryRules.CanAlsoBelong(kind, c.Kind);

    public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => Task.FromResult(_items.TryGetValue(id, out var d) ? d with { SecondaryCategoryIds = Secondary(d) } : null);

    public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default)
    {
        if (!_items.TryGetValue(id, out var d)) return Task.FromResult<MediaHistoryDto?>(null);
        var rng = new Random((int)id);
        var entries = new List<MediaHistoryEntryDto>();
        var t = d.LastPlayedAt ?? DateTime.UtcNow.AddDays(-3);
        for (int i = 0; i < Math.Min(take, Math.Min(d.PlayCount, 25)); i++)
        {
            entries.Add(new MediaHistoryEntryDto(t, t.AddMilliseconds(d.DurationMs), d.DurationMs - rng.Next(0, 4000), i % 5 == 0 ? "client" : "server", i % 5 == 0 ? "Studio 1" : "", null));
            t = t.AddHours(-rng.Next(6, 40));
        }
        int last7 = entries.Count(e => e.StartedAtUtc >= DateTime.UtcNow.AddDays(-7)), last30 = entries.Count(e => e.StartedAtUtc >= DateTime.UtcNow.AddDays(-30));
        return Task.FromResult<MediaHistoryDto?>(new MediaHistoryDto(id, d.PlayCount, d.LastPlayedAt, last7, last30, entries));
    }

    public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default)
    {
        if (!_items.TryGetValue(id, out var d)) throw new ArgumentException($"Élément #{id} introuvable");
        if (string.IsNullOrWhiteSpace(r.Title)) throw new ArgumentException("Le titre est obligatoire");
        var cat = _categories.FirstOrDefault(c => c.Id == r.CategoryId);
        var updated = d with
        {
            Title = r.Title.Trim(),
            Artist = r.Artist.Trim(),
            Album = r.Album,
            AlbumArtist = r.AlbumArtist,
            Year = r.Year,
            Genre = r.Genre,
            Label = r.Label,
            Publisher = r.Publisher,
            Author = r.Author,
            Composer = r.Composer,
            Isrc = r.Isrc,
            Language = r.Language,
            Bpm = r.Bpm,
            Mood = r.Mood,
            Energy = r.Energy,
            Comment = r.Comment,
            Kind = r.Kind,
            CategoryId = r.CategoryId,
            CategoryName = cat?.Name,
            // Comme le serveur (contrat 1.33) : la fiche ne touche pas aux categories secondaires, sauf celle qui devient principale.
            SecondaryCategoryIds = Secondary(d).Where(s => s != r.CategoryId && Admits(r.Kind, s)).ToList(), // et plus celles que la nature n'admet plus
            IsEnabled = r.IsEnabled,
            StartDate = r.StartDate,
            EndDate = r.EndDate,
            DaypartHoursMask = r.DaypartHoursMask,
            DaypartDaysMask = r.DaypartDaysMask,
            GainOverrideDb = r.GainOverrideDb,
            UpdatedAt = DateTime.UtcNow,
            WeekMask = WeekMasks.Normalize(r.WeekMask),
        };
        _items[id] = updated;
        return Task.FromResult(updated);
    }

    /// <summary>Categories de la station ; comme un serveur 1.25, chacune dit ce qui l'empeche de partir (<see cref="DeletesCategories"/> faux : comme un serveur plus ancien, rien).</summary>
    public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default)
        => Task.FromResult<IReadOnlyList<CategoryDto>>(_categories.Select(c => c with { DeleteBlockers = DeletesCategories ? DeleteBlockers(c) : null }).ToList());

    // ------------------------------------------------------------------ ajout simule (ADR-0035)

    public bool CanUpload => true;

    /// <summary>
    /// Envoi simule : dix paliers de progression (annulables), doublon si un element porte deja ce nom de fichier, sinon fiche creee dans la
    /// categorie demandee avec la duree reelle du fichier quand le decodeur du poste sait le lire (sinon estimee sur la taille) et artiste / titre tires
    /// du nom « Artiste - Titre » ou des champs fournis.
    /// </summary>
    public async Task<MediaUploadResultDto> UploadAsync(string localPath, MediaUploadRequest request, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        var cat = _categories.FirstOrDefault(c => c.Id == request.CategoryId) ?? throw new ArgumentException($"Catégorie #{request.CategoryId} inconnue");
        if (!File.Exists(localPath)) throw new FileNotFoundException("Fichier introuvable sur ce poste", localPath);
        for (int step = 1; step <= 10; step++)
        {
            ct.ThrowIfCancellationRequested();
            if (UploadStepDelay > TimeSpan.Zero) await Task.Delay(UploadStepDelay, ct);
            progress?.Report(step / 10.0);
        }
        string fileName = Path.GetFileName(request.FileName);
        var existing = _items.Values.FirstOrDefault(m => string.Equals(Path.GetFileName(m.FilePath), fileName, StringComparison.OrdinalIgnoreCase));
        if (existing is not null) return new MediaUploadResultDto(existing, false, existing.FilePath, existing.IsEnabled ? null : "la fiche existante est hors diffusion");

        if (UploadStepDelay > TimeSpan.Zero) await Task.Delay(UploadStepDelay, ct); // « analyse »
        var (artist, title) = GuessTags(fileName);
        if (!request.KeepFileTags)
        {
            if (!string.IsNullOrWhiteSpace(request.Title)) title = request.Title.Trim();
            if (!string.IsNullOrWhiteSpace(request.Artist)) artist = request.Artist.Trim();
        }
        int durationMs = ReadDurationMs(localPath) ?? EstimateDurationMs(request.Length);
        long id = _nextId++;
        var now = DateTime.UtcNow;
        string stored = $"/srv/audio/demo/{cat.Code.ToLowerInvariant()}/{fileName}";
        var cues = new CuePointsDto(0, durationMs, null, null, Math.Max(0, durationMs - 3000), null, 2000, 0);
        var item = new MediaDetailDto(id, 1, cat.Kind, cat.Id, cat.Name, title, artist, null, null, null, null, null, null, null, null, null, null, null, null, null, null,
            true, false, null, null, 0, 0, null, stored, request.Length, durationMs, 44100, 2, null, Path.GetExtension(fileName).TrimStart('.').ToLowerInvariant(), null, null, null, null, null,
            cues, now, now, null, 0, new List<string>());
        _items[id] = item;
        return new MediaUploadResultDto(item, true, stored, durationMs < 5000 ? "fichier très court (moins de 5 s)" : null);
    }

    /// <summary>« Artiste - Titre.mp3 » → (Artiste, Titre) ; sinon le nom sans extension devient le titre.</summary>
    public static (string Artist, string Title) GuessTags(string fileName)
    {
        string stem = Path.GetFileNameWithoutExtension(fileName).Replace('_', ' ').Trim();
        int dash = stem.IndexOf(" - ", StringComparison.Ordinal);
        return dash > 0 ? (stem[..dash].Trim(), stem[(dash + 3)..].Trim()) : ("", stem);
    }

    private int? ReadDurationMs(string path)
    {
        try { return _durationReader is not null ? _durationReader(path) : WavDurationMs(path); }
        catch (Exception) { return null; }
    }

    /// <summary>Sans decodeur fourni : la duree d'un WAV se lit dans son en-tete (les autres formats sont estimes sur la taille).</summary>
    private static int? WavDurationMs(string path)
        => Path.GetExtension(path).Equals(".wav", StringComparison.OrdinalIgnoreCase) ? WavPeakReader.TryRead(path)?.DurationMs : null;

    /// <summary>Lecteur de duree adosse a une fabrique de decodeurs du moteur (NAudio ou FFmpeg selon le poste).</summary>
    public static Func<string, int?> DurationReader(IAudioDecoderFactory factory) => path =>
    {
        if (!factory.Supports(path)) return null;
        using var decoder = factory.Open(path, AudioFormat.Cd);
        return decoder.TotalDuration is { } t && t > TimeSpan.Zero ? (int)t.TotalMilliseconds : null;
    };

    /// <summary>Sans lecture possible : 128 kbit/s supposes, borne entre 5 s et 10 min.</summary>
    public static int EstimateDurationMs(long length) => (int)Math.Clamp(length * 8 / 128, 5_000, 600_000);

    // ------------------------------------------------------------------ suppression definitive (contrat 1.24) et fiches hors diffusion

    public bool CanDeleteMedia => true;

    /// <summary>Vrai : la demonstration supprime pour de bon, comme un serveur 1.24. Faux (tests) : elle joue un serveur plus ancien, qui n'a que l'ancienne corbeille.</summary>
    public bool DeletesForGood { get; set; } = true;

    /// <summary>Elements que la demonstration refuse de supprimer, avec la raison (tests : « est à l'antenne… »).</summary>
    public Dictionary<long, string> DeleteRefusals { get; } = new();

    /// <summary>Appels a <see cref="DeleteAsync"/>, apercus compris.</summary>
    public int DeleteCalls { get; private set; }

    /// <summary>Memes phrases que le serveur (<see cref="MediaDeleteRules"/>) ; pas de fichier ni d'heures a venir en demonstration.</summary>
    public Task<MediaDeleteResultDto> DeleteAsync(MediaDeleteRequest request, CancellationToken ct = default)
    {
        if (!DeletesForGood) throw new NotSupportedException("ce serveur est trop ancien pour supprimer (contrat 1.24 requis) : mettez-le à jour.");
        DeleteCalls++;
        var ids = (request.Ids ?? Array.Empty<long>()).Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucun élément à supprimer.");
        var known = ids.Where(_items.ContainsKey).Select(id => _items[id]).ToList();
        var refused = known.Where(d => DeleteRefusals.ContainsKey(d.Id)).Select(d => new MediaDeleteRefusalDto(d.Id, MediaDeleteRules.Label(d.Artist, d.Title), DeleteRefusals[d.Id])).ToList();
        var deletable = known.Where(d => !DeleteRefusals.ContainsKey(d.Id)).ToList();
        int ignored = ids.Count - known.Count;
        if (!request.Confirmed)
            return Task.FromResult(new MediaDeleteResultDto(false, deletable.Count, ignored, refused, Array.Empty<MediaDeletedDto>(),
                ConfirmQuestion: deletable.Count == 0 ? null : MediaDeleteRules.Question(deletable.Count, deletable.Count == 1 ? MediaDeleteRules.Label(deletable[0].Artist, deletable[0].Title) : null),
                ConfirmDetail: deletable.Count == 0 ? null : MediaDeleteRules.Detail(deletable.Count, 0, refused, 0)));
        foreach (var d in deletable)
        {
            _items.Remove(d.Id);
            _members.RemoveWhere(m => m.Item == d.Id);
        }
        var deleted = deletable.Select(d => new MediaDeletedDto(d.Id, MediaDeleteRules.Label(d.Artist, d.Title), d.FilePath, MediaFileOutcome.Deleted)).ToList();
        return Task.FromResult(new MediaDeleteResultDto(true, deleted.Count, ignored, refused, deleted));
    }

    /// <summary>Ancienne corbeille d'un serveur de moins de 1.24 (tests) : la fiche passe hors diffusion.</summary>
    public Task<bool> DisableAsync(long mediaItemId, CancellationToken ct = default)
    {
        if (!_items.TryGetValue(mediaItemId, out var d) || !d.IsEnabled) return Task.FromResult(false);
        _items[mediaItemId] = d with { IsEnabled = false, UpdatedAt = DateTime.UtcNow };
        return Task.FromResult(true);
    }

    public Task<bool> RestoreAsync(long mediaItemId, CancellationToken ct = default)
    {
        if (!_items.TryGetValue(mediaItemId, out var d) || d.IsEnabled) return Task.FromResult(false);
        _items[mediaItemId] = d with { IsEnabled = true, UpdatedAt = DateTime.UtcNow };
        return Task.FromResult(true);
    }

    // ------------------------------------------------------------------ ranger (contrat 1.19) : memes regles que le serveur, sauf les horloges qu'il n'a pas

    public bool CanMoveMedia => true;

    /// <summary>Nombre d'appels a <see cref="MoveAsync"/> (un geste = un appel, confirmation mise a part).</summary>
    public int MoveCalls { get; private set; }

    public Task<MediaMoveResultDto> MoveAsync(MediaMoveRequest r, CancellationToken ct = default)
    {
        MoveCalls++;
        var ids = r.Ids.Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucun élément à déplacer.");
        var category = r.CategoryId is { } c ? _categories.FirstOrDefault(x => x.Id == c) ?? throw new ArgumentException($"Catégorie n° {c} inconnue.") : null;
        var folder = r.FolderId is { } f ? _folders.FirstOrDefault(x => x.Id == f) ?? throw new ArgumentException($"Dossier n° {f} inconnu.") : null;
        var from = r.FromFolderId is { } o ? _folders.FirstOrDefault(x => x.Id == o) ?? throw new ArgumentException($"Dossier n° {o} inconnu.") : null;
        var known = ids.Where(_items.ContainsKey).ToList();
        if (!r.Confirmed && category is not null && known.Count >= MediaMoveRules.ConfirmThreshold)
            return Task.FromResult(new MediaMoveResultDto(false, 0, 0, ids.Count - known.Count, ConfirmQuestion: $"Déplacer ces {known.Count} éléments vers « {category.Name} » ?",
                ConfirmDetail: "Les fichiers ne bougent pas sur le disque ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas."));
        var moved = new HashSet<long>();
        int kinds = 0;
        var groups = new List<MediaMoveUndoGroupDto>();
        var wasSecondary = new List<long>();
        int secondaryRemoved = 0;
        if (category is not null)
        {
            foreach (var g in known.Select(id => _items[id]).Where(d => d.CategoryId != category.Id).GroupBy(d => (d.CategoryId, d.Kind)).ToList())
            {
                groups.Add(new MediaMoveUndoGroupDto(g.Key.CategoryId, g.Key.Kind, g.Select(d => d.Id).ToList()));
                foreach (var d in g)
                {
                    var kind = MediaMoveRules.KindAfterMove(d.Kind, category.Kind);
                    if (kind != d.Kind) kinds++;
                    if (Secondary(d).Contains(category.Id)) wasSecondary.Add(d.Id); // devenue principale : la ligne secondaire part, l'annulation la rend
                    _items[d.Id] = d with { CategoryId = category.Id, CategoryName = category.Name, Kind = kind, UpdatedAt = DateTime.UtcNow, SecondaryCategoryIds = Secondary(d).Where(s => s != category.Id && Admits(kind, s)).ToList() };
                    secondaryRemoved += Secondary(d).Count(s => s != category.Id && !Admits(kind, s));
                    moved.Add(d.Id);
                }
            }
        }
        var added = folder is null ? new List<long>() : known.Where(id => _members.Add((folder.Id, id))).ToList();
        var removed = from is null ? new List<long>() : known.Where(id => _members.Remove((from.Id, id))).ToList();
        moved.UnionWith(added);
        moved.UnionWith(removed);
        var undo = moved.Count == 0 ? null : new MediaMoveUndoDto(groups, folder?.Id, added, from?.Id, removed, wasSecondary.Count > 0 ? category!.Id : null, wasSecondary.Count > 0 ? wasSecondary : null);
        return Task.FromResult(new MediaMoveResultDto(true, moved.Count, known.Count - moved.Count, ids.Count - known.Count, kinds, Undo: undo, SecondaryRemoved: secondaryRemoved));
    }

    public Task<MediaMoveResultDto> UndoMoveAsync(MediaMoveUndoDto undo, CancellationToken ct = default)
    {
        int touched = 0, secondaryRemoved = 0;
        foreach (var g in undo.Categories)
            foreach (long id in g.Ids)
                if (_items.TryGetValue(id, out var d))
                {
                    secondaryRemoved += Secondary(d).Count(s => s != g.CategoryId && !Admits(g.Kind, s));
                    _items[id] = d with { CategoryId = g.CategoryId, CategoryName = _categories.FirstOrDefault(c => c.Id == g.CategoryId)?.Name, Kind = g.Kind, SecondaryCategoryIds = Secondary(d).Where(s => s != g.CategoryId && Admits(g.Kind, s)).ToList() };
                    touched++;
                }
        if (undo.SecondaryCategoryId is { } back && undo.WasSecondary is { } was)
            foreach (long id in was)
                if (_items.TryGetValue(id, out var d) && d.CategoryId != back && !Secondary(d).Contains(back)) _items[id] = d with { SecondaryCategoryIds = Secondary(d).Append(back).ToList() };
        if (undo.FolderId is { } folder) foreach (long id in undo.FolderAdded) if (_members.Remove((folder, id))) touched++;
        if (undo.FromFolderId is { } from) foreach (long id in undo.FolderRemoved) if (_members.Add((from, id))) touched++;
        return Task.FromResult(new MediaMoveResultDto(true, touched, 0, 0, SecondaryRemoved: secondaryRemoved));
    }

    /// <summary>Dossiers virtuels de la demonstration, dans l'ordre de creation (un dossier deplace peut venir avant son nouveau parent), pour les tests.</summary>
    public IReadOnlyList<VirtualFolderDto> Folders => _folders.ToList();

    /// <summary>Comme le serveur (MediaAdminService.CreateFolderAsync) : a la racine ou sous un dossier, nom unique dans son parent (chemin unique).</summary>
    public Task<VirtualFolderDto> CreateFolderAsync(string name, int? parentId = null, CancellationToken ct = default)
    {
        string clean = (name ?? "").Trim();
        if (clean.Length == 0) throw new ArgumentException("Nom du dossier obligatoire.");
        if (clean.Contains('/')) throw new ArgumentException("Le nom d'un dossier ne contient pas de « / ».");
        string parentPath = "";
        if (parentId is { } p) parentPath = (_folders.FirstOrDefault(f => f.Id == p) ?? throw new ArgumentException($"Dossier n° {p} inconnu pour cette station.")).Path.TrimEnd('/');
        string path = parentPath + "/" + clean;
        if (_folders.Any(f => f.Path.Equals(path, StringComparison.OrdinalIgnoreCase))) throw new InvalidOperationException($"Le dossier « {clean} » existe déjà.");
        var folder = new VirtualFolderDto(_nextFolderId++, 1, parentId, clean, path);
        _folders.Add(folder);
        return Task.FromResult(folder);
    }

    /// <summary>Vrai : la demonstration joue un serveur 1.36. Faux (tests) : un serveur plus ancien, qui ne deplace pas les dossiers.</summary>
    public bool KnowsFolderMove { get; set; } = true;
    public bool CanMoveFolders => KnowsFolderMove;

    /// <summary>
    /// Comme le serveur (MediaAdminService.MoveFolderAsync) : memes refus, memes phrases, sous-arbre suivi par ParentId et chemins recalcules. Un dossier
    /// inconnu est refuse comme le 404 ecrit du serveur (dossier supprime entre-temps). La demonstration n'a pas d'horloge qui tire dans un dossier : jamais
    /// de question a poser (Applied toujours vrai).
    /// </summary>
    public Task<VirtualFolderMoveResultDto> MoveFolderAsync(int folderId, int? parentId, bool confirmed = false, CancellationToken ct = default)
    {
        if (!KnowsFolderMove) throw new NotSupportedException("ce serveur est trop ancien pour déplacer un dossier (contrat 1.36 requis) : mettez-le à jour.");
        var row = _folders.FirstOrDefault(f => f.Id == folderId) ?? throw new KeyNotFoundException($"dossier inconnu : Dossier n° {folderId} inconnu pour cette station.");
        VirtualFolderDto? parent = null;
        if (parentId is { } p) parent = _folders.FirstOrDefault(f => f.Id == p) ?? throw new ArgumentException($"Dossier n° {p} inconnu pour cette station.");
        if (VirtualFolderMoveRules.IsInsideItself(folderId, parentId, id => _folders.FirstOrDefault(f => f.Id == id)?.ParentId)) throw new InvalidOperationException(VirtualFolderMoveRules.IntoItself(row.Name));
        if (row.ParentId == parentId) return Task.FromResult(new VirtualFolderMoveResultDto(true, row));
        // Sous-arbre par ParentId, comme le serveur : le dossier, puis ses descendants par niveau.
        var subtree = new List<int> { folderId };
        for (int k = 0; k < subtree.Count; k++) subtree.AddRange(_folders.Where(f => f.ParentId == subtree[k] && !subtree.Contains(f.Id)).Select(f => f.Id));
        string newPath = (parent?.Path.TrimEnd('/') ?? "") + "/" + row.Name;
        if (_folders.Any(f => !subtree.Contains(f.Id) && f.Path.Equals(newPath, StringComparison.OrdinalIgnoreCase)))
            throw new InvalidOperationException($"Le dossier « {row.Name} » existe déjà dans {(parent is null ? "la racine des dossiers" : $"« {parent.Name} »")}.");
        var paths = new Dictionary<int, string> { [folderId] = newPath };
        foreach (int id in subtree.Skip(1)) { var f = _folders.First(x => x.Id == id); paths[id] = paths[f.ParentId!.Value] + "/" + f.Name; }
        for (int i = 0; i < _folders.Count; i++)
            if (paths.TryGetValue(_folders[i].Id, out var path)) _folders[i] = _folders[i] with { Path = path, ParentId = _folders[i].Id == folderId ? parentId : _folders[i].ParentId };
        return Task.FromResult(new VirtualFolderMoveResultDto(true, _folders.First(f => f.Id == folderId)));
    }

    public Task<bool> DeleteFolderAsync(int folderId, CancellationToken ct = default)
    {
        if (_folders.FirstOrDefault(f => f.Id == folderId) is { } row && _folders.Any(f => f.ParentId == folderId))
            throw new InvalidOperationException($"Le dossier « {row.Name} » a des sous-dossiers : supprimez-les d'abord.");
        _members.RemoveWhere(m => m.Folder == folderId);
        return Task.FromResult(_folders.RemoveAll(f => f.Id == folderId) > 0);
    }


    // ------------------------------------------------------------------ categories secondaires (contrat 1.33) : memes regles et memes phrases que le serveur

    /// <summary>Vrai : la demonstration joue un serveur 1.33. Faux (tests) : un serveur plus ancien, sans categories secondaires.</summary>
    public bool KnowsSecondaryCategories { get; set; } = true;
    public bool HasSecondaryCategories => KnowsSecondaryCategories;

    /// <summary>Appels a <see cref="SetSecondaryCategoryAsync"/> (un geste = un appel par categorie).</summary>
    public int SecondaryCalls { get; private set; }

    public Task<MediaCategoryMembershipResultDto> SetSecondaryCategoryAsync(MediaCategoryMembershipRequest r, CancellationToken ct = default)
    {
        if (!KnowsSecondaryCategories) throw new NotSupportedException("ce serveur est trop ancien pour ranger un titre dans plusieurs catégories (contrat 1.33 requis) : mettez-le à jour.");
        SecondaryCalls++;
        var ids = r.Ids.Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucun élément choisi.");
        var category = _categories.FirstOrDefault(x => x.Id == r.CategoryId) ?? throw new ArgumentException($"Catégorie n° {r.CategoryId} inconnue pour cette station.");
        var refused = new List<MediaCategoryRefusalDto>();
        int changed = 0, unchanged = 0;
        var changedIds = new List<long>();
        foreach (long id in ids.Where(_items.ContainsKey))
        {
            var d = _items[id];
            string label = MediaDeleteRules.Label(d.Artist, d.Title);
            bool present = Secondary(d).Contains(category.Id);
            if (d.CategoryId == category.Id) refused.Add(new MediaCategoryRefusalDto(id, label, r.Remove ? MediaCategoryRules.RefusedPrimary : MediaCategoryRules.RefusedAlreadyPrimary));
            else if (r.Remove) { if (!present) { unchanged++; continue; } _items[id] = d with { SecondaryCategoryIds = Secondary(d).Where(s => s != category.Id).ToList() }; changed++; changedIds.Add(id); }
            else if (present) unchanged++;
            else if (d.CategoryId is null) refused.Add(new MediaCategoryRefusalDto(id, label, MediaCategoryRules.RefusedNoPrimary));
            else if (!MediaCategoryRules.CanAlsoBelong(d.Kind, category.Kind)) refused.Add(new MediaCategoryRefusalDto(id, label, MediaCategoryRules.RefusedKind));
            else { _items[id] = d with { SecondaryCategoryIds = Secondary(d).Append(category.Id).ToList() }; changed++; changedIds.Add(id); }
        }
        return Task.FromResult(new MediaCategoryMembershipResultDto(changed, unchanged, ids.Count(id => !_items.ContainsKey(id)), refused, changedIds));
    }
    // ------------------------------------------------------------------ gerer les categories : memes regles et memes phrases que le serveur

    public bool CanManageCategories => true;

    /// <summary>Vrai : la demonstration supprime une categorie comme un serveur 1.25. Faux (tests) : elle joue un serveur plus ancien (pas de DeleteBlockers, suppression refusee).</summary>
    public bool DeletesCategories { get; set; } = true;

    /// <summary>
    /// Raisons de plus, par categorie, de refuser la suppression : la demonstration n'a ni horloges, ni sequences, ni racines de scan a elle (tests :
    /// « La catégorie X sert dans les horloges MATIN : changez ces créneaux d'abord. »).
    /// </summary>
    public Dictionary<int, string> CategoryRefusals { get; } = new();

    /// <summary>Appels a <see cref="DeleteCategoryAsync"/>.</summary>
    public int CategoryDeleteCalls { get; private set; }

    /// <summary>Dans l'ordre du serveur : elements ranges dedans (manquants et hors diffusion compris), sous-categories, puis ce que les tests ajoutent.</summary>
    private List<string> DeleteBlockers(CategoryDto c)
    {
        var reasons = new List<string>();
        int items = _items.Values.Count(m => m.CategoryId == c.Id);
        if (items > 0) reasons.Add(CategoryRules.HasItems(c.Code, items));
        int secondary = _items.Values.Count(m => Secondary(m).Contains(c.Id));
        if (secondary > 0) reasons.Add(CategoryRules.HasSecondaryItems(c.Code, secondary));
        if (_categories.Any(x => x.ParentId == c.Id)) reasons.Add(CategoryRules.HasChildren(c.Code));
        if (CategoryRefusals.TryGetValue(c.Id, out var more)) reasons.Add(more);
        return reasons;
    }

    public Task<CategoryDto> CreateCategoryAsync(CategoryCreateRequest request, CancellationToken ct = default)
    {
        var (code, name, color) = CategoryRules.Clean(request);
        if (_categories.Any(c => c.Code.Equals(code, StringComparison.OrdinalIgnoreCase))) throw new InvalidOperationException(CategoryRules.Duplicate(code));
        var category = new CategoryDto(_categories.Max(c => c.Id) + 1, 1, code, name, request.Kind, color, null);
        _categories.Add(category);
        return Task.FromResult(category);
    }

    /// <summary>Le serveur reverifie au moment de supprimer : une categorie remplie depuis la liste lue est refusee avec la premiere raison, comme un 409.</summary>
    public Task<CategoryDto> DeleteCategoryAsync(int categoryId, CancellationToken ct = default)
    {
        if (!DeletesCategories) throw new NotSupportedException(Radio.Client.Core.Api.ApiMediaStore.CategoryDeleteTooOld);
        CategoryDeleteCalls++;
        var category = _categories.FirstOrDefault(c => c.Id == categoryId) ?? throw new ArgumentException($"Catégorie n° {categoryId} inconnue.");
        var reasons = DeleteBlockers(category);
        if (reasons.Count > 0) throw new InvalidOperationException(reasons[0]);
        _categories.Remove(category);
        return Task.FromResult(category with { DeleteBlockers = Array.Empty<string>() });
    }

    /// <summary>Longue liste de categories (captures, tests) : chacune recoit <paramref name="items"/> elements neutres de sa nature.</summary>
    public void AddCategory(CategoryDto category, int items = 0)
    {
        _categories.Add(category);
        for (int i = 0; i < items; i++)
        {
            long id = _nextId++;
            var now = DateTime.UtcNow;
            _items[id] = new MediaDetailDto(id, 1, category.Kind, category.Id, category.Name, $"{category.Name} {i + 1}", "Radio Démo", null, null, null, null, null, null, null, null, null, null, null, null, null, null,
                true, false, null, null, 0, 0, null, $"/srv/audio/demo/{id}.mp3", 800_000, 30_000, 48000, 2, null, "mp3", -16, 3, -1, 0, now.AddDays(-60),
                new CuePointsDto(0, 30_000, null, null, 29_000, null, 200, 0), now.AddDays(-200), now, null, 0, new List<string>());
        }
    }
}
