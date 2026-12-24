using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;

namespace Radio.Server.Core;

/// <summary>
/// Ajout d'un fichier depuis un poste vers le stockage du serveur (ADR-0035) : le corps HTTP est ecrit en flux dans la racine de scan
/// de la categorie (sinon de sa famille, sinon la premiere racine active) sous un nom assaini, puis le fichier passe par le chemin
/// « un seul fichier » du scanner (tags, analyse, forme d'onde) comme s'il avait ete pose par la surveillance. Un contenu deja present
/// (meme empreinte) n'est pas garde : la fiche existante est renvoyee avec un avertissement ; un contenu dont la fiche etait « fichier
/// manquant » est relie a sa fiche (historique et marqueurs conserves). Rien n'est ecrit en base tant que le fichier n'est pas complet.
/// </summary>
public sealed class MediaUploadService
{
    /// <summary>Longueur maximale d'un nom de fichier range (extension comprise).</summary>
    public const int MaxFileNameLength = 200;
    private const string PartPrefix = ".upload-";
    private static readonly char[] ForbiddenChars = { '<', '>', ':', '"', '/', '\\', '|', '?', '*' };

    private readonly Func<RadioDbContext> _db;
    private readonly MediaScanner _scanner;
    private readonly ILogger _log;

    public MediaUploadService(Func<RadioDbContext> db, MediaScanner scanner, ILogger? log = null)
    {
        _db = db;
        _scanner = scanner;
        _log = log ?? NullLogger.Instance;
    }

    /// <summary>
    /// Recoit le fichier et cree (ou retrouve) la fiche. addedBy = compte du poste (jeton). ArgumentException = requete refusee (400) :
    /// categorie inconnue, extension non geree, aucune racine de stockage, taille recue differente ; InvalidOperationException = etat du
    /// serveur (409) : racine absente du disque.
    /// </summary>
    public async Task<MediaUploadResultDto> UploadAsync(int stationId, MediaUploadRequest request, Stream body, string addedBy, CancellationToken ct = default)
    {
        Category category;
        ScanRoot root;
        string targetDir;
        string stationTimeZone;
        using (var db = _db())
        {
            category = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == request.CategoryId && c.StationId == stationId, ct)
                ?? throw new ArgumentException($"Catégorie #{request.CategoryId} inconnue pour cette station");
            var roots = await db.ScanRoots.AsNoTracking().Where(r => r.StationId == stationId && r.IsEnabled).OrderBy(r => r.Id).ToListAsync(ct);
            var paths = await CategoryFilePathsAsync(db, stationId, category, ct);
            (root, targetDir) = ChooseTarget(roots, category, paths)
                ?? throw new ArgumentException("aucune racine de stockage : déclarez un dossier avec « root add » avant d'ajouter des fichiers");
            stationTimeZone = await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstAsync(ct);
        }
        if (!Directory.Exists(targetDir)) throw new InvalidOperationException($"racine de stockage introuvable sur le serveur : {targetDir}");

        string safeName = SanitizeFileName(request.FileName);
        string ext = Path.GetExtension(safeName);
        if (!ScanOptions.DefaultExtensions.Contains(ext))
            throw new ArgumentException($"extension non prise en charge : « {(ext.Length == 0 ? "(aucune)" : ext)} » (attendu : {string.Join(", ", ScanOptions.DefaultExtensions.OrderBy(e => e))})");

        // 1. Le corps est ecrit dans un fichier temporaire de la racine (meme volume : le renommage final est atomique).
        string part = Path.Combine(targetDir, PartPrefix + Guid.NewGuid().ToString("N") + ".part");
        long received;
        try
        {
            FileStream fs;
            try { fs = new FileStream(part, FileMode.CreateNew, FileAccess.Write, FileShare.None, 1 << 16, FileOptions.Asynchronous | FileOptions.SequentialScan); }
            catch (UnauthorizedAccessException)
            {
                // Dossier qui n'appartient pas au compte du service : 409 avec la marche a suivre, plutot qu'une erreur 500 muette.
                throw new InvalidOperationException($"le serveur n'a pas le droit d'écrire dans {targetDir} : donnez ce dossier au compte du service (chown -R radio:radio)");
            }
            await using (fs)
            {
                received = await CopyAsync(body, fs, ct);
            }
            if (received == 0) throw new ArgumentException("fichier vide");
            if (request.Length > 0 && received != request.Length)
                throw new ArgumentException($"taille reçue ({received} octets) différente de la taille annoncée ({request.Length} octets) : envoi interrompu ?");
        }
        catch
        {
            TryDelete(part);
            throw;
        }

        // 2. Contenu deja connu de la station ?
        string contentHash = MediaScanner.ContentHash(part, received);
        MediaItem? existing;
        using (var db = _db())
        {
            existing = await db.MediaItems.AsNoTracking().Include(m => m.Category).Include(m => m.SecondaryCategories).Include(m => m.Folders).ThenInclude(f => f.VirtualFolder)
                .Where(m => m.StationId == stationId && m.ContentHash == contentHash)
                .OrderBy(m => m.IsMissing).ThenBy(m => m.Id).FirstOrDefaultAsync(ct);
        }
        if (existing is not null && !existing.IsMissing)
        {
            TryDelete(part);
            _log.LogInformation("Ajout refuse : contenu deja present (#{Id} {Title}) pour {Name}", existing.Id, existing.Title, request.FileName);
            string where = existing.IsEnabled ? "" : " (hors diffusion)";
            return new MediaUploadResultDto(MediaLibraryService.ToDetail(existing), Created: false, existing.FilePath, $"fichier identique déjà présent : {existing.Title}{where}");
        }

        // 3. Nom definitif, sans ecraser un fichier existant.
        string final = MoveToFinalName(part, targetDir, safeName);
        bool reattached = false;
        string? warning = null;
        try
        {
            if (existing is not null)
            {
                // Fiche « fichier manquant » : on la relie au nouveau fichier plutot que d'en creer une seconde (historique, marqueurs manuels conserves).
                using var db = _db();
                var m = await db.MediaItems.FirstAsync(x => x.Id == existing.Id, ct);
                m.FilePath = final;
                m.FilePathHash = RadioDbContext.HashPath(final);
                m.IsMissing = false;
                m.AnalyzedAt = null; // le scanner reanalyse le fichier recu
                m.UpdatedAt = DateTime.UtcNow;
                await db.SaveChangesAsync(ct);
                reattached = true;
                warning = $"fichier retrouvé : relié à la fiche existante « {existing.Title} » (fichier manquant jusqu'ici)";
            }

            // 4. Chemin « un seul fichier » du scanner : tags, empreinte, analyse, forme d'onde.
            var scanned = await _scanner.ScanFileAsync(root, final, analyze: true, ct, keepMetadata: reattached)
                ?? throw new InvalidOperationException("le fichier a disparu pendant l'analyse");

            // 5. Complements de la fiche : categorie demandee, titre / artiste du poste, trace de l'ajout.
            using (var db = _db())
            {
                var item = await db.MediaItems.Include(x => x.Category).Include(x => x.SecondaryCategories).Include(x => x.Folders).ThenInclude(f => f.VirtualFolder).FirstAsync(x => x.Id == scanned.Id, ct);
                item.CategoryId = category.Id;
                item.SecondaryCategories.RemoveAll(s => s.CategoryId == category.Id); // devenue principale : jamais les deux
                item.Kind = category.Kind;
                await MediaLibraryService.DropIncompatibleSecondary(db, item, ct); // nature changee : plus de categorie secondaire d'une autre nature
                if (!request.KeepFileTags || string.IsNullOrWhiteSpace(item.Title))
                {
                    if (!string.IsNullOrWhiteSpace(request.Title)) item.Title = request.Title.Trim();
                    if (request.Artist is not null) item.Artist = request.Artist.Trim();
                }
                if (string.IsNullOrWhiteSpace(item.Title)) item.Title = Path.GetFileNameWithoutExtension(final);
                item.SearchText = RadioDbContext.NormalizeSearchText(item.Artist, item.Title, item.Album, item.AlbumArtist);
                item.Comment = AppendNote(item.Comment, $"Ajouté depuis le poste par {addedBy} le {LocalNow(stationTimeZone):dd/MM/yyyy HH:mm}");
                item.UpdatedAt = DateTime.UtcNow;
                await db.SaveChangesAsync(ct);
                if (item.Category?.Id != item.CategoryId) item.Category = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.Id == item.CategoryId, ct);
                if (item.AnalyzedAt is null) warning ??= "analyse impossible sur le serveur (ffmpeg absent ou fichier illisible) : durée et marqueurs à vérifier";
                _log.LogInformation("Ajout depuis le poste par {User} : {Path} -> #{Id} {Artist} - {Title} ({Created})", addedBy, final, item.Id, item.Artist, item.Title, reattached ? "relie" : "cree");
                return new MediaUploadResultDto(MediaLibraryService.ToDetail(item), Created: !reattached, final, warning);
            }
        }
        catch (Exception ex) when (ex is not OperationCanceledException && !reattached)
        {
            // Le fichier n'a pas de fiche : on ne laisse pas un orphelin dans la racine.
            TryDelete(final);
            throw;
        }
    }

    /// <summary>
    /// Dossier de destination d'un ajout : celui ou la categorie a deja le plus de fichiers (rangement de la base d'origine, ex. dossiers
    /// migres de mAirList), s'il existe et se trouve sous une racine active qui le couvre ; sinon la racine de <see cref="ChooseRoot"/>.
    /// Avant cela, un titre de rotation partait dans la premiere racine de type Musique, un dossier d'installation vide et sans droits. Null = aucune racine.
    /// </summary>
    public static (ScanRoot Root, string Directory)? ChooseTarget(IReadOnlyList<ScanRoot> enabledRoots, Category category, IEnumerable<string> categoryFilePaths, Func<string, bool>? directoryExists = null)
    {
        directoryExists ??= Directory.Exists;
        var dirs = categoryFilePaths.Select(DirectoryOf).Where(d => d.Length > 0)
            .GroupBy(d => d, StringComparer.Ordinal).OrderByDescending(g => g.Count()).ThenBy(g => g.Key, StringComparer.Ordinal).Select(g => g.Key);
        foreach (var dir in dirs)
        {
            var root = enabledRoots.Where(r => Covers(r, dir)).OrderByDescending(r => r.Path.Length).FirstOrDefault();
            if (root is not null && directoryExists(dir)) return (root, dir);
        }
        var fallback = ChooseRoot(enabledRoots, category);
        return fallback is null ? null : (fallback, fallback.Path);
    }

    /// <summary>Chemins des fichiers presents de la categorie, sinon de la plus proche categorie parente qui en a (2 000 au plus).</summary>
    private static async Task<List<string>> CategoryFilePathsAsync(RadioDbContext db, int stationId, Category category, CancellationToken ct)
    {
        int? id = category.Id;
        for (int guard = 0; guard < 16 && id is { } cid; guard++)
        {
            var paths = await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && m.CategoryId == cid && !m.IsMissing)
                .OrderByDescending(m => m.Id).Select(m => m.FilePath).Take(2000).ToListAsync(ct);
            if (paths.Count > 0) return paths;
            id = await db.Categories.AsNoTracking().Where(c => c.Id == cid && c.StationId == stationId).Select(c => c.ParentId).FirstOrDefaultAsync(ct);
        }
        return new List<string>();
    }

    /// <summary>Dossier d'un chemin du serveur, separateurs conserves (Path.GetDirectoryName reecrit les « / » sous Windows).</summary>
    private static string DirectoryOf(string path)
    {
        int i = path.LastIndexOfAny(new[] { '/', '\\' });
        return i <= 0 ? "" : path[..i];
    }

    /// <summary>La racine couvre-t-elle ce dossier : la racine elle-meme, ou un sous-dossier si elle est recursive.</summary>
    private static bool Covers(ScanRoot root, string dir)
    {
        string r = root.Path.TrimEnd('/', '\\');
        if (dir.Equals(r, StringComparison.Ordinal)) return true;
        return root.Recursive && dir.Length > r.Length && dir.StartsWith(r, StringComparison.Ordinal) && dir[r.Length] is '/' or '\\';
    }

    /// <summary>Racine de destination : celle dont la categorie par defaut est la categorie demandee, sinon celle de la meme famille, sinon la premiere active.</summary>
    public static ScanRoot? ChooseRoot(IReadOnlyList<ScanRoot> enabledRoots, Category category)
        => enabledRoots.FirstOrDefault(r => r.DefaultCategoryId == category.Id)
            ?? enabledRoots.FirstOrDefault(r => r.DefaultKind == category.Kind)
            ?? enabledRoots.FirstOrDefault();

    /// <summary>
    /// Nom de fichier sur : dernier segment seulement, caracteres interdits (Windows et Linux) et de controle retires, espaces et points de bord
    /// enleves, extension conservee, au plus MaxFileNameLength caracteres. Un nom vide devient « fichier ».
    /// </summary>
    public static string SanitizeFileName(string? fileName)
    {
        string name = (fileName ?? "").Replace('\\', '/');
        int slash = name.LastIndexOf('/');
        if (slash >= 0) name = name[(slash + 1)..];
        var sb = new System.Text.StringBuilder(name.Length);
        foreach (char c in name)
        {
            if (c < 32 || c == 127 || Array.IndexOf(ForbiddenChars, c) >= 0) continue;
            sb.Append(c);
        }
        name = sb.ToString().Trim().Trim('.').Trim();
        string ext = Path.GetExtension(name);
        string stem = ext.Length > 0 ? name[..^ext.Length] : name;
        stem = stem.Trim().Trim('.').Trim();
        if (stem.Length == 0) stem = "fichier";
        int maxStem = Math.Max(1, MaxFileNameLength - ext.Length);
        if (stem.Length > maxStem) stem = stem[..maxStem].TrimEnd();
        return stem + ext;
    }

    private static string MoveToFinalName(string part, string dir, string safeName)
    {
        string ext = Path.GetExtension(safeName);
        string stem = safeName[..^ext.Length];
        for (int n = 1; n < 10_000; n++)
        {
            string candidate = Path.Combine(dir, n == 1 ? safeName : $"{stem} ({n}){ext}");
            if (File.Exists(candidate)) continue;
            try { File.Move(part, candidate, overwrite: false); return candidate; }
            catch (IOException) when (File.Exists(candidate)) { /* pose entre le test et le renommage : suffixe suivant */ }
        }
        TryDelete(part);
        throw new InvalidOperationException($"impossible de trouver un nom libre pour « {safeName} » dans {dir}");
    }

    private static async Task<long> CopyAsync(Stream source, Stream target, CancellationToken ct)
    {
        var buffer = new byte[1 << 16];
        long total = 0;
        int n;
        while ((n = await source.ReadAsync(buffer, ct)) > 0)
        {
            await target.WriteAsync(buffer.AsMemory(0, n), ct);
            total += n;
        }
        await target.FlushAsync(ct);
        return total;
    }

    /// <summary>Ajoute une ligne au commentaire (colonne de 1 024 caracteres : l'ancien texte est tronque au besoin, la note reste entiere).</summary>
    internal static string AppendNote(string? comment, string note)
    {
        const int max = 1024;
        if (string.IsNullOrWhiteSpace(comment)) return note.Length > max ? note[..max] : note;
        string joined = comment.TrimEnd() + "\n" + note;
        if (joined.Length <= max) return joined;
        int keep = max - note.Length - 1;
        return keep <= 0 ? note[..Math.Min(note.Length, max)] : comment[..keep].TrimEnd() + "\n" + note;
    }

    private static DateTime LocalNow(string timeZone)
    {
        try { return TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, GridResolver.FindTimeZone(timeZone)); }
        catch (Exception) { return DateTime.UtcNow; }
    }

    private static void TryDelete(string path)
    {
        try { if (File.Exists(path)) File.Delete(path); } catch (Exception) { }
    }
}
