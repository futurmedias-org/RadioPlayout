using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core;

/// <summary>
/// Mediatheque vue du client : arbre de navigation avec compteurs (categories, dossiers virtuels, types, filtres speciaux),
/// pages de resultats tries, fiche complete, historique de diffusion et mise a jour des metadonnees (auditee par l'API).
/// Les champs venant du scan (fichier, format, analyse, marqueurs automatiques) ne sont jamais modifies ici.
/// </summary>
public sealed class MediaLibraryService
{
    private readonly Func<RadioDbContext> _db;

    public MediaLibraryService(Func<RadioDbContext> db) => _db = db;

    public async Task<MediaTreeDto> TreeAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var now = DateTime.UtcNow;
        var live = db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && !m.IsMissing && m.IsEnabled);
        int total = await live.CountAsync(ct);
        var byCategory = await live.Where(m => m.CategoryId != null).GroupBy(m => m.CategoryId!.Value).Select(g => new { Id = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Id, x => x.Count, ct);
        var byKind = await live.GroupBy(m => m.Kind).Select(g => new { Kind = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Kind, x => x.Count, ct);
        var byFolder = await db.VirtualFolderItems.AsNoTracking().Where(f => f.MediaItem!.StationId == stationId && !f.MediaItem.IsMissing && f.MediaItem.IsEnabled)
            .GroupBy(f => f.VirtualFolderId).Select(g => new { Id = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Id, x => x.Count, ct);
        var categories = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).OrderBy(c => c.SortOrder).ThenBy(c => c.Name).ToListAsync(ct);
        var folders = await db.VirtualFolders.AsNoTracking().Where(f => f.StationId == stationId).OrderBy(f => f.SortOrder).ThenBy(f => f.Name).ToListAsync(ct);
        int missing = await db.MediaItems.CountAsync(m => m.StationId == stationId && m.IsMissing, ct);
        int disabled = await db.MediaItems.CountAsync(m => m.StationId == stationId && !m.IsEnabled && !m.IsMissing, ct);
        int trash = await db.MediaItems.CountAsync(m => m.StationId == stationId && !m.IsEnabled, ct);
        int expired = await db.MediaItems.CountAsync(m => m.StationId == stationId && m.EndDate != null && m.EndDate < now, ct);
        var since = now.AddDays(-7);
        int recent = await db.MediaItems.CountAsync(m => m.StationId == stationId && m.AddedAt >= since && !m.IsMissing, ct);

        var nodes = new List<MediaTreeNodeDto>
        {
            new("all", null, "Tout", total, Filter: "live"),
            new("categories", null, "Catégories", byCategory.Values.Sum()),
        };
        // Les compteurs de categories remontent aux parents (une categorie parente compte ses enfants).
        var catCount = new Dictionary<int, int>();
        foreach (var c in categories) catCount[c.Id] = byCategory.GetValueOrDefault(c.Id);
        foreach (var c in categories.OrderByDescending(c => Depth(c.Id, categories)))
            if (c.ParentId is { } p && catCount.ContainsKey(p)) catCount[p] += catCount[c.Id];
        // Categories secondaires (contrat 1.33) : titres d'autres categories qui sont aussi dans celle-ci ou ses sous-categories, chacun compte une fois.
        // Regroupement en base : par couple (categorie secondaire, categorie principale) pour les titres qui n'ont qu'une
        // categorie secondaire ; seuls les titres qui en ont plusieurs (a ne pas compter deux fois dans un meme sous-arbre) sont lus ligne a ligne.
        var liveSecondary = db.MediaItemCategories.AsNoTracking().Where(s => s.MediaItem!.StationId == stationId && !s.MediaItem.IsMissing && s.MediaItem.IsEnabled);
        var multi = liveSecondary.GroupBy(s => s.MediaItemId).Where(g => g.Count() > 1).Select(g => g.Key);
        var grouped = await liveSecondary.Where(s => !multi.Contains(s.MediaItemId))
            .GroupBy(s => new { s.CategoryId, Primary = s.MediaItem!.CategoryId }).Select(g => new { g.Key.CategoryId, g.Key.Primary, Count = g.Count() }).ToListAsync(ct);
        var multiRows = await liveSecondary.Where(s => multi.Contains(s.MediaItemId)).Select(s => new { s.MediaItemId, s.CategoryId, Primary = s.MediaItem!.CategoryId }).ToListAsync(ct);
        var links = categories.Select(c => (c.Id, c.ParentId)).ToList();
        int SecondaryCount(int id)
        {
            if (grouped.Count == 0 && multiRows.Count == 0) return 0;
            var subtree = SelfAndDescendants(id, links).ToHashSet();
            bool Outside(int? primary) => !(primary is { } p && subtree.Contains(p));
            return grouped.Where(g => subtree.Contains(g.CategoryId) && Outside(g.Primary)).Sum(g => g.Count)
                + multiRows.Where(s => subtree.Contains(s.CategoryId) && Outside(s.Primary)).Select(s => s.MediaItemId).Distinct().Count();
        }
        foreach (var c in categories)
            // Sans Kind : sur un noeud, il filtre la liste (noeuds « kind:… ») ; or un dossier montre tout ce qu'il compte, quelle que soit la nature de chaque element.
            nodes.Add(new MediaTreeNodeDto("cat:" + c.Id, c.ParentId is { } p ? "cat:" + p : "categories", $"{c.Code} · {c.Name}", catCount[c.Id], CategoryId: c.Id, Color: c.Color,
                SecondaryCount: SecondaryCount(c.Id)));
        if (folders.Count > 0)
        {
            nodes.Add(new MediaTreeNodeDto("folders", null, "Dossiers", byFolder.Values.Sum()));
            foreach (var f in folders)
                nodes.Add(new MediaTreeNodeDto("fol:" + f.Id, f.ParentId is { } p ? "fol:" + p : "folders", f.Name, byFolder.GetValueOrDefault(f.Id), FolderId: f.Id));
        }
        nodes.Add(new MediaTreeNodeDto("kinds", null, "Types", total));
        foreach (var k in Enum.GetValues<ItemKind>())
            if (byKind.TryGetValue(k, out var n) && n > 0) nodes.Add(new MediaTreeNodeDto("kind:" + k, "kinds", KindLabel(k), n, Kind: k));
        nodes.Add(new MediaTreeNodeDto("special", null, "États", missing + disabled + expired + recent));
        nodes.Add(new MediaTreeNodeDto("recent", "special", "Ajoutés depuis 7 jours", recent, Filter: "recent"));
        nodes.Add(new MediaTreeNodeDto("missing", "special", "Fichiers manquants", missing, Filter: "missing"));
        nodes.Add(new MediaTreeNodeDto("disabled", "special", "Hors diffusion", disabled, Filter: "disabled"));
        nodes.Add(new MediaTreeNodeDto("expired", "special", "Périmés (date de fin passée)", expired, Filter: "expired"));
        // Toutes les fiches hors diffusion, fichier present ou non : l'ancienne corbeille (ADR-0035), que les postes de moins de 1.24 montrent encore sous ce nom ; un
        // poste 1.24 en fait le filtre « Hors diffusion », visible seulement s'il en reste. « Hors diffusion » (etats) reste le sous-ensemble dont le fichier est la.
        nodes.Add(new MediaTreeNodeDto("trash", null, "Hors diffusion (ancienne corbeille)", trash, Filter: "trash"));
        return new MediaTreeDto(stationId, total, nodes);
    }

    /// <summary>La categorie et toutes ses sous-categories (parcours en largeur, boucle de parents sans effet).</summary>
    public static List<int> SelfAndDescendants(int root, IEnumerable<(int Id, int? ParentId)> categories)
    {
        var children = categories.Where(c => c.ParentId is not null && c.ParentId != c.Id).ToLookup(c => c.ParentId!.Value, c => c.Id);
        var result = new List<int> { root };
        var seen = new HashSet<int> { root };
        for (int i = 0; i < result.Count; i++)
            foreach (var child in children[result[i]])
                if (seen.Add(child)) result.Add(child);
        return result;
    }

    private static int Depth(int id, List<Data.Category> all)
    {
        int d = 0;
        var c = all.FirstOrDefault(x => x.Id == id);
        while (c?.ParentId is { } p && d < 16) { d++; c = all.FirstOrDefault(x => x.Id == p); }
        return d;
    }

    public static string KindLabel(ItemKind k) => k switch
    {
        ItemKind.Music => "Musique",
        ItemKind.Jingle => "Jingles",
        ItemKind.Id => "Identifiants",
        ItemKind.Sweeper => "Virgules sonores",
        ItemKind.Ad => "Publicité",
        ItemKind.News => "Info",
        ItemKind.Voicetrack => "Voice tracks",
        ItemKind.Bed => "Tapis",
        _ => "Autres",
    };

    public async Task<MediaPageDto> PageAsync(int stationId, MediaQueryDto q, CancellationToken ct = default)
    {
        using var db = _db();
        string? filter = q.Filter is "live" ? null : q.Filter;
        // Une categorie montre aussi ses sous-categories, comme son compteur dans l'arbre (par exemple une categorie « BRUITAGES » migree de mAirList et ses sous-dossiers).
        List<int>? categoryIds = null;
        if (q.CategoryId is { } root)
        {
            var links = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).Select(c => new { c.Id, c.ParentId }).ToListAsync(ct);
            categoryIds = SelfAndDescendants(root, links.Select(c => (c.Id, c.ParentId)));
        }
        // Comme les compteurs de l'arbre : tout ce qui est present et actif, quelle que soit sa periode de diffusion. Un element perime ou a venir reste visible
        // dans son dossier (le poste l'ecrit sur la ligne) ; c'est le tirage qui respecte les dates, pas la mediatheque.
        var request = new MediaSearchRequest(stationId, q.Text, q.Kind, q.CategoryId, q.FolderId, IncludeExpired: true, OrderBy: q.OrderBy, Descending: q.Descending, Skip: Math.Max(0, q.Skip), Take: Math.Clamp(q.Take, 1, 500), Filter: filter,
            CategoryIds: categoryIds is { Count: > 1 } ? categoryIds : null, IncludeSecondary: q.IncludeSecondary);
        return new MediaPageDto(await MediaSearch.CountAsync(db, request, ct), request.Skip, await MediaSearch.PageItemsAsync(db, request, ct));
    }

    /// <summary>
    /// Recherche multi-criteres (annees, nature, categories, texte, filtre special), avec le total sans pagination : jamais toute la
    /// mediatheque d'un coup (1 000 lignes au plus par page).
    /// </summary>
    public async Task<MediaPageDto> SearchAsync(MediaSearchRequest request, CancellationToken ct = default)
    {
        using var db = _db();
        var r = request with { Skip = Math.Max(0, request.Skip), Take = Math.Clamp(request.Take, 1, 1000) };
        return new MediaPageDto(await MediaSearch.CountAsync(db, r, ct), r.Skip, await MediaSearch.PageItemsAsync(db, r, ct));
    }

    public async Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.AsNoTracking().Include(x => x.Category).Include(x => x.SecondaryCategories).Include(x => x.Folders).ThenInclude(f => f.VirtualFolder).FirstOrDefaultAsync(x => x.Id == id, ct);
        return m is null ? null : ToDetail(m);
    }

    public static MediaDetailDto ToDetail(Data.MediaItem m) => new(
        m.Id, m.StationId, m.Kind, m.CategoryId, m.Category?.Name,
        m.Title, m.Artist, m.Album, m.AlbumArtist, m.Year, m.Genre, m.Label, m.Publisher,
        m.Author, m.Composer, m.Isrc, m.Language, m.Bpm, m.Mood, m.Energy, m.Comment,
        m.IsEnabled, m.IsMissing, m.StartDate, m.EndDate, m.DaypartHoursMask, m.DaypartDaysMask, m.GainOverrideDb,
        m.FilePath, m.FileSize, m.DurationMs, m.SampleRate, m.Channels, m.BitrateKbps, m.Codec,
        m.LoudnessLufs, m.LoudnessRangeLu, m.TruePeakDbtp, m.ReplayGainDb, m.AnalyzedAt,
        m.EffectiveCues(), m.AddedAt, m.UpdatedAt, m.LastPlayedAt, m.PlayCount,
        m.Folders.Select(f => f.VirtualFolder?.Path ?? f.VirtualFolder?.Name ?? "").Where(s => s.Length > 0).ToList(), m.WeekMask,
        // Contrat 1.33 : categories secondaires dans l'ordre de leur ajout (vide si la fiche a ete lue sans elles : ajout d'un fichier neuf).
        m.SecondaryCategories.Where(s => s.CategoryId != m.CategoryId).OrderBy(s => s.AddedAt).ThenBy(s => s.CategoryId).Select(s => s.CategoryId).ToList());

    public async Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(x => x.Id == id, ct);
        if (m is null) return null;
        var now = DateTime.UtcNow;
        var d7 = now.AddDays(-7);
        var d30 = now.AddDays(-30);
        var q = db.AsRun.AsNoTracking().Where(a => a.MediaItemId == id);
        int last7 = await q.CountAsync(a => a.StartedAtUtc >= d7, ct);
        int last30 = await q.CountAsync(a => a.StartedAtUtc >= d30, ct);
        var entries = await q.OrderByDescending(a => a.StartedAtUtc).Take(Math.Clamp(take, 1, 500))
            .Select(a => new MediaHistoryEntryDto(a.StartedAtUtc, a.EndedAtUtc, a.PlayedMs, a.Source, a.HolderName, a.Note)).ToListAsync(ct);
        return new MediaHistoryDto(id, m.PlayCount, m.LastPlayedAt, last7, last30, entries);
    }

    /// <summary>Met a jour les metadonnees editables ; leve ArgumentException si la fiche est incoherente (titre vide, categorie d'une autre station).</summary>
    public async Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(r.Title)) throw new ArgumentException("Le titre est obligatoire");
        if (r.Year is { } y && (y < 1900 || y > 2100)) throw new ArgumentException("Année hors limites");
        if (r.Bpm is { } b && (b < 20 || b > 400)) throw new ArgumentException("BPM hors limites (20 à 400)");
        if (r.Energy is { } e && (e < 0 || e > 10)) throw new ArgumentException("Énergie entre 0 et 10");
        if (r.GainOverrideDb is { } g && (g < -24 || g > 12)) throw new ArgumentException("Gain forcé entre -24 et +12 dB");
        if (r.StartDate is { } s && r.EndDate is { } en && en < s) throw new ArgumentException("La date de fin précède la date de début");
        if (!WeekMasks.IsValid(r.WeekMask)) throw new ArgumentException("Masque de diffusion : 168 caractères 0 ou 1 (7 jours × 24 heures)");
        if (r.WeekMask is { Length: WeekMasks.Length } wm && wm.All(c => c == '0')) throw new ArgumentException("Masque de diffusion : au moins une heure diffusable");
        using var db = _db();
        var m = await db.MediaItems.Include(x => x.Category).Include(x => x.SecondaryCategories).Include(x => x.Folders).ThenInclude(f => f.VirtualFolder).FirstOrDefaultAsync(x => x.Id == id, ct)
            ?? throw new ArgumentException($"Élément #{id} introuvable");
        if (r.CategoryId is { } cid)
        {
            var cat = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == cid, ct) ?? throw new ArgumentException("Catégorie inconnue");
            if (cat.StationId != m.StationId) throw new ArgumentException("Catégorie d'une autre station");
        }
        m.Title = r.Title.Trim(); m.Artist = (r.Artist ?? "").Trim(); m.Album = Clean(r.Album); m.AlbumArtist = Clean(r.AlbumArtist); m.Year = r.Year; m.Genre = Clean(r.Genre);
        m.Label = Clean(r.Label); m.Publisher = Clean(r.Publisher); m.Author = Clean(r.Author); m.Composer = Clean(r.Composer); m.Isrc = Clean(r.Isrc)?.ToUpperInvariant();
        m.Language = Clean(r.Language); m.Bpm = r.Bpm; m.Mood = Clean(r.Mood); m.Energy = r.Energy; m.Comment = Clean(r.Comment);
        m.Kind = r.Kind; m.CategoryId = r.CategoryId; m.IsEnabled = r.IsEnabled; m.StartDate = r.StartDate; m.EndDate = r.EndDate;
        // Categories secondaires (contrat 1.33) : la demande n'en parle pas (un poste plus ancien ne les connait pas, un recent passe par POST S/media/categories),
        // elles restent ; seule celle qui devient principale en sort (jamais les deux a la fois).
        if (r.CategoryId is { } primary) m.SecondaryCategories.RemoveAll(s => s.CategoryId == primary);
        // La nature a pu changer : les categories secondaires qu'elle n'admet plus partent (la fiche rendue le montre).
        await DropIncompatibleSecondary(db, m, ct);
        m.DaypartHoursMask = r.DaypartHoursMask; m.DaypartDaysMask = r.DaypartDaysMask; m.GainOverrideDb = r.GainOverrideDb; m.WeekMask = WeekMasks.Normalize(r.WeekMask);
        m.SearchText = RadioDbContext.NormalizeSearchText(m.Artist, m.Title, m.Album, m.AlbumArtist);
        m.UpdatedAt = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        if (m.CategoryId != m.Category?.Id) m.Category = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == m.CategoryId, ct);
        return ToDetail(m);
    }

    /// <summary>
    /// Classement en lot : range les elements
    /// donnes de la station dans une categorie ; avec <paramref name="alignKind"/>, leur nature suit celle de la categorie (un jingle importe
    /// comme musique devient jingle en entrant dans JINGLE). Par paquets de 500, sans toucher aux autres champs. Rend le nombre d'elements
    /// dont la categorie a change, celui dont la nature a change et le nombre de categories secondaires retirees parce que la nouvelle nature ne les admet
    /// plus. ArgumentException : categorie inconnue ou d'une autre station.
    /// </summary>
    public async Task<(int Moved, int KindChanged, int SecondaryRemoved)> AssignCategoryAsync(int stationId, IReadOnlyCollection<long> ids, int categoryId, bool alignKind, CancellationToken ct = default)
    {
        using var db = _db();
        var cat = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == categoryId && c.StationId == stationId, ct)
            ?? throw new ArgumentException($"Catégorie #{categoryId} inconnue pour cette station");
        int moved = 0, kinds = 0, secondaryRemoved = 0;
        foreach (var chunk in ids.Distinct().Chunk(500))
        {
            var list = chunk.ToList();
            var items = await db.MediaItems.Where(m => m.StationId == stationId && list.Contains(m.Id)).ToListAsync(ct);
            var kindChanged = new List<long>();
            foreach (var m in items)
            {
                bool changed = false;
                if (m.CategoryId != cat.Id) { m.CategoryId = cat.Id; moved++; changed = true; }
                if (alignKind && m.Kind != cat.Kind) { m.Kind = cat.Kind; kinds++; changed = true; kindChanged.Add(m.Id); }
                if (changed) m.UpdatedAt = DateTime.UtcNow;
            }
            await db.SaveChangesAsync(ct);
            // Categorie secondaire devenue principale : jamais les deux a la fois.
            var stationIds = items.Select(m => m.Id).ToList();
            await db.MediaItemCategories.Where(s => s.CategoryId == cat.Id && stationIds.Contains(s.MediaItemId)).ExecuteDeleteAsync(ct);
            // Nature alignee sur la categorie : les categories secondaires qu'elle n'admet plus partent.
            secondaryRemoved += await DropIncompatibleSecondaryAsync(db, kindChanged, ct);
            db.ChangeTracker.Clear();
        }
        return (moved, kinds, secondaryRemoved);
    }

    /// <summary>
    /// Ancienne corbeille (ADR-0035), gardee pour les postes de moins de 1.24 (DELETE S/media/{id}) : la fiche passe hors diffusion (IsEnabled = false), le fichier
    /// reste en place ; l'element sort des tirages, de l'arbre et des pages par defaut, et n'apparait plus que sous le filtre « trash ». Plus rien d'autre ne
    /// l'appelle : supprimer, c'est <see cref="MediaDeletionService"/>. False si l'element est inconnu ou deja hors diffusion.
    /// </summary>
    public async Task<bool> TrashAsync(long id, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == id, ct);
        if (m is null || !m.IsEnabled) return false;
        m.IsEnabled = false;
        m.UpdatedAt = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return true;
    }

    /// <summary>Remet en diffusion une fiche hors diffusion (ancienne corbeille, migration). False si l'element est inconnu ou deja diffusable.</summary>
    public async Task<bool> RestoreAsync(long id, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == id, ct);
        if (m is null || m.IsEnabled) return false;
        m.IsEnabled = true;
        m.UpdatedAt = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return true;
    }

    // ------------------------------------------------------------------ ranger sans toucher aux fichiers (contrat 1.19, complement ADR-0035)

    /// <summary>Au plus autant d'identifiants par requete : la liste passe dans un IN, le deplacement entier reste une seule transaction.</summary>
    private const int MoveChunk = 1000;

    /// <summary>
    /// Range des elements : nouvelle categorie (unique par element), entree dans un dossier virtuel, sortie d'un dossier virtuel. Un seul appel, une
    /// seule transaction, une seule version de synchronisation quel que soit le nombre d'elements. Le fichier ne bouge jamais et le scan ne repasse pas
    /// dessus (il ne fixe la categorie que d'un element nouveau). Les heures deja generees gardent leurs lignes : seule la prochaine generation tire
    /// autrement. Sans <see cref="MediaMoveRequest.Confirmed"/>, un deplacement lourd ou qui viderait une source de la programmation n'ecrit rien et
    /// rend la question a poser (<see cref="MoveConfirmationAsync"/>). ArgumentException : demande invalide, destination inconnue de cette station.
    /// </summary>
    public async Task<MediaMoveResultDto> MoveAsync(int stationId, MediaMoveRequest r, CancellationToken ct = default)
    {
        var ids = (r.Ids ?? Array.Empty<long>()).Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucun élément à déplacer.");
        if (ids.Count > MediaMoveRules.MaxItems) throw new ArgumentException($"{MediaMoveRules.MaxItems} éléments au plus par déplacement.");
        if (r.CategoryId is null && r.FolderId is null && r.FromFolderId is null) throw new ArgumentException("Destination manquante : une catégorie ou un dossier.");
        if (r.FolderId is not null && r.FolderId == r.FromFolderId) throw new ArgumentException("Ces éléments sont déjà dans ce dossier.");

        await using var sync = SyncBatch.Begin(_db);
        using var db = _db();
        Category? category = null;
        if (r.CategoryId is { } categoryId)
            category = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == categoryId && c.StationId == stationId, ct) ?? throw new ArgumentException($"Catégorie n° {categoryId} inconnue pour cette station.");
        VirtualFolder? folder = null, fromFolder = null;
        if (r.FolderId is { } folderId)
            folder = await db.VirtualFolders.AsNoTracking().FirstOrDefaultAsync(f => f.Id == folderId && f.StationId == stationId, ct) ?? throw new ArgumentException($"Dossier n° {folderId} inconnu pour cette station.");
        if (r.FromFolderId is { } fromId)
            fromFolder = await db.VirtualFolders.AsNoTracking().FirstOrDefaultAsync(f => f.Id == fromId && f.StationId == stationId, ct) ?? throw new ArgumentException($"Dossier n° {fromId} inconnu pour cette station.");

        var items = new List<MoveItem>(ids.Count);
        foreach (var chunk in ids.Chunk(MoveChunk))
        {
            var list = chunk.ToList();
            items.AddRange(await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && list.Contains(m.Id))
                .Select(m => new MoveItem(m.Id, m.CategoryId, m.Kind, m.IsEnabled && !m.IsMissing)).ToListAsync(ct));
        }
        int ignored = ids.Count - items.Count;
        if (items.Count == 0) return new MediaMoveResultDto(true, 0, 0, ignored);

        if (!r.Confirmed && await MoveConfirmationAsync(db, stationId, items, category, folder, fromFolder, ct) is { } question)
            return new MediaMoveResultDto(false, 0, 0, ignored, ConfirmQuestion: question.Question, ConfirmDetail: question.Detail);

        // Sous la strategie de reprise de MariaDB, une transaction explicite passe par elle.
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(() => ApplyMoveAsync(db, stationId, items, ignored, category, folder, fromFolder, ct));
    }

    private static async Task<MediaMoveResultDto> ApplyMoveAsync(RadioDbContext db, int stationId, List<MoveItem> items, int ignored, Category? category, VirtualFolder? folder, VirtualFolder? fromFolder, CancellationToken ct)
    {
        db.ChangeTracker.Clear();
        await using var tx = await db.Database.BeginTransactionAsync(ct);
        var now = DateTime.UtcNow;
        int kinds = 0;
        var moved = new HashSet<long>();
        var undoCategories = new List<MediaMoveUndoGroupDto>();
        var wasSecondary = new List<long>();
        int secondaryRemoved = 0;
        if (category is not null)
        {
            int targetId = category.Id;
            var changing = items.Where(i => i.CategoryId != targetId).ToList();
            foreach (var group in changing.GroupBy(i => (i.CategoryId, i.Kind)))
                undoCategories.Add(new MediaMoveUndoGroupDto(group.Key.CategoryId, group.Key.Kind, group.Select(i => i.Id).ToList()));
            foreach (var chunk in changing.Select(i => i.Id).Chunk(MoveChunk))
            {
                var list = chunk.ToList();
                await db.MediaItems.Where(m => list.Contains(m.Id)).ExecuteUpdateAsync(s => s.SetProperty(m => m.CategoryId, targetId).SetProperty(m => m.UpdatedAt, now), ct);
            }
            foreach (var group in changing.GroupBy(i => MediaMoveRules.KindAfterMove(i.Kind, category.Kind)))
            {
                var toChange = group.Where(i => i.Kind != group.Key).Select(i => i.Id).ToList();
                kinds += toChange.Count;
                ItemKind kind = group.Key;
                foreach (var chunk in toChange.Chunk(MoveChunk))
                {
                    var list = chunk.ToList();
                    await db.MediaItems.Where(m => list.Contains(m.Id)).ExecuteUpdateAsync(s => s.SetProperty(m => m.Kind, kind), ct);
                }
            }
            moved.UnionWith(changing.Select(i => i.Id));
            // Nature changee par le deplacement (un titre range dans les jingles devient jingle) : ses categories secondaires d'une autre nature partent,
            // sinon une categorie de musique pourrait encore le tirer.
            secondaryRemoved = await DropIncompatibleSecondaryAsync(db, changing.Where(i => MediaMoveRules.KindAfterMove(i.Kind, category.Kind) != i.Kind).Select(i => i.Id).ToList(), ct);
            // Categorie secondaire devenue principale : la ligne secondaire part, l'annulation la rendra (MediaMoveUndoDto.WasSecondary).
            foreach (var chunk in changing.Select(i => i.Id).Chunk(MoveChunk))
            {
                var list = chunk.ToList();
                var promoted = await db.MediaItemCategories.AsNoTracking().Where(s => s.CategoryId == targetId && list.Contains(s.MediaItemId)).Select(s => s.MediaItemId).ToListAsync(ct);
                if (promoted.Count == 0) continue;
                wasSecondary.AddRange(promoted);
                await db.MediaItemCategories.Where(s => s.CategoryId == targetId && promoted.Contains(s.MediaItemId)).ExecuteDeleteAsync(ct);
            }
        }

        var found = items.Select(i => i.Id).ToList();
        var added = folder is null ? new List<long>() : await AddToFolderAsync(db, folder.Id, found, now, ct);
        var removed = fromFolder is null ? new List<long>() : await RemoveFromFolderAsync(db, fromFolder.Id, found, ct);
        moved.UnionWith(added);
        moved.UnionWith(removed);
        if (moved.Count > 0) await SyncVersionStore.MarkChangedAsync(db, stationId, new[] { SyncDomains.Media }, ct);
        await tx.CommitAsync(ct);
        var undo = moved.Count == 0 ? null : new MediaMoveUndoDto(undoCategories, folder?.Id, added, fromFolder?.Id, removed,
            wasSecondary.Count > 0 ? category!.Id : null, wasSecondary.Count > 0 ? wasSecondary : null);
        return new MediaMoveResultDto(true, moved.Count, items.Count - moved.Count, ignored, kinds, Undo: undo, SecondaryRemoved: secondaryRemoved);
    }

    /// <summary>Defait un deplacement : l'etat rendu par <see cref="MoveAsync"/>, dans une seule transaction. Rien de ce qui appartient a une autre station n'est touche.</summary>
    public async Task<MediaMoveResultDto> UndoMoveAsync(int stationId, MediaMoveUndoDto undo, CancellationToken ct = default)
    {
        await using var sync = SyncBatch.Begin(_db);
        using var db = _db();
        var known = (await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).Select(c => c.Id).ToListAsync(ct)).ToHashSet();
        foreach (var g in undo.Categories)
            if (g.CategoryId is { } c && !known.Contains(c)) throw new ArgumentException($"La catégorie n° {c} n'existe plus : le déplacement ne peut plus être annulé.");
        if (undo.SecondaryCategoryId is { } sc && !known.Contains(sc)) throw new ArgumentException($"La catégorie n° {sc} n'existe plus : le déplacement ne peut plus être annulé.");
        if (undo.FolderId is { } f1 && !await db.VirtualFolders.AnyAsync(f => f.Id == f1 && f.StationId == stationId, ct)) throw new ArgumentException($"Le dossier n° {f1} n'existe plus : le déplacement ne peut plus être annulé.");
        if (undo.FromFolderId is { } f2 && !await db.VirtualFolders.AnyAsync(f => f.Id == f2 && f.StationId == stationId, ct)) throw new ArgumentException($"Le dossier n° {f2} n'existe plus : le déplacement ne peut plus être annulé.");
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(() => ApplyUndoAsync(db, stationId, undo, ct));
    }

    private static async Task<MediaMoveResultDto> ApplyUndoAsync(RadioDbContext db, int stationId, MediaMoveUndoDto undo, CancellationToken ct)
    {
        db.ChangeTracker.Clear();
        await using var tx = await db.Database.BeginTransactionAsync(ct);
        var now = DateTime.UtcNow;
        var touched = new HashSet<long>();
        var restoredKind = new List<long>();
        foreach (var g in undo.Categories)
        {
            foreach (var chunk in g.Ids.Distinct().Chunk(MoveChunk))
            {
                var list = chunk.ToList();
                int? categoryId = g.CategoryId;
                ItemKind kind = g.Kind;
                await db.MediaItems.Where(m => m.StationId == stationId && list.Contains(m.Id))
                    .ExecuteUpdateAsync(s => s.SetProperty(m => m.CategoryId, categoryId).SetProperty(m => m.Kind, kind).SetProperty(m => m.UpdatedAt, now), ct);
                // La categorie principale remise ne reste pas aussi secondaire (un autre poste a pu l'y ajouter entre-temps : relecture).
                if (categoryId is { } primary) await db.MediaItemCategories.Where(s => s.CategoryId == primary && list.Contains(s.MediaItemId)).ExecuteDeleteAsync(ct);
                restoredKind.AddRange(list);
                touched.UnionWith(list);
            }
        }
        // Contrat 1.33 : la categorie de destination redevient secondaire pour ceux qui l'avaient avant le deplacement (s'ils ne l'ont pas reprise en principale).
        if (undo.SecondaryCategoryId is { } secondaryId && undo.WasSecondary is { Count: > 0 } was)
        {
            var back = await StationItemsAsync(db, stationId, was, ct);
            foreach (var chunk in back.Chunk(MoveChunk))
            {
                var list = chunk.ToList();
                var present = (await db.MediaItemCategories.AsNoTracking().Where(s => s.CategoryId == secondaryId && list.Contains(s.MediaItemId)).Select(s => s.MediaItemId).ToListAsync(ct)).ToHashSet();
                var primaryThere = (await db.MediaItems.AsNoTracking().Where(m => list.Contains(m.Id) && m.CategoryId == secondaryId).Select(m => m.Id).ToListAsync(ct)).ToHashSet();
                foreach (long id in list.Where(id => !present.Contains(id) && !primaryThere.Contains(id)))
                    db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = id, CategoryId = secondaryId, AddedAt = now });
                await db.SaveChangesAsync(ct);
                db.ChangeTracker.Clear();
                touched.UnionWith(list);
            }
        }
        if (undo.FolderId is { } folderId && undo.FolderAdded.Count > 0) touched.UnionWith(await RemoveFromFolderAsync(db, folderId, await StationItemsAsync(db, stationId, undo.FolderAdded, ct), ct));
        if (undo.FromFolderId is { } fromId && undo.FolderRemoved.Count > 0) touched.UnionWith(await AddToFolderAsync(db, fromId, await StationItemsAsync(db, stationId, undo.FolderRemoved, ct), now, ct));
        // La nature remise (un jingle redevenu musique) n'admet peut-etre plus une categorie secondaire posee entre-temps : meme regle que le deplacement.
        int secondaryRemoved = await DropIncompatibleSecondaryAsync(db, restoredKind, ct);
        if (touched.Count > 0 || secondaryRemoved > 0) await SyncVersionStore.MarkChangedAsync(db, stationId, new[] { SyncDomains.Media }, ct);
        await tx.CommitAsync(ct);
        return new MediaMoveResultDto(true, touched.Count, 0, 0, SecondaryRemoved: secondaryRemoved);
    }

    // ------------------------------------------------------------------ categories secondaires (contrat 1.33, complement ADR-0006 du 2026-11-17)

    /// <summary>Tests : appele juste avant l'insertion des categories secondaires, dans la transaction (simule un ajout simultane du meme couple).</summary>
    internal Func<RadioDbContext, IReadOnlyList<long>, Task>? BeforeSecondaryInsertForTests { get; set; }

    /// <summary>
    /// Ajoute des elements a une categorie secondaire, ou les en retire (<see cref="MediaCategoryMembershipRequest.Remove"/>), sans les deplacer : leur
    /// categorie principale, leur nature et leurs fichiers ne bougent pas. Refus nommes, rien d'ecrit pour eux : la categorie est leur principale, leur nature
    /// ne va pas avec elle (<see cref="MediaCategoryRules.CanAlsoBelong"/>), ou ils n'ont pas de categorie principale (ajout seulement). Une seule transaction,
    /// une seule version de synchronisation. Les heures deja generees ne changent pas : seule la prochaine generation tire autrement.
    /// ArgumentException : demande vide ou trop grande, categorie inconnue de cette station.
    /// </summary>
    public async Task<MediaCategoryMembershipResultDto> SetSecondaryCategoryAsync(int stationId, MediaCategoryMembershipRequest r, CancellationToken ct = default)
    {
        var ids = (r.Ids ?? Array.Empty<long>()).Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucun élément choisi.");
        if (ids.Count > MediaCategoryRules.MaxItems) throw new ArgumentException($"{MediaCategoryRules.MaxItems} éléments au plus à la fois.");
        await using var sync = SyncBatch.Begin(_db);
        using var db = _db();
        var category = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == r.CategoryId && c.StationId == stationId, ct)
            ?? throw new ArgumentException($"Catégorie n° {r.CategoryId} inconnue pour cette station.");
        var items = new List<(long Id, int? CategoryId, ItemKind Kind, string Artist, string Title)>(ids.Count);
        foreach (var chunk in ids.Chunk(MoveChunk))
        {
            var list = chunk.ToList();
            items.AddRange((await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && list.Contains(m.Id))
                .Select(m => new { m.Id, m.CategoryId, m.Kind, m.Artist, m.Title }).ToListAsync(ct)).Select(m => (m.Id, m.CategoryId, m.Kind, m.Artist, m.Title)));
        }
        int ignored = ids.Count - items.Count;
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            db.ChangeTracker.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            var refused = new List<MediaCategoryRefusalDto>();
            var present = new HashSet<long>();
            foreach (var chunk in items.Select(i => i.Id).Chunk(MoveChunk))
            {
                var list = chunk.ToList();
                present.UnionWith(await db.MediaItemCategories.AsNoTracking().Where(s => s.CategoryId == category.Id && list.Contains(s.MediaItemId)).Select(s => s.MediaItemId).ToListAsync(ct));
            }
            var change = new List<long>();
            var existed = new HashSet<long>();
            int unchanged = 0;
            foreach (var i in items)
            {
                string label = MediaDeleteRules.Label(i.Artist, i.Title);
                if (i.CategoryId == category.Id) { refused.Add(new MediaCategoryRefusalDto(i.Id, label, r.Remove ? MediaCategoryRules.RefusedPrimary : MediaCategoryRules.RefusedAlreadyPrimary)); continue; }
                if (r.Remove) { if (present.Contains(i.Id)) change.Add(i.Id); else unchanged++; continue; }
                if (present.Contains(i.Id)) { unchanged++; continue; }
                if (i.CategoryId is null) { refused.Add(new MediaCategoryRefusalDto(i.Id, label, MediaCategoryRules.RefusedNoPrimary)); continue; }
                if (!MediaCategoryRules.CanAlsoBelong(i.Kind, category.Kind)) { refused.Add(new MediaCategoryRefusalDto(i.Id, label, MediaCategoryRules.RefusedKind)); continue; }
                change.Add(i.Id);
            }
            var now = DateTime.UtcNow;
            foreach (var chunk in change.Chunk(MoveChunk))
            {
                var list = chunk.ToList();
                if (r.Remove) await db.MediaItemCategories.Where(s => s.CategoryId == category.Id && list.Contains(s.MediaItemId)).ExecuteDeleteAsync(ct);
                else
                {
                    if (BeforeSecondaryInsertForTests is { } hook) await hook(db, list);
                    foreach (long id in list) db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = id, CategoryId = category.Id, AddedAt = now });
                    await tx.CreateSavepointAsync("secondaires", ct);
                    try { await db.SaveChangesAsync(ct); }
                    catch (DbUpdateException ex) when (DbErrors.IsRefusedWrite(ex))
                    {
                        // Un autre poste a ajoute le meme couple entre la lecture et l'ecriture : la ligne existe, c'est le resultat voulu. On reprend un par un,
                        // sans les lignes deja la (geste idempotent, jamais un 500).
                        // Retour avant ce lot : les lignes encore la sont celles de l'autre poste, pas des notres a moitie ecrites.
                        db.ChangeTracker.Clear();
                        await tx.RollbackToSavepointAsync("secondaires", ct);
                        var already = (await db.MediaItemCategories.AsNoTracking().Where(s => s.CategoryId == category.Id && list.Contains(s.MediaItemId)).Select(s => s.MediaItemId).ToListAsync(ct)).ToHashSet();
                        existed.UnionWith(already); // deja la : ni ajoutees par cette demande, ni a defaire par son annulation
                        foreach (long id in list.Where(id => !already.Contains(id)))
                        {
                            db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = id, CategoryId = category.Id, AddedAt = now });
                            try { await db.SaveChangesAsync(ct); }
                            catch (DbUpdateException again) when (DbErrors.IsRefusedWrite(again)) { existed.Add(id); }
                            db.ChangeTracker.Clear();
                        }
                    }
                    db.ChangeTracker.Clear();
                }
                await db.MediaItems.Where(m => list.Contains(m.Id)).ExecuteUpdateAsync(s => s.SetProperty(m => m.UpdatedAt, now), ct);
            }
            if (change.Count > 0) await SyncVersionStore.MarkChangedAsync(db, stationId, new[] { SyncDomains.Media }, ct);
            await tx.CommitAsync(ct);
            var mine = change.Where(id => !existed.Contains(id)).ToList();
            return new MediaCategoryMembershipResultDto(mine.Count, unchanged + (change.Count - mine.Count), ignored, refused, mine);
        });
    }

    /// <summary>
    /// Retire, pour ces elements, les categories secondaires que leur nature actuelle n'admet plus (<see cref="MediaCategoryRules.CanAlsoBelong"/>) : un titre
    /// devenu jingle ne reste pas dans une categorie de musique. A appeler une fois la nouvelle nature ecrite. Rend le nombre de lignes retirees.
    /// </summary>
    internal static async Task<int> DropIncompatibleSecondaryAsync(RadioDbContext db, IReadOnlyCollection<long> ids, CancellationToken ct)
    {
        int removed = 0;
        foreach (var chunk in ids.Distinct().Chunk(MoveChunk))
        {
            var list = chunk.ToList();
            var rows = await db.MediaItemCategories.AsNoTracking().Where(s => list.Contains(s.MediaItemId))
                .Select(s => new { s.MediaItemId, s.CategoryId, ItemKind = s.MediaItem!.Kind, CategoryKind = s.Category!.Kind }).ToListAsync(ct);
            foreach (var g in rows.Where(r => !MediaCategoryRules.CanAlsoBelong(r.ItemKind, r.CategoryKind)).GroupBy(r => r.CategoryId))
            {
                var bad = g.Select(r => r.MediaItemId).ToList();
                int category = g.Key;
                removed += await db.MediaItemCategories.Where(s => s.CategoryId == category && bad.Contains(s.MediaItemId)).ExecuteDeleteAsync(ct);
            }
        }
        return removed;
    }

    /// <summary>Meme regle sur une fiche chargee avec ses categories secondaires (fiche, ajout relie a une fiche existante) : rend les categories retirees.</summary>
    internal static async Task<List<int>> DropIncompatibleSecondary(RadioDbContext db, MediaItem m, CancellationToken ct)
    {
        if (m.SecondaryCategories.Count == 0) return new List<int>();
        var ids = m.SecondaryCategories.Select(s => s.CategoryId).ToList();
        var kinds = await db.Categories.AsNoTracking().Where(c => ids.Contains(c.Id)).ToDictionaryAsync(c => c.Id, c => c.Kind, ct);
        var bad = m.SecondaryCategories.Where(s => kinds.TryGetValue(s.CategoryId, out var k) && !MediaCategoryRules.CanAlsoBelong(m.Kind, k)).Select(s => s.CategoryId).ToList();
        m.SecondaryCategories.RemoveAll(s => bad.Contains(s.CategoryId));
        return bad;
    }

    private sealed record MoveItem(long Id, int? CategoryId, ItemKind Kind, bool IsLive);

    /// <summary>Ceux de ces identifiants qui appartiennent a la station.</summary>
    private static async Task<List<long>> StationItemsAsync(RadioDbContext db, int stationId, IReadOnlyCollection<long> ids, CancellationToken ct)
    {
        var result = new List<long>(ids.Count);
        foreach (var chunk in ids.Distinct().Chunk(MoveChunk))
        {
            var list = chunk.ToList();
            result.AddRange(await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && list.Contains(m.Id)).Select(m => m.Id).ToListAsync(ct));
        }
        return result;
    }

    /// <summary>Entree dans un dossier : ceux qui n'y sont pas deja (appartenance unique par dossier), a la suite. Rend ceux qui sont entres.</summary>
    private static async Task<List<long>> AddToFolderAsync(RadioDbContext db, int folderId, IReadOnlyCollection<long> ids, DateTime now, CancellationToken ct)
    {
        var present = new HashSet<long>();
        foreach (var chunk in ids.Chunk(MoveChunk))
        {
            var list = chunk.ToList();
            present.UnionWith(await db.VirtualFolderItems.AsNoTracking().Where(v => v.VirtualFolderId == folderId && list.Contains(v.MediaItemId)).Select(v => v.MediaItemId).ToListAsync(ct));
        }
        var added = ids.Where(id => !present.Contains(id)).ToList();
        if (added.Count == 0) return added;
        int next = (await db.VirtualFolderItems.AsNoTracking().Where(v => v.VirtualFolderId == folderId).MaxAsync(v => (int?)v.SortOrder, ct) ?? 0) + 1;
        foreach (long id in added) db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = folderId, MediaItemId = id, AddedAt = now, SortOrder = next++ });
        await db.SaveChangesAsync(ct);
        db.ChangeTracker.Clear();
        return added;
    }

    /// <summary>Sortie d'un dossier ; l'element reste en mediatheque. Rend ceux qui y etaient.</summary>
    private static async Task<List<long>> RemoveFromFolderAsync(RadioDbContext db, int folderId, IReadOnlyCollection<long> ids, CancellationToken ct)
    {
        var removed = new List<long>();
        foreach (var chunk in ids.Chunk(MoveChunk))
        {
            var list = chunk.ToList();
            removed.AddRange(await db.VirtualFolderItems.AsNoTracking().Where(v => v.VirtualFolderId == folderId && list.Contains(v.MediaItemId)).Select(v => v.MediaItemId).ToListAsync(ct));
            await db.VirtualFolderItems.Where(v => v.VirtualFolderId == folderId && list.Contains(v.MediaItemId)).ExecuteDeleteAsync(ct);
        }
        return removed;
    }

    /// <summary>
    /// La question a poser avant d'ecrire, ou null pour un geste courant (changer un titre de categorie ne demande rien, meme quand une horloge tire
    /// dans les deux). Deux raisons seulement : beaucoup d'elements (<see cref="MediaMoveRules.ConfirmThreshold"/>) quand la rotation est touchee, ou une
    /// source d'horloge ou de sequence qui n'aurait plus rien a tirer (les prochaines heures generees seraient en conflit).
    /// </summary>
    private static async Task<(string Question, string Detail)?> MoveConfirmationAsync(RadioDbContext db, int stationId, List<MoveItem> items, Category? category, VirtualFolder? folder, VirtualFolder? fromFolder, CancellationToken ct)
    {
        var usage = new List<(int? CategoryId, int? FolderId, string Owner)>();
        foreach (var clock in await db.Clocks.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == stationId).ToListAsync(ct))
        {
            usage.AddRange(clock.Slots.Where(s => s.Source.CategoryId is not null || s.Source.VirtualFolderId is not null).Select(s => (s.Source.CategoryId, s.Source.VirtualFolderId, "l'horloge " + clock.Code)));
            // Sources des cas des creneaux Condition (contrat 1.30 ; charges avec les creneaux) : une source videe laisserait le cas sans rien a tirer.
            usage.AddRange(clock.Slots.SelectMany(s => s.Branches).Where(b => b.Source.CategoryId is not null || b.Source.VirtualFolderId is not null)
                .Select(b => (b.Source.CategoryId, b.Source.VirtualFolderId, "l'horloge " + clock.Code)));
        }
        foreach (var sequence in await db.MusicTemplates.AsNoTracking().Include(t => t.Slots).Where(t => t.StationId == stationId).ToListAsync(ct))
            usage.AddRange(sequence.Slots.Where(s => s.Source.CategoryId is not null || s.Source.VirtualFolderId is not null).Select(s => (s.Source.CategoryId, s.Source.VirtualFolderId, "la séquence " + sequence.Code)));

        var problems = new List<string>();
        var users = new List<string>();
        var moving = items.Where(i => category is not null && i.CategoryId != category.Id).ToList();
        if (moving.Count > 0)
        {
            var categories = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).Select(c => new { c.Id, c.ParentId, c.Name }).ToListAsync(ct);
            var live = (await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && m.IsEnabled && !m.IsMissing && m.CategoryId != null)
                .GroupBy(m => m.CategoryId!.Value).Select(g => new { Id = g.Key, Count = g.Count() }).ToListAsync(ct)).ToDictionary(x => x.Id, x => x.Count);
            // Les titres en categorie secondaire tirables aussi : un deplacement ne vide pas une source qui en garde.
            foreach (var s in await db.MediaItemCategories.AsNoTracking().Where(s => s.MediaItem!.StationId == stationId && s.MediaItem.IsEnabled && !s.MediaItem.IsMissing)
                         .GroupBy(s => s.CategoryId).Select(g => new { Id = g.Key, Count = g.Count() }).ToListAsync(ct))
                live[s.Id] = live.GetValueOrDefault(s.Id) + s.Count;
            var after = new Dictionary<int, int>(live);
            foreach (var i in moving.Where(i => i.IsLive))
            {
                if (i.CategoryId is { } was) after[was] = after.GetValueOrDefault(was) - 1;
                after[category!.Id] = after.GetValueOrDefault(category.Id) + 1;
            }
            var links = categories.Select(c => (c.Id, c.ParentId)).ToList();
            int Subtree(Dictionary<int, int> counts, int root) => SelfAndDescendants(root, links).Sum(id => counts.GetValueOrDefault(id));
            foreach (var group in usage.Where(u => u.CategoryId is not null).GroupBy(u => u.CategoryId!.Value))
                if (Subtree(live, group.Key) > 0 && Subtree(after, group.Key) == 0)
                    problems.Add($"« {categories.FirstOrDefault(c => c.Id == group.Key)?.Name ?? "#" + group.Key} » n'aurait plus rien à tirer pour {Owners(group.Select(g => g.Owner))}");
            users.AddRange(usage.Where(u => u.CategoryId is { } id && (id == category!.Id || moving.Any(i => i.CategoryId == id))).Select(u => u.Owner));
        }
        if (fromFolder is not null)
        {
            var sources = usage.Where(u => u.FolderId == fromFolder.Id).Select(u => u.Owner).ToList();
            if (sources.Count > 0)
            {
                var ids = items.Select(i => i.Id).ToHashSet();
                var members = await db.VirtualFolderItems.AsNoTracking().Where(v => v.VirtualFolderId == fromFolder.Id && v.MediaItem!.IsEnabled && !v.MediaItem.IsMissing).Select(v => v.MediaItemId).ToListAsync(ct);
                if (members.Count > 0 && members.All(ids.Contains)) problems.Add($"le dossier « {fromFolder.Name} » n'aurait plus rien à tirer pour {Owners(sources)}");
                users.AddRange(sources);
            }
        }
        if (folder is not null) users.AddRange(usage.Where(u => u.FolderId == folder.Id).Select(u => u.Owner));

        bool many = items.Count >= MediaMoveRules.ConfirmThreshold && (moving.Count > 0 || users.Count > 0);
        if (!many && problems.Count == 0) return null;

        string destination = category is not null ? $"vers « {category.Name} »" : folder is not null ? $"vers le dossier « {folder.Name} »" : $"hors du dossier « {fromFolder!.Name} »";
        string what = items.Count == 1 ? "cet élément" : $"ces {items.Count} éléments";
        var detail = new List<string>();
        if (problems.Count > 0) detail.Add(string.Join(" ; ", problems) + " : les prochaines heures générées y seraient en conflit.");
        else if (users.Count > 0) detail.Add($"Ces classements servent à {Owners(users)}.");
        detail.Add("Les fichiers ne bougent pas sur le disque ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.");
        return ($"Déplacer {what} {destination} ?", string.Join(" ", detail));
    }

    /// <summary>« l'horloge MATIN », « l'horloge MATIN, la séquence STD et 2 autres ».</summary>
    private static string Owners(IEnumerable<string> owners)
    {
        var list = owners.Distinct().OrderBy(o => o, StringComparer.Ordinal).ToList();
        string head = string.Join(", ", list.Take(3));
        return list.Count > 3 ? $"{head} et {list.Count - 3} autre{(list.Count > 4 ? "s" : "")}" : head;
    }

    private static string? Clean(string? s) => string.IsNullOrWhiteSpace(s) ? null : s.Trim();
}
