using System.Security.Cryptography;
using System.Threading.Channels;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio.Analysis;
using Radio.Contracts;

namespace Radio.Server.Data.Scanning;

public sealed record ScanOptions(
    bool Analyze = true,
    int MaxParallelAnalysis = 0,          // 0 = nombre de coeurs / 2
    bool MarkMissing = true,
    bool ForceReanalyze = false,
    IReadOnlySet<string>? Extensions = null,
    /// <summary>Ne pas ecraser titre, artiste, album, annee, genre… d'un element deja en base (metadonnees curees, ex. import mAirList) ; l'analyse et le format sont quand meme mis a jour.</summary>
    bool KeepMetadata = false)
{
    public static readonly HashSet<string> DefaultExtensions = new(StringComparer.OrdinalIgnoreCase)
    {
        ".mp3", ".flac", ".wav", ".ogg", ".oga", ".opus", ".m4a", ".aac", ".mp4", ".wma", ".aiff", ".aif",
    };

    /// <summary>
    /// Fichier a scanner : extension geree et nom qui ne commence pas par un point. Les « ._titre.mp3 » laisses par les Mac sur un partage
    /// (metadonnees AppleDouble, pas de l'audio) faisaient echouer FFmpeg a chaque scan ; les partiels « .upload-… » d'un ajout en cours non plus.
    /// </summary>
    public static bool IsScannable(string path, IReadOnlySet<string>? extensions = null)
    {
        string name = Path.GetFileName(path);
        return name.Length > 0 && name[0] != '.' && (extensions ?? DefaultExtensions).Contains(Path.GetExtension(name));
    }
}

public sealed record ScanProgress(int Seen, int Added, int Updated, int Duplicates, int Errors, string? CurrentFile);

/// <summary>
/// Scan d'une racine : enumeration, tags, empreinte de contenu, dedoublonnage, analyse R128 + cue points,
/// ecriture en base par lots. Les analyses tournent en parallele (un FFmpeg par fichier), l'ecriture est
/// serialisee sur un seul DbContext. Une erreur sur un fichier n'arrete jamais le scan.
/// </summary>
public sealed class MediaScanner
{
    private readonly Func<RadioDbContext> _dbFactory;
    private readonly AudioAnalyzer? _analyzer;
    private readonly ILogger _log;

    public MediaScanner(Func<RadioDbContext> dbFactory, AudioAnalyzer? analyzer, ILogger? log = null)
    {
        _dbFactory = dbFactory;
        _analyzer = analyzer;
        _log = log ?? NullLogger.Instance;
    }

    public async Task<ScanRun> ScanAsync(ScanRoot root, ScanOptions? options = null, IProgress<ScanProgress>? progress = null, CancellationToken ct = default)
    {
        options ??= new ScanOptions();
        // Synchronisation des postes (ADR-0048) : un scan entier incremente une seule fois la mediatheque (les lots de 50 ne comptent pas).
        await using var sync = SyncBatch.Begin(_dbFactory);
        var run = new ScanRun { StationId = root.StationId, ScanRootId = root.Id };
        using (var db0 = _dbFactory()) { db0.ScanRuns.Add(run); await db0.SaveChangesAsync(ct); }

        var exts = options.Extensions ?? ScanOptions.DefaultExtensions;
        var seenHashes = new HashSet<string>(StringComparer.Ordinal);
        int seen = 0, added = 0, updated = 0, dups = 0, errors = 0;

        try
        {
            if (!Directory.Exists(root.Path)) throw new DirectoryNotFoundException(root.Path);

            // Etat connu de la racine : (hash chemin) -> (taille, mtime, analyse)
            // Isolation des stations (ADR-0049) : les racines d'autres stations rangees sous celle-ci (dossier par station sous la mediatheque
            // d'une station deja installee, /srv/audio/AUTRE sous /srv/audio) ne sont ni parcourues ni comptees comme manquantes.
            var foreign = await ForeignRootsUnderAsync(_dbFactory, root, ct);
            Dictionary<string, (long Id, long Size, DateTime Mtime, bool Analyzed)> known;
            using (var db = _dbFactory())
            {
                string prefix = NormalizeDir(root.Path);
                known = (await db.MediaItems.AsNoTracking()
                    .Where(m => m.StationId == root.StationId && m.FilePath.StartsWith(prefix))
                    .Select(m => new { m.Id, m.FilePathHash, m.FilePath, m.FileSize, m.FileModifiedAt, Analyzed = m.AnalyzedAt != null })
                    .ToListAsync(ct))
                    .Where(m => foreign.Count == 0 || !IsUnderAny(m.FilePath, foreign))
                    .ToDictionary(m => m.FilePathHash, m => (m.Id, m.FileSize, m.FileModifiedAt, m.Analyzed));
            }

            var files = (foreign.Count == 0
                    ? Directory.EnumerateFiles(root.Path, "*", root.Recursive ? SearchOption.AllDirectories : SearchOption.TopDirectoryOnly)
                    : EnumerateFilesExcept(root.Path, root.Recursive, foreign))
                .Where(f => ScanOptions.IsScannable(f, exts));

            var work = Channel.CreateBounded<string>(new BoundedChannelOptions(256) { SingleWriter = true });
            var results = Channel.CreateBounded<Scanned>(new BoundedChannelOptions(256) { SingleReader = true });
            int parallel = options.MaxParallelAnalysis > 0 ? options.MaxParallelAnalysis : Math.Max(1, Environment.ProcessorCount / 2);

            // Producteur
            var producer = Task.Run(async () =>
            {
                try
                {
                    foreach (var f in files)
                    {
                        ct.ThrowIfCancellationRequested();
                        Interlocked.Increment(ref seen);
                        seenHashes.Add(RadioDbContext.HashPath(f));
                        await work.Writer.WriteAsync(f, ct);
                    }
                }
                finally { work.Writer.Complete(); }
            }, ct);

            // Ouvriers : tags + empreinte + analyse
            var workers = Enumerable.Range(0, parallel).Select(_ => Task.Run(async () =>
            {
                await foreach (var path in work.Reader.ReadAllAsync(ct))
                {
                    progress?.Report(new ScanProgress(seen, added, updated, dups, errors, path));
                    try
                    {
                        var fi = new FileInfo(path);
                        string hash = RadioDbContext.HashPath(path);
                        bool isKnown = known.TryGetValue(hash, out var k);
                        bool unchanged = isKnown && k.Size == fi.Length && Math.Abs((k.Mtime - fi.LastWriteTimeUtc).TotalSeconds) < 2;
                        bool needAnalysis = options.Analyze && _analyzer is not null && (!unchanged || !k.Analyzed || options.ForceReanalyze);
                        if (unchanged && !needAnalysis) { await results.Writer.WriteAsync(new Scanned(path, hash, fi, null, null, null, Unchanged: true), ct); continue; }

                        var tags = TagReader.Read(path);
                        string content = ContentHash(path, fi.Length);
                        AudioAnalysisResult? analysis = null;
                        if (needAnalysis)
                        {
                            try { analysis = _analyzer!.Analyze(path, ct); }
                            catch (Exception ex) { _log.LogWarning(ex, "Analyse impossible : {Path}", path); }
                        }
                        await results.Writer.WriteAsync(new Scanned(path, hash, fi, tags, content, analysis, false), ct);
                    }
                    catch (OperationCanceledException) { throw; }
                    catch (Exception ex)
                    {
                        Interlocked.Increment(ref errors);
                        _log.LogError(ex, "Fichier ignore : {Path}", path);
                    }
                }
            }, ct)).ToArray();

            var workersDone = Task.WhenAll(workers).ContinueWith(_ => results.Writer.Complete(), CancellationToken.None, TaskContinuationOptions.None, TaskScheduler.Default);

            // Ecrivain unique
            using (var db = _dbFactory())
            {
                int batch = 0;
                var batchContent = new HashSet<string>(StringComparer.Ordinal); // empreintes ajoutees mais pas encore ecrites
                await foreach (var s in results.Reader.ReadAllAsync(ct))
                {
                    if (s.Unchanged) continue;
                    try
                    {
                        // Une copie du meme contenu dans le lot courant : on ecrit d'abord pour que la requete de dedoublonnage la voie.
                        if (s.Content is not null && batchContent.Contains(s.Content))
                        {
                            await db.SaveChangesAsync(ct); db.ChangeTracker.Clear(); batch = 0; batchContent.Clear();
                        }
                        var item = await db.MediaItems.FirstOrDefaultAsync(m => m.StationId == root.StationId && m.FilePathHash == s.Hash, ct);
                        bool isNew = item is null;
                        item ??= new MediaItem { StationId = root.StationId, FilePathHash = s.Hash, Kind = root.DefaultKind, CategoryId = root.DefaultCategoryId };
                        Apply(item, s, keepMetadata: !isNew && options.KeepMetadata);

                        // Dedoublonnage par contenu (dans la station)
                        if (s.Content is not null)
                        {
                            var original = await db.MediaItems.AsNoTracking()
                                .Where(m => m.StationId == root.StationId && m.ContentHash == s.Content && m.FilePathHash != s.Hash && m.DuplicateOfId == null)
                                .OrderBy(m => m.Id).Select(m => (long?)m.Id).FirstOrDefaultAsync(ct);
                            if (original is not null && original != item.Id) { item.DuplicateOfId = original; Interlocked.Increment(ref dups); }
                            else item.DuplicateOfId = null;
                        }

                        if (isNew) { db.MediaItems.Add(item); Interlocked.Increment(ref added); }
                        else Interlocked.Increment(ref updated);
                        if (s.Content is not null) batchContent.Add(s.Content);

                        if (++batch >= 50) { await db.SaveChangesAsync(ct); db.ChangeTracker.Clear(); batch = 0; batchContent.Clear(); }
                    }
                    catch (OperationCanceledException) { throw; }
                    catch (Exception ex)
                    {
                        Interlocked.Increment(ref errors);
                        _log.LogError(ex, "Ecriture impossible : {Path}", s.Path);
                        db.ChangeTracker.Clear();
                    }
                }
                await db.SaveChangesAsync(ct);
                db.ChangeTracker.Clear();

                await producer;
                await workersDone;

                // Fichiers disparus sous cette racine
                int missing = 0;
                if (options.MarkMissing)
                {
                    foreach (var (hash, k) in known)
                    {
                        if (seenHashes.Contains(hash)) continue;
                        var m = await db.MediaItems.FirstAsync(x => x.Id == k.Id, ct);
                        if (!m.IsMissing) { m.IsMissing = true; m.UpdatedAt = DateTime.UtcNow; missing++; }
                    }
                    await db.SaveChangesAsync(ct);
                }

                var r = await db.ScanRuns.FirstAsync(x => x.Id == run.Id, ct);
                r.FinishedAt = DateTime.UtcNow;
                r.FilesSeen = seen; r.Added = added; r.Updated = updated; r.Duplicates = dups; r.Errors = errors; r.Missing = missing;
                var sr = await db.ScanRoots.FirstOrDefaultAsync(x => x.Id == root.Id, ct);
                if (sr is not null) sr.LastScanAt = DateTime.UtcNow;
                await db.SaveChangesAsync(ct);
                run = r;
            }
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            _log.LogError(ex, "Scan en echec : {Root}", root.Path);
            using var db = _dbFactory();
            var r = await db.ScanRuns.FirstAsync(x => x.Id == run.Id, CancellationToken.None);
            r.FinishedAt = DateTime.UtcNow; r.Errors = errors + 1; r.Notes = ex.Message; r.FilesSeen = seen;
            await db.SaveChangesAsync(CancellationToken.None);
            run = r;
        }
        return run;
    }

    /// <summary>
    /// (Re)scanne un seul fichier (surveillance, ajout depuis un poste). Retourne l'element, ou null si le fichier n'existe plus.
    /// Un fichier deja connu, inchange (taille et date) et deja analyse n'est pas relu : la surveillance qui repasse derriere un ajout
    /// depuis le poste (ADR-0035) ne remplace donc pas le titre, l'artiste ou le commentaire poses par l'operateur.
    /// </summary>
    public async Task<MediaItem?> ScanFileAsync(ScanRoot root, string path, bool analyze = true, CancellationToken ct = default, bool keepMetadata = false)
    {
        using var db = _dbFactory();
        string hash = RadioDbContext.HashPath(path);
        var item = await db.MediaItems.FirstOrDefaultAsync(m => m.StationId == root.StationId && m.FilePathHash == hash, ct);
        if (!File.Exists(path))
        {
            if (item is not null && !item.IsMissing) { item.IsMissing = true; item.UpdatedAt = DateTime.UtcNow; await db.SaveChangesAsync(ct); }
            return null;
        }
        var fi = new FileInfo(path);
        if (item is not null && !item.IsMissing && item.FileSize == fi.Length && Math.Abs((item.FileModifiedAt - fi.LastWriteTimeUtc).TotalSeconds) < 2
            && (item.AnalyzedAt is not null || !analyze || _analyzer is null))
            return item;
        var tags = TagReader.Read(path);
        AudioAnalysisResult? analysis = null;
        if (analyze && _analyzer is not null)
        {
            try { analysis = _analyzer.Analyze(path, ct); } catch (Exception ex) { _log.LogWarning(ex, "Analyse impossible : {Path}", path); }
        }
        bool isNew = item is null;
        item ??= new MediaItem { StationId = root.StationId, FilePathHash = hash, Kind = root.DefaultKind, CategoryId = root.DefaultCategoryId };
        Apply(item, new Scanned(path, hash, fi, tags, ContentHash(path, fi.Length), analysis, false), keepMetadata: !isNew && keepMetadata);
        if (isNew) db.MediaItems.Add(item);
        await db.SaveChangesAsync(ct);
        return item;
    }

    private static void Apply(MediaItem item, Scanned s, bool keepMetadata = false)
    {
        item.FilePath = s.Path;
        item.FileSize = s.File.Length;
        item.FileModifiedAt = s.File.LastWriteTimeUtc;
        item.IsMissing = false;
        item.UpdatedAt = DateTime.UtcNow;
        if (s.Content is not null) item.ContentHash = s.Content;
        if (s.Tags is { } t)
        {
            if (!keepMetadata)
            {
                item.Title = t.Title; item.Artist = t.Artist; item.Album = t.Album; item.AlbumArtist = t.AlbumArtist;
                item.Year = t.Year; item.Genre = t.Genre; item.Publisher = t.Publisher; item.Isrc = t.Isrc; item.Comment = t.Comment;
                item.SearchText = RadioDbContext.NormalizeSearchText(t.Artist, t.Title, t.Album, t.AlbumArtist);
            }
            else
            {
                // Metadonnees curees conservees ; on complete seulement ce qui manque.
                if (string.IsNullOrWhiteSpace(item.Title)) item.Title = t.Title;
                if (string.IsNullOrWhiteSpace(item.Artist)) item.Artist = t.Artist;
                item.Album ??= t.Album; item.AlbumArtist ??= t.AlbumArtist; item.Year ??= t.Year; item.Genre ??= t.Genre; item.Publisher ??= t.Publisher; item.Isrc ??= t.Isrc;
                item.SearchText = RadioDbContext.NormalizeSearchText(item.Artist, item.Title, item.Album, item.AlbumArtist);
            }
            item.Bpm ??= t.Bpm;
            item.Composer ??= t.Composer; item.Author ??= t.Author; // droits d'auteur : jamais ecrases si saisis a la main
            item.MusicalKey ??= t.MusicalKey;
            if (t.DurationMs > 0) item.DurationMs = t.DurationMs;
            item.SampleRate = t.SampleRate; item.Channels = t.Channels; item.BitrateKbps = t.BitrateKbps; item.Codec = t.Codec is { Length: > 32 } codec ? codec[..32] : t.Codec; // colonne 32 : « MPEG Version 1 Audio, Layer 3 VBR » deborde
        }
        if (s.Analysis is { } a) ApplyAnalysis(item, a);
    }

    /// <summary>Reporte une analyse (sonie, marqueurs automatiques, forme d'onde) sur l'element. Utilise par le scan et par l'analyse a la demande (editeur de cue).</summary>
    public static void ApplyAnalysis(MediaItem item, AudioAnalysisResult a)
    {
        {
            if (a.DurationMs > 0) item.DurationMs = a.DurationMs;
            item.LoudnessLufs = double.IsFinite(a.IntegratedLufs) ? a.IntegratedLufs : null;
            item.LoudnessRangeLu = a.LoudnessRangeLu;
            item.TruePeakDbtp = double.IsFinite(a.TruePeakDbtp) ? a.TruePeakDbtp : null;
            item.ReplayGainDb = a.ReplayGainDb;
            item.AutoCueInMs = a.Cues.CueInMs;
            item.AutoCueOutMs = a.Cues.CueOutMs;
            item.AutoSegueMs = a.Cues.SegueMs;
            item.AutoOutroStartMs = a.Cues.OutroStartMs;
            item.AutoFadeInMs = a.Cues.FadeInEndMs;
            item.AutoHookInMs = a.Cues.HookInMs;
            item.AutoHookOutMs = a.Cues.HookOutMs;
            item.WaveformPeaks = a.Waveform.Peaks;
            item.WaveformMsPerColumn = a.Waveform.MsPerColumn;
            item.AnalyzedAt = DateTime.UtcNow;
        }
    }

    /// <summary>Empreinte rapide : taille + 256 Ko de debut + 256 Ko de fin (SHA-256). Suffisant pour detecter les copies.</summary>
    public static string ContentHash(string path, long length)
    {
        const int chunk = 256 * 1024;
        using var sha = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        sha.AppendData(BitConverter.GetBytes(length));
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, 1 << 16, FileOptions.SequentialScan);
        var buf = new byte[chunk];
        int n = fs.Read(buf, 0, chunk);
        sha.AppendData(buf, 0, n);
        if (length > chunk * 2)
        {
            fs.Seek(-chunk, SeekOrigin.End);
            n = fs.Read(buf, 0, chunk);
            sha.AppendData(buf, 0, n);
        }
        return Convert.ToHexString(sha.GetHashAndReset());
    }

    private static string NormalizeDir(string dir)
    {
        dir = Path.GetFullPath(dir);
        return dir.EndsWith(Path.DirectorySeparatorChar) ? dir : dir + Path.DirectorySeparatorChar;
    }

    private static StringComparison PathComparison => OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;

    /// <summary>
    /// Racines de scan des autres stations rangees strictement sous <paramref name="root"/> (dossiers absolus, termines par un separateur) :
    /// le scan et la surveillance de <paramref name="root"/> les sautent (ADR-0049, un dossier par station sous une mediatheque partagee).
    /// </summary>
    public static async Task<IReadOnlyList<string>> ForeignRootsUnderAsync(Func<RadioDbContext> dbFactory, ScanRoot root, CancellationToken ct = default)
    {
        string prefix = NormalizeDir(root.Path);
        List<string> paths;
        using (var db = dbFactory())
            paths = await db.ScanRoots.AsNoTracking().Where(r => r.StationId != root.StationId).Select(r => r.Path).ToListAsync(ct);
        return paths.Select(NormalizeDir)
            .Where(p => p.Length > prefix.Length && p.StartsWith(prefix, PathComparison))
            .Distinct(OperatingSystem.IsWindows() ? StringComparer.OrdinalIgnoreCase : StringComparer.Ordinal)
            .ToList();
    }

    /// <summary>Vrai si <paramref name="path"/> est sous l'un des dossiers (termines par un separateur) de <paramref name="directories"/>.</summary>
    public static bool IsUnderAny(string path, IReadOnlyList<string> directories)
    {
        if (directories.Count == 0) return false;
        string full = Path.GetFullPath(path);
        foreach (var d in directories)
            if (full.StartsWith(d, PathComparison) || string.Equals(full + Path.DirectorySeparatorChar, d, PathComparison)) return true;
        return false;
    }

    /// <summary>Fichiers d'une racine sans les sous-dossiers exclus (racines d'autres stations), dans le meme ordre de parcours qu'un dossier a la fois.</summary>
    private static IEnumerable<string> EnumerateFilesExcept(string rootPath, bool recursive, IReadOnlyList<string> excluded)
    {
        var pending = new Stack<string>();
        pending.Push(Path.GetFullPath(rootPath));
        while (pending.Count > 0)
        {
            string dir = pending.Pop();
            foreach (var f in Directory.EnumerateFiles(dir)) yield return f;
            if (!recursive) continue;
            foreach (var sub in Directory.EnumerateDirectories(dir))
                if (!excluded.Any(x => string.Equals(NormalizeDir(sub), x, PathComparison))) pending.Push(sub);
        }
    }

    private sealed record Scanned(string Path, string Hash, FileInfo File, FileTags? Tags, string? Content, AudioAnalysisResult? Analysis, bool Unchanged);
}
