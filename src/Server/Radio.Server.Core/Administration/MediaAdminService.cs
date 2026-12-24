using System.Text.RegularExpressions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Administration;

/// <summary>Une categorie de la mediatheque d'une station, avec le nombre d'elements presents qui la portent.</summary>
public sealed record CategoryInfo(int Id, string Code, string Name, ItemKind Kind, string? Color, int? ParentId, int ItemCount);

/// <summary>Une racine de scan d'une station : dossier, recursivite, nature et categorie par defaut des nouveaux fichiers, dernier scan.</summary>
public sealed record ScanRootInfo(int Id, string Path, bool Recursive, bool IsEnabled, ItemKind DefaultKind, int? DefaultCategoryId, string? DefaultCategoryCode, DateTime? LastScanAtUtc);

/// <summary>Un passage du scanner (table ScanRuns) : racine, debut, fin, compteurs.</summary>
public sealed record ScanRunInfo(long Id, int? ScanRootId, DateTime StartedAtUtc, DateTime? FinishedAtUtc, int FilesSeen, int Added, int Updated, int Missing, int Duplicates, int Errors, string? Notes);

/// <summary>
/// Categories et racines de scan d'une station, partage par la ligne de commande (<c>category add</c>, <c>root add</c>, <c>scan</c>) et
/// l'administration web (ADR-0044). L'administration web borne les racines a la mediatheque montee (<c>RADIO_MEDIA_ROOT</c>) et exige un
/// dossier existant ; la ligne de commande, lancee par l'exploitant sur la machine, garde sa liberte d'origine.
/// Erreurs : ArgumentException (saisie invalide), InvalidOperationException (doublon, element inconnu).
/// </summary>
public sealed class MediaAdminService
{
    public const int MaxCategoryCodeLength = 32;
    public const int MaxCategoryNameLength = 128;
    private static readonly Regex ColorPattern = new("^#[0-9A-Fa-f]{6}$", RegexOptions.CultureInvariant);
    private readonly Func<RadioDbContext> _db;

    public MediaAdminService(Func<RadioDbContext> db) => _db = db;

    // ------------------------------------------------------------------ categories

    public async Task<List<CategoryInfo>> CategoriesAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).OrderBy(c => c.SortOrder).ThenBy(c => c.Code).ToListAsync(ct);
        var counts = await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && !m.IsMissing && m.CategoryId != null)
            .GroupBy(m => m.CategoryId).Select(g => new { g.Key, Count = g.Count() }).ToListAsync(ct);
        return cats.Select(c => new CategoryInfo(c.Id, c.Code, c.Name, c.Kind, c.Color, c.ParentId, counts.FirstOrDefault(x => x.Key == c.Id)?.Count ?? 0)).ToList();
    }

    public async Task<CategoryInfo> CreateCategoryAsync(int stationId, string code, string? name, ItemKind kind, string? color, CancellationToken ct = default)
    {
        code = (code ?? "").Trim();
        if (code.Length == 0) throw new ArgumentException("Code de catégorie obligatoire.");
        if (code.Length > MaxCategoryCodeLength) throw new ArgumentException($"Code de catégorie : {MaxCategoryCodeLength} caractères au plus.");
        string cleanName = CleanCategoryName(name, code);
        string? cleanColor = CleanColor(color);
        if (!Enum.IsDefined(kind)) throw new ArgumentException("Nature inconnue.");
        using var db = _db();
        var codes = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).Select(c => c.Code).ToListAsync(ct);
        if (codes.Any(c => c.Equals(code, StringComparison.OrdinalIgnoreCase))) throw new InvalidOperationException($"La catégorie {code} existe déjà pour cette station.");
        var row = new Category { StationId = stationId, Code = code, Name = cleanName, Kind = kind, Color = cleanColor };
        db.Categories.Add(row);
        await db.SaveChangesAsync(ct);
        return new CategoryInfo(row.Id, row.Code, row.Name, row.Kind, row.Color, row.ParentId, 0);
    }

    /// <summary>Nom, nature et couleur d'une categorie ; le code ne change pas (il est repris par les regles, les bouche-trous, la migration).</summary>
    public async Task<CategoryInfo> UpdateCategoryAsync(int stationId, int id, string? name, ItemKind kind, string? color, CancellationToken ct = default)
    {
        if (!Enum.IsDefined(kind)) throw new ArgumentException("Nature inconnue.");
        using var db = _db();
        var row = await db.Categories.FirstOrDefaultAsync(c => c.Id == id && c.StationId == stationId, ct) ?? throw new InvalidOperationException("Catégorie introuvable : actualisez la page.");
        row.Name = CleanCategoryName(name, row.Code);
        row.Kind = kind;
        row.Color = CleanColor(color);
        await db.SaveChangesAsync(ct);
        int count = await db.MediaItems.CountAsync(m => m.StationId == stationId && !m.IsMissing && m.CategoryId == id, ct);
        return new CategoryInfo(row.Id, row.Code, row.Name, row.Kind, row.Color, row.ParentId, count);
    }

    /// <summary>
    /// Supprime une categorie qui ne sert plus : refusee (InvalidOperationException, avec ce qu'il faut
    /// faire d'abord) si elle porte encore des elements, des sous-categories, si un creneau d'horloge ou de sequence y tire, ou si une racine
    /// de scan la donne par defaut. Ses surcharges de regles partent avec elle. Faux si elle est inconnue.
    /// </summary>
    public async Task<bool> DeleteCategoryAsync(int stationId, int id, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.Categories.FirstOrDefaultAsync(c => c.Id == id && c.StationId == stationId, ct);
        if (row is null) return false;
        var blockers = await DeleteBlockersAsync(db, stationId, new[] { row }, ct);
        if (blockers.TryGetValue(row.Id, out var reasons)) throw new InvalidOperationException(reasons[0]);
        db.Categories.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    /// <summary>
    /// Pour chaque categorie de la station qui ne peut pas etre supprimee aujourd'hui, ce qui l'en empeche, dans l'ordre ou
    /// <see cref="DeleteCategoryAsync"/> le verifie (memes phrases) ; une categorie absente du dictionnaire peut partir. L'administration web
    /// s'en sert pour griser le bouton « Supprimer » et dire pourquoi. Les elements comptes ici incluent ceux dont le fichier manque
    /// (<see cref="CategoryInfo.ItemCount"/> ne compte que les presents). Sept requetes (categories secondaires comprises), quel que soit le nombre de categories.
    /// </summary>
    public async Task<Dictionary<int, List<string>>> CategoryDeleteBlockersAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).ToListAsync(ct);
        return await DeleteBlockersAsync(db, stationId, cats, ct);
    }

    private static async Task<Dictionary<int, List<string>>> DeleteBlockersAsync(RadioDbContext db, int stationId, IReadOnlyCollection<Category> cats, CancellationToken ct)
    {
        var items = await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && m.CategoryId != null)
            .GroupBy(m => m.CategoryId!.Value).Select(g => new { Id = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Id, x => x.Count, ct);
        // Categories secondaires : une categorie qui en porte ne part pas, ses titres seraient retires de sa rotation sans le dire.
        var secondary = await db.MediaItemCategories.AsNoTracking().Where(s => s.Category!.StationId == stationId)
            .GroupBy(s => s.CategoryId).Select(g => new { Id = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Id, x => x.Count, ct);
        var parents = (await db.Categories.AsNoTracking().Where(c => c.StationId == stationId && c.ParentId != null).Select(c => c.ParentId!.Value).Distinct().ToListAsync(ct)).ToHashSet();
        var clocks = await (from s in db.ClockSlots.AsNoTracking()
                            join c in db.Clocks.AsNoTracking() on s.ClockId equals c.Id
                            where c.StationId == stationId && s.Source.CategoryId != null
                            select new { c.Code, CategoryId = s.Source.CategoryId!.Value }).Distinct().ToListAsync(ct);
        // Source d'un cas d'un creneau Condition (contrat 1.30) : la categorie sert dans l'horloge au meme titre.
        clocks.AddRange(await (from b in db.ClockSlotBranches.AsNoTracking()
                               join s in db.ClockSlots.AsNoTracking() on b.ClockSlotId equals s.Id
                               join c in db.Clocks.AsNoTracking() on s.ClockId equals c.Id
                               where c.StationId == stationId && b.Source.CategoryId != null
                               select new { c.Code, CategoryId = b.Source.CategoryId!.Value }).Distinct().ToListAsync(ct));
        var sequences = await (from s in db.MusicTemplateSlots.AsNoTracking()
                               join t in db.MusicTemplates.AsNoTracking() on s.MusicTemplateId equals t.Id
                               where t.StationId == stationId && s.Source.CategoryId != null
                               select new { t.Code, CategoryId = s.Source.CategoryId!.Value }).Distinct().ToListAsync(ct);
        var rootDefaults = (await db.ScanRoots.AsNoTracking().Where(r => r.StationId == stationId && r.DefaultCategoryId != null).Select(r => r.DefaultCategoryId!.Value).ToListAsync(ct)).ToHashSet();

        var result = new Dictionary<int, List<string>>();
        foreach (var row in cats)
        {
            var reasons = new List<string>();
            if (items.TryGetValue(row.Id, out int n) && n > 0) reasons.Add($"La catégorie {row.Code} porte encore {n} élément(s) : déplacez-les ou supprimez-les d'abord.");
            if (secondary.TryGetValue(row.Id, out int s2) && s2 > 0) reasons.Add($"La catégorie {row.Code} porte encore {s2} élément(s) en catégorie secondaire : retirez-les d'abord de cette catégorie.");
            if (parents.Contains(row.Id)) reasons.Add($"La catégorie {row.Code} a des sous-catégories : supprimez-les d'abord.");
            var inClocks = clocks.Where(u => u.CategoryId == row.Id).Select(u => u.Code).Distinct().Order(StringComparer.OrdinalIgnoreCase).ToList();
            if (inClocks.Count > 0) reasons.Add($"La catégorie {row.Code} sert dans les horloges {string.Join(", ", inClocks)} : changez ces créneaux d'abord.");
            var inSequences = sequences.Where(u => u.CategoryId == row.Id).Select(u => u.Code).Distinct().Order(StringComparer.OrdinalIgnoreCase).ToList();
            if (inSequences.Count > 0) reasons.Add($"La catégorie {row.Code} sert dans les séquences {string.Join(", ", inSequences)} : changez ces créneaux d'abord.");
            if (rootDefaults.Contains(row.Id)) reasons.Add($"La catégorie {row.Code} est la catégorie par défaut d'une racine de scan : changez la racine d'abord.");
            if (reasons.Count > 0) result[row.Id] = reasons;
        }
        return result;
    }

    private static string CleanCategoryName(string? name, string code)
    {
        string n = string.IsNullOrWhiteSpace(name) ? code : name.Trim();
        if (n.Length > MaxCategoryNameLength) throw new ArgumentException($"Nom de catégorie : {MaxCategoryNameLength} caractères au plus.");
        return n;
    }

    private static string? CleanColor(string? color)
    {
        if (string.IsNullOrWhiteSpace(color)) return null;
        string c = color.Trim();
        if (!ColorPattern.IsMatch(c)) throw new ArgumentException("Couleur : format #RRGGBB attendu (ex. #6C9CFF).");
        return c.ToUpperInvariant();
    }

    // ------------------------------------------------------------------ dossiers virtuels (contrat 1.19)

    public const int MaxFolderNameLength = 128;

    /// <summary>
    /// Refus ecrit d'une ecriture de dossier que la base a rejetee (index unique (station, chemin) selon la collation de la base, qui peut confondre
    /// « Ete » et « Été » ; parent supprime entre-temps) : un 409 avec sa phrase et son audit, pas un 500 sans corps.
    /// </summary>
    public const string FolderWriteRefused = "La base a refusé ce dossier : un dossier de même nom (accents ou casse près) existe déjà à cet endroit, ou le dossier parent vient d'être supprimé. Relisez l'arbre.";

    /// <summary>
    /// Prend le verrou d'ecriture des dossiers de la station pour la transaction en cours : sous MariaDB, verrou des lignes de ses dossiers
    /// (UPDATE sans effet) ; sous SQLite, verrou d'ecriture de la base. Deux deplacements ou creations concurrents s'executent l'un apres l'autre,
    /// et le second relit ce que le premier a ecrit (deux deplacements croises A→B et B→A faisaient une boucle de parents).
    /// </summary>
    private static Task LockFoldersAsync(RadioDbContext db, int stationId, CancellationToken ct)
        => db.VirtualFolders.Where(f => f.StationId == stationId).ExecuteUpdateAsync(u => u.SetProperty(f => f.SortOrder, f => f.SortOrder), ct);

    /// <summary>Cree un dossier virtuel : a la racine, ou sous un dossier de la station. Le nom ne porte pas de « / » (le chemin materialise les niveaux).</summary>
    public async Task<VirtualFolderDto> CreateFolderAsync(int stationId, string? name, int? parentId = null, CancellationToken ct = default)
    {
        string clean = (name ?? "").Trim();
        if (clean.Length == 0) throw new ArgumentException("Nom du dossier obligatoire.");
        if (clean.Length > MaxFolderNameLength) throw new ArgumentException($"Nom du dossier : {MaxFolderNameLength} caractères au plus.");
        if (clean.Contains('/')) throw new ArgumentException("Le nom d'un dossier ne contient pas de « / ».");
        using var db = _db();
        try
        {
            return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
            {
                db.ChangeTracker.Clear();
                await using var tx = await db.Database.BeginTransactionAsync(ct);
                await LockFoldersAsync(db, stationId, ct);
                string parentPath = "";
                if (parentId is { } p)
                {
                    var parent = await db.VirtualFolders.AsNoTracking().FirstOrDefaultAsync(f => f.Id == p && f.StationId == stationId, ct) ?? throw new ArgumentException($"Dossier n° {p} inconnu pour cette station.");
                    parentPath = parent.Path.TrimEnd('/');
                }
                string path = parentPath + "/" + clean;
                var paths = await db.VirtualFolders.AsNoTracking().Where(f => f.StationId == stationId).Select(f => f.Path).ToListAsync(ct);
                if (paths.Any(x => x.Equals(path, StringComparison.OrdinalIgnoreCase))) throw new InvalidOperationException($"Le dossier « {clean} » existe déjà.");
                var row = new VirtualFolder { StationId = stationId, ParentId = parentId, Name = clean, Path = path };
                db.VirtualFolders.Add(row);
                await db.SaveChangesAsync(ct);
                await tx.CommitAsync(ct);
                return new VirtualFolderDto(row.Id, stationId, row.ParentId, row.Name, row.Path);
            });
        }
        catch (DbUpdateException ex) { throw new InvalidOperationException(FolderWriteRefused, ex); }
    }

    /// <summary>
    /// Deplace un dossier virtuel sous <paramref name="parentId"/> (null : a la racine), avec ses sous-dossiers et ses elements (contrat 1.36).
    /// Tout se fait dans une transaction qui tient le verrou des dossiers de la station (<see cref="LockFoldersAsync"/>) : lecture, controles, ecriture.
    /// Le sous-arbre se parcourt par ParentId, et les chemins de tout le sous-arbre sont recalcules depuis lui (un chemin perime est repare).
    /// Refus : parent inconnu ou d'une autre station (ArgumentException) ; dans lui-meme ou un de ses sous-dossiers, nom deja pris dans le dossier
    /// d'arrivee, ecriture refusee par la base (InvalidOperationException). Null si le dossier est inconnu. Deja a cette place : rendu tel quel.
    /// Sans <paramref name="confirmed"/>, rend la question a poser quand le deplacement change ce que tire une horloge ou une sequence (Applied faux).
    /// </summary>
    public async Task<VirtualFolderMoveResultDto?> MoveFolderAsync(int stationId, int id, int? parentId, bool confirmed = false, CancellationToken ct = default)
    {
        using var db = _db();
        try
        {
            return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
            {
                db.ChangeTracker.Clear();
                await using var tx = await db.Database.BeginTransactionAsync(ct);
                await LockFoldersAsync(db, stationId, ct);
                var folders = await db.VirtualFolders.Where(f => f.StationId == stationId).ToListAsync(ct);
                var byId = folders.ToDictionary(f => f.Id);
                if (!byId.TryGetValue(id, out var row)) return null;
                VirtualFolder? parent = null;
                if (parentId is { } p && !byId.TryGetValue(p, out parent)) throw new ArgumentException($"Dossier n° {p} inconnu pour cette station.");
                if (VirtualFolderMoveRules.IsInsideItself(id, parentId, f => byId.GetValueOrDefault(f)?.ParentId)) throw new InvalidOperationException(VirtualFolderMoveRules.IntoItself(row.Name));
                if (row.ParentId == parentId) return new VirtualFolderMoveResultDto(true, Dto(row));

                // Sous-arbre par ParentId (une boucle deja en base ne fait pas tourner en rond) : le dossier d'abord, puis ses descendants par niveau.
                var children = folders.Where(f => f.ParentId is not null).ToLookup(f => f.ParentId!.Value);
                var subtree = new List<VirtualFolder> { row };
                var seen = new HashSet<int> { row.Id };
                for (int i = 0; i < subtree.Count; i++)
                    foreach (var c in children[subtree[i].Id]) if (seen.Add(c.Id)) subtree.Add(c);

                string newPath = (parent?.Path.TrimEnd('/') ?? "") + "/" + row.Name;
                if (folders.Any(f => !seen.Contains(f.Id) && f.Path.Equals(newPath, StringComparison.OrdinalIgnoreCase)))
                    throw new InvalidOperationException($"Le dossier « {row.Name} » existe déjà dans {(parent is null ? "la racine des dossiers" : $"« {parent.Name} »")}.");

                if (!confirmed && await FolderMoveQuestionAsync(db, stationId, row, parent, subtree, byId, ct) is { } question)
                    return new VirtualFolderMoveResultDto(false, null, question.Question, question.Detail);

                var newPaths = new Dictionary<int, string> { [row.Id] = newPath };
                foreach (var f in subtree.Skip(1)) newPaths[f.Id] = newPaths[f.ParentId!.Value] + "/" + f.Name;
                foreach (var f in subtree)
                {
                    if (newPaths[f.Id].Length > 512) throw new ArgumentException($"Chemin trop long après le déplacement : « {newPaths[f.Id]} ».");
                    f.Path = newPaths[f.Id];
                }
                row.ParentId = parentId;
                await db.SaveChangesAsync(ct);
                await tx.CommitAsync(ct);
                return new VirtualFolderMoveResultDto(true, Dto(row));
            });
        }
        catch (DbUpdateException ex) { throw new InvalidOperationException(FolderWriteRefused, ex); }

        static VirtualFolderDto Dto(VirtualFolder f) => new(f.Id, f.StationId, f.ParentId, f.Name, f.Path);
    }

    /// <summary>
    /// Question a poser avant de deplacer un dossier qui contient des elements : une horloge ou une sequence qui tire dans un de ses anciens ou de ses
    /// nouveaux dossiers ancetres (une source de dossier prend son sous-arbre) tirera dans un autre ensemble ; null s'il n'y en a pas. Les sources qui
    /// tirent dans le dossier deplace ou un de ses sous-dossiers ne changent pas. Meme forme que la confirmation d'un rangement d'elements.
    /// </summary>
    private static async Task<(string Question, string Detail)?> FolderMoveQuestionAsync(RadioDbContext db, int stationId, VirtualFolder row, VirtualFolder? parent,
        List<VirtualFolder> subtree, Dictionary<int, VirtualFolder> byId, CancellationToken ct)
    {
        IEnumerable<VirtualFolder> Ancestors(int? start)
        {
            var seen = new HashSet<int>();
            for (int? p = start; p is { } id && seen.Add(id) && byId.TryGetValue(id, out var f); p = f.ParentId) yield return f;
        }
        var oldAncestors = Ancestors(row.ParentId).ToList();
        var newAncestors = Ancestors(parent?.Id).ToList();
        // Un ancetre commun (deplacement entre deux freres, sous leur parent) garde tout son sous-arbre : il ne change pas.
        var affected = oldAncestors.Select(f => f.Id).ToHashSet();
        affected.SymmetricExceptWith(newAncestors.Select(f => f.Id));
        if (affected.Count == 0) return null;
        var ids = subtree.Select(f => f.Id).ToList();
        int members = await db.VirtualFolderItems.AsNoTracking().Where(v => ids.Contains(v.VirtualFolderId) && v.MediaItem!.IsEnabled && !v.MediaItem.IsMissing)
            .Select(v => v.MediaItemId).Distinct().CountAsync(ct);
        if (members == 0) return null;

        var owners = new List<string>();
        foreach (var clock in await db.Clocks.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == stationId).ToListAsync(ct))
            if (clock.Slots.Any(s => s.Source.VirtualFolderId is { } f && affected.Contains(f) || s.Branches.Any(b => b.Source.VirtualFolderId is { } g && affected.Contains(g))))
                owners.Add("l'horloge " + clock.Code);
        foreach (var sequence in await db.MusicTemplates.AsNoTracking().Include(t => t.Slots).Where(t => t.StationId == stationId).ToListAsync(ct))
            if (sequence.Slots.Any(s => s.Source.VirtualFolderId is { } f && affected.Contains(f))) owners.Add("la séquence " + sequence.Code);
        if (owners.Count == 0) return null;

        var list = owners.Distinct().OrderBy(o => o, StringComparer.Ordinal).ToList();
        string who = list.Count > 3 ? $"{string.Join(", ", list.Take(3))} et {list.Count - 3} autre{(list.Count > 4 ? "s" : "")}" : string.Join(", ", list);
        string what = members == 1 ? "son élément" : $"ses {members} éléments";
        string from = oldAncestors.Count > 0 ? $"quitte{(members == 1 ? "" : "nt")} « {oldAncestors[0].Name} »" : "";
        string to = newAncestors.Count > 0 ? $"entre{(members == 1 ? "" : "nt")} dans « {newAncestors[0].Name} »" : "";
        string move = string.Join(" et ", new[] { from, to }.Where(x => x.Length > 0));
        return ($"Déplacer le dossier « {row.Name} » {(parent is null ? "à la racine des dossiers" : $"dans « {parent.Name} »")} ?",
            $"Ce que tire {who} change : {what} {move} (un dossier tiré compte ses sous-dossiers). Les fichiers ne bougent pas ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.");
    }

    /// <summary>
    /// Supprime un dossier virtuel : ses elements restent en mediatheque, seule l'appartenance part. Refuse (InvalidOperationException, avec ce qu'il faut
    /// faire d'abord) s'il a des sous-dossiers ou si un creneau d'horloge ou de sequence y tire. Faux s'il est inconnu.
    /// </summary>
    public async Task<bool> DeleteFolderAsync(int stationId, int id, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.VirtualFolders.FirstOrDefaultAsync(f => f.Id == id && f.StationId == stationId, ct);
        if (row is null) return false;
        if (await db.VirtualFolders.AnyAsync(f => f.StationId == stationId && f.ParentId == id, ct)) throw new InvalidOperationException($"Le dossier « {row.Name} » a des sous-dossiers : supprimez-les d'abord.");
        // Creneaux qui y tirent, et cas des creneaux Condition qui y tirent (contrat 1.30).
        var clocks = await db.Clocks.AsNoTracking().Where(c => c.StationId == stationId && c.Slots.Any(s => s.Source.VirtualFolderId == id || s.Branches.Any(b => b.Source.VirtualFolderId == id)))
            .Select(c => c.Code).ToListAsync(ct);
        if (clocks.Count > 0) throw new InvalidOperationException($"Le dossier « {row.Name} » sert dans les horloges {string.Join(", ", clocks)} : changez ces créneaux d'abord.");
        var sequences = await db.MusicTemplates.AsNoTracking().Where(t => t.StationId == stationId && t.Slots.Any(s => s.Source.VirtualFolderId == id)).Select(t => t.Code).ToListAsync(ct);
        if (sequences.Count > 0) throw new InvalidOperationException($"Le dossier « {row.Name} » sert dans les séquences {string.Join(", ", sequences)} : changez ces créneaux d'abord.");
        db.VirtualFolders.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    // ------------------------------------------------------------------ racines de scan

    public async Task<List<ScanRootInfo>> RootsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var roots = await db.ScanRoots.AsNoTracking().Where(r => r.StationId == stationId).OrderBy(r => r.Path).ToListAsync(ct);
        var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).Select(c => new { c.Id, c.Code }).ToListAsync(ct);
        return roots.Select(r => new ScanRootInfo(r.Id, r.Path, r.Recursive, r.IsEnabled, r.DefaultKind, r.DefaultCategoryId,
            cats.FirstOrDefault(c => c.Id == r.DefaultCategoryId)?.Code, r.LastScanAt)).ToList();
    }

    /// <summary>Racines actives d'une station, telles que le scanner les attend (scan complet).</summary>
    public async Task<List<ScanRoot>> EnabledRootsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.ScanRoots.AsNoTracking().Where(r => r.StationId == stationId && r.IsEnabled).OrderBy(r => r.Id).ToListAsync(ct);
    }

    /// <summary>
    /// Ajoute une racine. <paramref name="mediaRoot"/> non null (administration web) : le dossier doit etre sous ce point de montage
    /// (un chemin relatif s'y rattache) et exister ; null (ligne de commande) : chemin rendu absolu, sans autre condition.
    /// <paramref name="categoryCode"/> : categorie par defaut des nouveaux fichiers (code, casse ignoree), facultative.
    /// </summary>
    public async Task<ScanRootInfo> AddRootAsync(int stationId, string path, bool recursive, ItemKind kind, string? categoryCode, string? mediaRoot = null, CancellationToken ct = default)
    {
        if (!Enum.IsDefined(kind)) throw new ArgumentException("Nature inconnue.");
        string full = ResolveRootPath(path, mediaRoot);
        if (mediaRoot is not null && !Directory.Exists(full)) throw new ArgumentException($"Dossier introuvable sur le serveur : {full}");
        using var db = _db();
        int? catId = null;
        string? catCode = null;
        if (!string.IsNullOrWhiteSpace(categoryCode))
        {
            var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).ToListAsync(ct);
            var cat = cats.FirstOrDefault(c => c.Code == categoryCode.Trim()) ?? cats.FirstOrDefault(c => c.Code.Equals(categoryCode.Trim(), StringComparison.OrdinalIgnoreCase))
                ?? throw new ArgumentException($"Catégorie inconnue : {categoryCode}");
            catId = cat.Id;
            catCode = cat.Code;
        }
        var paths = await db.ScanRoots.AsNoTracking().Where(r => r.StationId == stationId).Select(r => r.Path).ToListAsync(ct);
        if (paths.Any(p => string.Equals(p, full, PathComparison))) throw new InvalidOperationException($"La racine {full} est déjà déclarée pour cette station.");
        if (await IsolationErrorAsync(db, stationId, full, ct) is { } isolation) throw new InvalidOperationException(isolation);
        var root = new ScanRoot { StationId = stationId, Path = full, Recursive = recursive, DefaultKind = kind, DefaultCategoryId = catId };
        db.ScanRoots.Add(root);
        await db.SaveChangesAsync(ct);
        return new ScanRootInfo(root.Id, root.Path, root.Recursive, root.IsEnabled, root.DefaultKind, root.DefaultCategoryId, catCode, root.LastScanAt);
    }

    /// <summary>
    /// Isolation des stations (ADR-0049) : une racine ne peut pas etre celle d'une autre station, ni couvrir des fichiers deja indexes par une
    /// autre station (elle les indexerait une seconde fois, et le scan de l'autre station les sauterait). Une racine rangee sous celle d'une
    /// autre station reste permise tant qu'elle ne contient aucun de ses fichiers (dossier par station sous la mediatheque partagee) : le scan de
    /// l'autre station saute alors ce dossier. Null si la racine convient, sinon le message du refus.
    /// </summary>
    private static async Task<string?> IsolationErrorAsync(RadioDbContext db, int stationId, string full, CancellationToken ct)
    {
        var others = await db.ScanRoots.AsNoTracking().Where(r => r.StationId != stationId).Select(r => new { r.Path, r.StationId }).ToListAsync(ct);
        if (others.FirstOrDefault(o => string.Equals(Path.TrimEndingDirectorySeparator(o.Path), full, PathComparison)) is { } same)
            return $"La racine {full} est déjà celle d'une autre station ({await CodeOfAsync(db, same.StationId, ct)}) : chaque station a ses propres dossiers.";
        string prefix = full.EndsWith(Path.DirectorySeparatorChar) ? full : full + Path.DirectorySeparatorChar;
        var foreign = await db.MediaItems.AsNoTracking().Where(m => m.StationId != stationId && m.FilePath.StartsWith(prefix)).Select(m => new { m.StationId, m.FilePath }).FirstOrDefaultAsync(ct);
        // StartsWith peut ignorer la casse (SQLite) : comparaison exacte refaite ici.
        if (foreign is not null && foreign.FilePath.StartsWith(prefix, PathComparison))
            return $"Le dossier {full} contient déjà des fichiers de la station {await CodeOfAsync(db, foreign.StationId, ct)} : choisissez un dossier propre à cette station.";
        return null;
    }

    private static async Task<string> CodeOfAsync(RadioDbContext db, int stationId, CancellationToken ct)
        => await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.Code).FirstOrDefaultAsync(ct) ?? "#" + stationId;

    /// <summary>
    /// Dossier de mediatheque propre a une station (ADR-0049) : <c>&lt;mediatheque&gt;/&lt;CODE&gt;</c>, sous la mediatheque montee
    /// (<c>RADIO_MEDIA_ROOT</c>, ex. /srv/audio/AUTRE).
    /// </summary>
    public static string StationMediaDirectory(string mediaRoot, string stationCode)
        => Path.Combine(Path.TrimEndingDirectorySeparator(Path.GetFullPath(mediaRoot)), stationCode);

    /// <summary>
    /// Racine par defaut d'une station hebergee (ADR-0049) : une station qui n'a encore aucune racine recoit
    /// <see cref="StationMediaDirectory"/> (dossier cree s'il manque, musique, recursive). Une station qui a deja une racine (station deja
    /// installee, /srv/audio) n'est jamais touchee : ses chemins ne bougent pas. Rend la racine creee, ou null avec la raison quand rien n'est
    /// fait (deja des racines, dossier occupe par une autre station, dossier impossible a creer).
    /// </summary>
    public async Task<(ScanRootInfo? Root, string? Reason)> EnsureStationRootAsync(int stationId, string stationCode, string mediaRoot, CancellationToken ct = default)
    {
        using (var db = _db())
            if (await db.ScanRoots.AsNoTracking().AnyAsync(r => r.StationId == stationId, ct)) return (null, "la station a déjà ses racines de scan");
        string dir = StationMediaDirectory(mediaRoot, stationCode);
        using (var db = _db())
            if (await IsolationErrorAsync(db, stationId, dir, ct) is { } isolation) return (null, isolation);
        try { Directory.CreateDirectory(dir); }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { return (null, $"dossier {dir} impossible à créer : {ex.Message}"); }
        return (await AddRootAsync(stationId, dir, recursive: true, ItemKind.Music, categoryCode: null, mediaRoot, ct), null);
    }

    /// <summary>Active ou desactive une racine (une racine desactivee n'est plus parcourue par un scan complet ni proposee a l'ajout depuis un poste).</summary>
    public async Task<bool> SetRootEnabledAsync(int stationId, int id, bool enabled, CancellationToken ct = default)
    {
        using var db = _db();
        var root = await db.ScanRoots.FirstOrDefaultAsync(r => r.Id == id && r.StationId == stationId, ct);
        if (root is null) return false;
        root.IsEnabled = enabled;
        await db.SaveChangesAsync(ct);
        return true;
    }

    /// <summary>Retire une racine de la liste (les elements deja scannes restent en mediatheque) ; null si inconnue.</summary>
    public async Task<ScanRootInfo?> RemoveRootAsync(int stationId, int id, CancellationToken ct = default)
    {
        using var db = _db();
        var root = await db.ScanRoots.FirstOrDefaultAsync(r => r.Id == id && r.StationId == stationId, ct);
        if (root is null) return null;
        db.ScanRoots.Remove(root);
        await db.SaveChangesAsync(ct);
        return new ScanRootInfo(root.Id, root.Path, root.Recursive, root.IsEnabled, root.DefaultKind, root.DefaultCategoryId, null, root.LastScanAt);
    }

    public async Task<List<ScanRunInfo>> RecentScansAsync(int stationId, int take = 10, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.ScanRuns.AsNoTracking().Where(r => r.StationId == stationId).OrderByDescending(r => r.Id).Take(Math.Clamp(take, 1, 100))
            .Select(r => new ScanRunInfo(r.Id, r.ScanRootId, r.StartedAt, r.FinishedAt, r.FilesSeen, r.Added, r.Updated, r.Missing, r.Duplicates, r.Errors, r.Notes)).ToListAsync(ct);
    }

    /// <summary>
    /// Chemin absolu d'une racine. Avec <paramref name="mediaRoot"/> : un chemin relatif s'y rattache et le resultat doit rester dessous
    /// (« .. » qui en sort refuse). Leve ArgumentException avec un message lisible.
    /// </summary>
    public static string ResolveRootPath(string path, string? mediaRoot)
    {
        if (string.IsNullOrWhiteSpace(path)) throw new ArgumentException("Chemin de la racine obligatoire.");
        string raw = path.Trim();
        if (mediaRoot is null) return Path.GetFullPath(raw);
        string root = Path.TrimEndingDirectorySeparator(Path.GetFullPath(mediaRoot));
        string full = Path.TrimEndingDirectorySeparator(Path.GetFullPath(Path.IsPathRooted(raw) ? raw : Path.Combine(root, raw)));
        bool under = string.Equals(full, root, PathComparison) || full.StartsWith(root + Path.DirectorySeparatorChar, PathComparison);
        if (!under) throw new ArgumentException($"La racine doit se trouver sous la médiathèque montée ({root}) : {full} est en dehors.");
        return full;
    }

    private static StringComparison PathComparison => OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
}
