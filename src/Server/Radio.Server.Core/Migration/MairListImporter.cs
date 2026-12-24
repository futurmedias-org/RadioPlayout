using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;
using System.Xml.Linq;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.Migration;

/// <summary>
/// Migration d'une base mAirList vers le schema Radio (ADR-0032) : dossiers → categories (arbre conserve), items → mediatheque
/// (chemins re-bases, marqueurs, attributs, masque 168 h, gain), reglages → regles de rotation et surcharges par categorie,
/// modeles musicaux → sequences, modeles d'heure → horloges, affectations → grille, sous-playlists → listes d'ecran + evenements
/// d'insertion, campagnes → campagnes, playlistlog → as-run et compteurs. Idempotent : relancer met a jour au lieu de doubler.
/// Tout ce qui ne se traduit pas est ecrit dans le rapport, jamais perdu en silence.
/// </summary>
public sealed class MairListImporter
{
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;

    public MairListImporter(Func<RadioDbContext> db, ILogger? log = null) { _db = db; _log = log ?? NullLogger.Instance; }

    // ------------------------------------------------------------------ etat d'une passe

    private sealed class Run
    {
        public required MairListSnapshot S;
        public required MairListImportOptions O;
        public required MairListImportReport R;
        public required TimeZoneInfo Tz;
        public required MairListMapping M;
        public IReadOnlyDictionary<long, MairListFolderDecision> Decisions = new Dictionary<long, MairListFolderDecision>();
        public Dictionary<long, int> RotationRanks = new();
        public readonly Dictionary<long, MlFolder> Folders = new();
        public readonly Dictionary<long, int> CategoryByFolder = new();
        public readonly Dictionary<long, ItemKind> KindByFolder = new();
        public readonly Dictionary<long, string> RootByStorage = new();
        public readonly Dictionary<long, long> MediaByItem = new();
        public readonly Dictionary<long, MlItem> Items = new();
        public readonly Dictionary<long, List<long>> FoldersByItem = new();
        public readonly Dictionary<long, int> ListBySubplaylist = new();
        public readonly Dictionary<long, int> SequenceByTemplate = new();
        public readonly Dictionary<long, int> ClockByTemplate = new();
    }

    public async Task<MairListImportReport> ImportAsync(IMairListSource source, MairListImportOptions o, CancellationToken ct = default)
    {
        // Synchronisation des postes (ADR-0048) : la migration entiere incremente une seule fois chaque domaine.
        await using var sync = SyncBatch.Begin(_db);
        var sw = Stopwatch.StartNew();
        var report = new MairListImportReport { DryRun = o.DryRun };
        var snapshot = await source.LoadAsync(ct);
        string tzId;
        using (var db = _db())
        {
            var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == o.StationId, ct) ?? throw new ArgumentException($"Station #{o.StationId} inconnue");
            tzId = station.TimeZone;
        }
        var mapping = o.Mapping ?? new MairListMapping();
        var run = new Run { S = snapshot, O = o, R = report, Tz = GridResolver.FindTimeZone(tzId), M = mapping };
        foreach (var f in snapshot.Folders) run.Folders[f.Idx] = f;
        foreach (var i in snapshot.Items) run.Items[i.Idx] = i;
        foreach (var g in snapshot.ItemFolders.GroupBy(x => x.Item)) run.FoldersByItem[g.Key] = g.Select(x => x.Folder).OrderBy(x => x).ToList();
        run.Decisions = mapping.ResolveFolders(snapshot.Folders);
        run.RotationRanks = mapping.RotationRanks(snapshot);

        MapStorages(run);
        DescribeMapping(run);
        await ImportCategoriesAsync(run, ct);
        await ImportScanRootsAsync(run, ct);
        await ImportItemsAsync(run, ct);
        if (!o.DryRun)
        {
            var sched = new SchedulingService(_db, _log);
            await ImportRulesAsync(run, sched, ct);
            await ImportListsAsync(run, sched, ct);
            await ImportSequencesAsync(run, sched, ct);
            await ImportClocksAndGridAsync(run, sched, ct);
            await ImportCampaignsAsync(run, sched, ct);
            if (o.ImportAsRun) await ImportAsRunAsync(run, source, ct);
        }
        else report.Warnings.Add("Simulation : regles, listes, sequences, horloges, grille, campagnes et as-run ne sont pas evalues (ils dependent des identifiants crees).");
        report.Elapsed = sw.Elapsed;
        _log.LogInformation("{Report}", report.ToString());
        return report;
    }

    // ------------------------------------------------------------------ chemins

    private static void MapStorages(Run run)
    {
        // Prefixe des stockages : donne (--prefix), sinon le dossier commun a tous les stockages de la base (« Z:\medias\Musique » et
        // « Z:\medias\Pub » → « Z:\medias »), remplace par la racine locale.
        string prefix = (string.IsNullOrWhiteSpace(run.O.SourcePrefix) ? MairListMapping.CommonStoragePrefix(run.S.Storages) : run.O.SourcePrefix).Replace('/', '\\').TrimEnd('\\');
        run.R.Mapping.Add($"préfixe des stockages mAirList : « {(prefix.Length == 0 ? "(aucun)" : prefix)} »{(string.IsNullOrWhiteSpace(run.O.SourcePrefix) ? " (déduit, --prefix pour l'imposer)" : "")} → {run.O.MediaRoot}");
        foreach (var st in run.S.Storages)
        {
            string loc = st.DefaultLocation.Replace('/', '\\').TrimEnd('\\');
            string rel = prefix.Length > 0 && loc.Equals(prefix, StringComparison.OrdinalIgnoreCase) ? ""
                : prefix.Length > 0 && loc.StartsWith(prefix + "\\", StringComparison.OrdinalIgnoreCase) ? loc[(prefix.Length + 1)..]
                : Path.GetFileName(loc.Replace('\\', '/'));
            run.RootByStorage[st.Idx] = Combine(run.O.MediaRoot, rel.Replace('\\', '/'));
        }
    }

    /// <summary>Correspondance appliquee, pour le rapport (simulation surtout) : familles des dossiers et stockages, rotation, listes d'ecran.</summary>
    private static void DescribeMapping(Run run)
    {
        var m = run.R.Mapping;
        foreach (var d in run.Decisions.Values.OrderBy(d => Depth(run, d.Folder)).ThenBy(d => d.Folder.Idx))
        {
            bool root = d.Folder.Parent is not { } p || !run.Folders.ContainsKey(p);
            // Les sous-dossiers qui heritent simplement de leur parent ne sont pas detailles.
            if (!root && run.Decisions.TryGetValue(d.Folder.Parent!.Value, out var parent) && parent.Kind == d.Kind) continue;
            m.Add($"dossier #{d.Folder.Idx} « {d.Folder.Name.Trim()} » → {d.Kind} ({d.Reason})");
            if (d.Kind == ItemKind.Other && root) run.R.Warn($"dossier racine « {d.Folder.Name.Trim()} » (#{d.Folder.Idx}) sans famille reconnue : Other (à imposer dans le fichier de correspondance, folders)");
        }
        foreach (var st in run.S.Storages) m.Add($"stockage « {st.Name} » → racine de scan {run.RootByStorage[st.Idx]} ({run.M.StorageKind(st)})");
        var rot = run.RotationRanks.OrderBy(kv => kv.Value).Select(kv => run.Folders.TryGetValue(kv.Key, out var f) ? $"« {f.Name.Trim()} »" : $"#{kv.Key}").ToList();
        m.Add(rot.Count == 0 ? "dossiers de rotation : aucun (le dossier le plus précis fait foi)"
            : $"dossiers de rotation ({(run.M.RotationFolders.Count > 0 ? "imposés" : "tirés par les modèles")}) : {string.Join(", ", rot)}");
        foreach (var sp in run.S.Subplaylists.OrderBy(s => s.Idx))
        {
            var (code, minute, forced) = run.M.ScreenFor(sp);
            m.Add($"sous-playlist « {sp.Name.Trim()} » → liste {code}{(minute is { } mn ? $", insérée à H+{mn:00}" : ", sans minute d'insertion")}{(forced ? " (imposé)" : "")}");
        }
    }

    private static string Combine(string root, string rel)
    {
        string r = root.Replace('\\', '/').TrimEnd('/');
        return rel.Length == 0 ? r : r + "/" + rel.Replace('\\', '/').Trim('/');
    }

    // ------------------------------------------------------------------ categories (dossiers)

    /// <summary>Code court a partir d'un nom : sans accents, majuscules, sans le prefixe numerique (« 1 Nouveauté » → NOUVEAUTE), 32 caracteres max.</summary>
    public static string Slug(string name, int max = 32)
    {
        string s = RadioDbContext.NormalizeSearchText(name).Trim().ToUpperInvariant();
        s = Regex.Replace(s, @"^[\d\-\s]+(?=[A-Z])", "");
        s = Regex.Replace(s, @"\s+", "_").Trim('_');
        if (s.Length == 0) s = "X";
        return s.Length > max ? s[..max].TrimEnd('_') : s;
    }

    private static readonly string[] KindColors = { "#4A90E2", "#E8A33D", "#F59E0B", "#38B2AC", "#E74C3C", "#6C5CE7", "#2ECC71", "#6B7280", "#D95F8B", "#7A8A99", "#A06BE0", "#9CA3AF" };
    private static string ColorFor(ItemKind k) => KindColors[Math.Min((int)k == 99 ? 11 : (int)k, KindColors.Length - 1)];

    private async Task ImportCategoriesAsync(Run run, CancellationToken ct)
    {
        using var db = _db();
        var existing = await db.Categories.Where(c => c.StationId == run.O.StationId).ToListAsync(ct);
        var byCode = existing.ToDictionary(c => c.Code, StringComparer.OrdinalIgnoreCase);
        var used = new HashSet<string>(byCode.Keys, StringComparer.OrdinalIgnoreCase);
        // Parents d'abord : on parcourt par profondeur.
        var ordered = run.S.Folders.OrderBy(f => Depth(run, f)).ThenBy(f => f.Idx).ToList();
        var codeByFolder = new Dictionary<long, string>();
        foreach (var f in ordered)
        {
            // Famille : imposee par la correspondance, sinon deduite des noms (MairListMapping.ResolveFolders).
            var kind = run.Decisions.TryGetValue(f.Idx, out var decision) ? decision.Kind : ItemKind.Other;
            run.KindByFolder[f.Idx] = kind;
            // Code unique : un code deja pris par un autre dossier de cette passe, ou par une categorie existante d'une autre famille, recoit un suffixe.
            string code = Slug(f.Name);
            string baseCode = code.Length > 28 ? code[..28] : code;
            for (int n = 2; codeByFolder.ContainsValue(code) || (byCode.TryGetValue(code, out var clash) && clash.Kind != kind); n++) code = $"{baseCode}_{n}";
            codeByFolder[f.Idx] = code;
            used.Add(code);
            int? parentId = f.Parent is { } p && run.CategoryByFolder.TryGetValue(p, out var pid) ? pid : null;
            if (!byCode.TryGetValue(code, out var cat))
            {
                cat = new Category { StationId = run.O.StationId, Code = code };
                if (!run.O.DryRun) db.Categories.Add(cat);
                byCode[code] = cat;
                run.R.Add("categories creees");
            }
            else run.R.Add("categories mises a jour");
            cat.Name = f.Name.Trim(); cat.Kind = kind; cat.ParentId = parentId; cat.Color ??= ColorFor(kind); cat.SortOrder = (int)Math.Min(int.MaxValue, f.Idx);
            if (!run.O.DryRun) { await db.SaveChangesAsync(ct); run.CategoryByFolder[f.Idx] = cat.Id; }
            else run.CategoryByFolder[f.Idx] = -(int)f.Idx;
        }
    }

    private static int Depth(Run run, MlFolder f)
    {
        int d = 0; var cur = f;
        while (cur.Parent is { } p && run.Folders.TryGetValue(p, out var parent) && d < 32) { d++; cur = parent; }
        return d;
    }

    // ------------------------------------------------------------------ racines de scan (stockages)

    private async Task ImportScanRootsAsync(Run run, CancellationToken ct)
    {
        if (run.O.DryRun) { run.R.Add("racines de scan", run.S.Storages.Count); return; }
        using var db = _db();
        foreach (var st in run.S.Storages)
        {
            string path = run.RootByStorage[st.Idx];
            var root = await db.ScanRoots.FirstOrDefaultAsync(r => r.StationId == run.O.StationId && r.Path == path, ct);
            if (root is null) { root = new ScanRoot { StationId = run.O.StationId, Path = path, Recursive = true, Watch = false }; db.ScanRoots.Add(root); run.R.Add("racines de scan"); }
            root.DefaultKind = run.M.StorageKind(st);
        }
        await db.SaveChangesAsync(ct);
    }

    // ------------------------------------------------------------------ elements

    private static ItemKind KindForType(string type) => type switch
    {
        "Music" => ItemKind.Music,
        "Jingle" => ItemKind.Jingle,
        "StationID" => ItemKind.Id,
        "Voice" => ItemKind.Voicetrack,
        "Bed" => ItemKind.Bed,
        "Advertising" => ItemKind.Ad,
        "Stream" => ItemKind.Stream,
        "Command" => ItemKind.Command,
        "Promo" => ItemKind.Ad,
        _ => ItemKind.Other, // Sound, Custom1, Show, Break, Container, Package
    };

    /// <summary>
    /// Categorie principale d'un element range dans plusieurs dossiers : le dossier de rotation le plus prioritaire (imposes par la
    /// correspondance, sinon tires par les modeles musicaux et d'heure, dans leur ordre), sinon le plus precis (le plus profond : SWEEPERS
    /// plutot que son parent JINGLES), corbeilles en dernier.
    /// </summary>
    private static long? PrimaryFolder(Run run, long item)
    {
        if (!run.FoldersByItem.TryGetValue(item, out var folders) || folders.Count == 0) return null;
        return folders
            .OrderBy(f => run.RotationRanks.TryGetValue(f, out int rank) ? rank : int.MaxValue)
            .ThenBy(f => run.Folders.TryGetValue(f, out var ff) && MairListMapping.IsTrash(ff.Name) ? 1 : 0)
            .ThenByDescending(f => run.Folders.TryGetValue(f, out var ff) ? Depth(run, ff) : 0)
            .ThenBy(f => f).First();
    }

    private async Task ImportItemsAsync(Run run, CancellationToken ct)
    {
        var cues = run.S.Cues.GroupBy(c => c.Item).ToDictionary(g => g.Key, g => g.ToList());
        var attrs = run.S.Attributes.GroupBy(a => a.Item).ToDictionary(g => g.Key, g => g.ToList());
        var restrictions = run.S.Restrictions.GroupBy(r => r.Item).ToDictionary(g => g.Key, g => g.First());
        int multi = 0;
        var seenHash = new Dictionary<string, long>(StringComparer.Ordinal);
        var dupOf = new Dictionary<long, long>();
        var batch = new List<(MlItem Src, MediaItem Row)>();
        RadioDbContext db = _db();
        try
        {
            db.ChangeTracker.AutoDetectChangesEnabled = false;
            var existingByHash = run.O.DryRun ? new Dictionary<string, long>() : await db.MediaItems.AsNoTracking().Where(m => m.StationId == run.O.StationId).Select(m => new { m.FilePathHash, m.Id }).ToDictionaryAsync(x => x.FilePathHash, x => x.Id, ct);
            int done = 0;
            foreach (var it in run.S.Items)
            {
                ct.ThrowIfCancellationRequested();
                var kind = KindForType(it.Type);
                string? path = PathFor(run, it, kind, out string? note);
                if (path is null) { run.R.Warn($"item #{it.Idx} « {it.Title} » ({it.Type}) : {note ?? "sans fichier"} : ignoré"); run.R.Add("elements ignores"); continue; }
                var folders = run.FoldersByItem.GetValueOrDefault(it.Idx) ?? new List<long>();
                if (folders.Count > 1) { multi++; if (multi <= 20) run.R.Warn($"item #{it.Idx} « {it.Title} » dans {folders.Count} dossiers ({string.Join(", ", folders.Select(f => run.Folders.GetValueOrDefault(f)?.Name ?? f.ToString()))}) : le premier dossier de rotation fait foi (les autres peuvent s'ajouter depuis le poste en catégories secondaires)"); }
                var primary = PrimaryFolder(run, it.Idx);
                if (primary is { } pf && run.KindByFolder.TryGetValue(pf, out var fk) && kind is ItemKind.Jingle or ItemKind.Other && fk is ItemKind.Sweeper or ItemKind.Id) kind = fk;

                string hash = RadioDbContext.HashPath(path);
                if (seenHash.TryGetValue(hash, out long firstItem))
                {
                    // Deux items mAirList sur le meme fichier : le premier fait foi, le second lui est rattache (as-run, campagnes, horloges).
                    run.R.Warn($"item #{it.Idx} « {it.Title} » : même fichier que l'item #{firstItem} ({path}) : fusionné avec lui");
                    run.R.Add("elements en doublon de fichier");
                    dupOf[it.Idx] = firstItem;
                    continue;
                }
                seenHash[hash] = it.Idx;
                MediaItem row;
                bool isNew = !existingByHash.TryGetValue(hash, out long existingId);
                if (isNew) { row = new MediaItem { StationId = run.O.StationId, FilePath = path, FilePathHash = hash, AddedAt = it.Created ?? DateTime.UtcNow }; run.R.Add("elements crees"); }
                else { row = await db.MediaItems.FirstAsync(m => m.Id == existingId, ct); run.R.Add("elements mis a jour"); }
                Fill(run, it, row, kind, primary, cues.GetValueOrDefault(it.Idx), attrs.GetValueOrDefault(it.Idx), restrictions.GetValueOrDefault(it.Idx), note);
                if (run.O.CheckFiles && !PlaylistEntryKinds.IsVirtual(kind))
                {
                    var fi = new FileInfo(path);
                    row.IsMissing = !fi.Exists;
                    if (fi.Exists) { row.FileSize = fi.Length; row.FileModifiedAt = fi.LastWriteTimeUtc; }
                    if (row.IsMissing) run.R.Add("fichiers absents");
                }
                if (isNew && !run.O.DryRun) db.MediaItems.Add(row);
                batch.Add((it, row));
                if (batch.Count >= 500) { await FlushAsync(); }
                done++;
            }
            await FlushAsync();
        }
        finally { db.Dispose(); }
        foreach (var (dup, first) in dupOf) if (run.MediaByItem.TryGetValue(first, out long id)) run.MediaByItem[dup] = id;
        if (multi > 0) run.R.Add("elements multi-dossiers", multi);
        if (!run.O.DryRun)
        {
            // Categories secondaires : une re-importation qui fait d'une categorie secondaire la principale retire la ligne (jamais les deux).
            using var clean = _db();
            int station = run.O.StationId;
            await clean.MediaItemCategories.Where(s => s.MediaItem!.StationId == station && s.MediaItem.CategoryId == s.CategoryId).ExecuteDeleteAsync(ct);
            // La nature d'une fiche a pu changer avec mAirList : ses categories secondaires d'une autre nature partent (meme regle que les gestes du poste).
            var withSecondary = await clean.MediaItemCategories.Where(s => s.MediaItem!.StationId == station).Select(s => s.MediaItemId).Distinct().ToListAsync(ct);
            int dropped = await MediaLibraryService.DropIncompatibleSecondaryAsync(clean, withSecondary, ct);
            if (dropped > 0) { run.R.Add("categories secondaires retirees (nature)", dropped); run.R.Warn($"{dropped} catégorie(s) secondaire(s) retirée(s) : la nature de la fiche venue de mAirList ne va plus avec elles"); }
        }

        async Task FlushAsync()
        {
            if (batch.Count == 0) return;
            if (!run.O.DryRun)
            {
                db.ChangeTracker.DetectChanges();
                await db.SaveChangesAsync(ct);
                foreach (var (src, row) in batch) run.MediaByItem[src.Idx] = row.Id;
                db.ChangeTracker.Clear();
                db.Dispose();
                db = _db();
                db.ChangeTracker.AutoDetectChangesEnabled = false;
            }
            batch.Clear();
        }
    }

    private static string? PathFor(Run run, MlItem it, ItemKind kind, out string? note)
    {
        note = null;
        if (kind == ItemKind.Command)
        {
            string? script = XmlValue(it.XmlData, "Filename");
            note = "script mAirList (.mls) non convertible : commande désactivée, à recréer en actions";
            return Radio.Automation.PlaylistEntry.CommandScheme + $"Log level=Warning message=\"Commande mAirList à convertir : {Path.GetFileName(script ?? it.Title)}\"";
        }
        if (kind == ItemKind.Stream)
        {
            string? url = it.XmlData is { } x ? Regex.Match(x, @"[a-z]+://[^<""\s]+", RegexOptions.IgnoreCase).Value : null;
            if (string.IsNullOrEmpty(url)) { note = "URL du flux absente de la base mAirList : flux désactivé, URL à renseigner"; return $"http://a-renseigner.invalid/{Slug(it.Title, 48).ToLowerInvariant()}"; }
            return url;
        }
        if (it.Storage is not { } st || string.IsNullOrWhiteSpace(it.Filename)) return null;
        if (!run.RootByStorage.TryGetValue(st, out var root)) { note = $"stockage #{st} inconnu"; return null; }
        return Combine(root, it.Filename.Replace('\\', '/'));
    }

    private static string? XmlValue(string? xml, string element)
    {
        if (string.IsNullOrEmpty(xml)) return null;
        try { return XDocument.Parse(xml).Descendants(element).FirstOrDefault()?.Value; } catch (Exception) { return null; }
    }

    private static void Fill(Run run, MlItem it, MediaItem row, ItemKind kind, long? primaryFolder, List<MlCue>? cues, List<MlAttribute>? attrs, MlRestriction? restriction, string? note)
    {
        row.Kind = kind;
        row.Title = Trunc(it.Title.Trim(), 256); row.Artist = Trunc(it.Artist.Trim(), 256);
        row.CategoryId = primaryFolder is { } pf && run.CategoryByFolder.TryGetValue(pf, out var cid) && cid > 0 ? cid : null;
        int totalMs = (int)Math.Round((it.TotalDuration ?? it.Duration ?? 0) * 1000);
        if (totalMs > 0) row.DurationMs = totalMs;
        row.IsEnabled = kind is not (ItemKind.Command or ItemKind.Stream) || note is null;
        row.GainOverrideDb = it.Amplification is { } g && Math.Abs(g) > 0.01 && Math.Abs(g) <= 24 ? Math.Round(g, 2) : null;
        row.UpdatedAt = DateTime.UtcNow;

        // Attributs libres → champs de la fiche ; le reste dans le commentaire.
        var extra = new List<string>();
        if (!string.IsNullOrWhiteSpace(it.Comment)) extra.Add(it.Comment.Trim());
        if (note is not null) extra.Add(note);
        if (attrs is not null)
        {
            foreach (var a in attrs)
            {
                string v = a.Value.Trim();
                if (v.Length == 0) continue;
                switch (a.Name.Trim().ToUpperInvariant())
                {
                    case "ANNÉE": case "ANNEE": case "DATE": if (row.Year is null && int.TryParse(v.Length >= 4 ? v[..4] : v, out int y) && y is >= 1900 and <= 2100) row.Year = y; break;
                    case "GENRE": row.Genre = Trunc(v, 64); break;
                    case "BPM": if (double.TryParse(v.Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out double bpm) && bpm is >= 20 and <= 400) row.Bpm = (int)Math.Round(bpm); break;
                    case "MOOD": row.Mood = Trunc(v, 32); break;
                    case "LANGUE": row.Language = Trunc(v, 8); break;
                    case "ISRC": row.Isrc = Trunc(v.Replace("-", "").ToUpperInvariant(), 16); break;
                    case "ALBUM": row.Album = Trunc(v, 256); break;
                    case "ALBUM ARTIST": case "ALBUMARTIST": row.AlbumArtist = Trunc(v, 256); break;
                    case "EDITEUR": case "ÉDITEUR": row.Publisher = Trunc(v, 128); break;
                    case "COPYRIGHT": case "LABEL": row.Label = Trunc(v, 128); break;
                    case "COMPOSITEUR": row.Composer = Trunc(v, 256); break;
                    case "LYRICIST": row.Author = Trunc(v, 256); break;
                    case "INITIALKEY": row.MusicalKey = Trunc(v, 8); break;
                    case "PISTE": case "ENCODER": case "LYRICS": case "TRACKTOTAL": case "WWW": case "COMMENT": break; // sans valeur pour l'antenne
                    default: extra.Add($"{a.Name.Trim()} : {v}"); break;
                }
            }
        }
        row.Comment = extra.Count == 0 ? null : Trunc(string.Join(" · ", extra), 1024);
        row.SearchText = RadioDbContext.NormalizeSearchText(row.Artist, row.Title, row.Album, row.AlbumArtist);

        // Marqueurs (secondes → ms). Les paires incoherentes sont abandonnees, pas corrigees.
        if (cues is not null)
        {
            int? Ms(string type) => cues.FirstOrDefault(c => string.Equals(c.Type, type, StringComparison.OrdinalIgnoreCase)) is { } c ? (int)Math.Round(c.Value * 1000) : null;
            int cueIn = Ms("CueIn") ?? 0;
            int? cueOut = Ms("CueOut");
            row.CueInMs = cueIn > 0 ? cueIn : null;
            row.CueOutMs = cueOut is { } co && co > cueIn ? co : null;
            int end = row.CueOutMs ?? row.DurationMs;
            int? Inside(int? v) => v is { } x && x > cueIn && x <= end ? x : null;
            row.SegueMs = Inside(Ms("StartNext"));
            row.IntroEndMs = Inside(Ms("Ramp1")); row.Intro2Ms = Inside(Ms("Ramp2")); row.Intro3Ms = Inside(Ms("Ramp3"));
            row.OutroStartMs = Inside(Ms("Outro"));
            int? hi = Inside(Ms("HookIn")), ho = Inside(Ms("HookOut"));
            if (hi is { } h1 && ho is { } h2 && h2 > h1) { row.HookInMs = h1; row.HookOutMs = h2; row.HookFadeMs = Inside(Ms("HookFade")) is { } hf && hf > h1 && hf < h2 ? hf : null; }
            if (Ms("FadeOut") is { } fo && fo > cueIn && fo < end) row.FadeOutMs = end - fo;
            if (Ms("FadeIn") is { } fi && fi > cueIn) row.FadeInMs = Math.Min(fi - cueIn, 30_000);
            int? li = Inside(Ms("LoopIn")), lo = Inside(Ms("LoopOut"));
            if (li is { } l1 && lo is { } l2 && l2 > l1 + 100) { row.LoopInMs = l1; row.LoopOutMs = l2; }
        }

        // Masque 168 h : mAirList commence au lundi 0 h, le notre au dimanche (System.DayOfWeek).
        row.WeekMask = null; row.DaypartHoursMask = 0; row.DaypartDaysMask = 0;
        if (restriction is not null)
        {
            if (restriction.Hours.Length == 168 && restriction.Hours.All(c => c is '0' or '1'))
            {
                var ours = new char[168];
                for (int w = 1; w <= 7; w++)
                    for (int h = 0; h < 24; h++) ours[(w % 7) * 24 + h] = restriction.Hours[(w - 1) * 24 + h];
                row.WeekMask = WeekMasks.Normalize(new string(ours));
                if (row.WeekMask is not null) run.R.Add("masques 168 h");
            }
            row.StartDate = restriction.NotBefore is { } nb ? DateTime.SpecifyKind(nb, DateTimeKind.Utc) : null;
            row.EndDate = restriction.NotAfter is { } na ? DateTime.SpecifyKind(na, DateTimeKind.Utc) : null;
        }
    }

    private static string Trunc(string s, int max) => s.Length <= max ? s : s[..max];

    // ------------------------------------------------------------------ regles

    private async Task ImportRulesAsync(Run run, SchedulingService sched, CancellationToken ct)
    {
        int Hours(string key, int fallback) => run.S.Config.FirstOrDefault(c => c.Name == key) is { } c && double.TryParse(c.Value, NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? (int)Math.Round(v * 60) : fallback;
        int Int(string key, int fallback) => run.S.Config.FirstOrDefault(c => c.Name == key) is { } c && int.TryParse(c.Value, out var v) ? v : fallback;
        var rules = await sched.GetRulesAsync(run.O.StationId, ct);
        rules = rules with
        {
            ArtistSeparationMin = Hours("ArtistSeparation", rules.ArtistSeparationMin),
            TitleSeparationMin = Hours("TitleSeparation", rules.TitleSeparationMin),
            TrackSeparationMin = Hours("TrackSeparation", rules.TrackSeparationMin),
            MaxPenalty = Int("MaxPenalty", rules.MaxPenalty) * 10,
            ArtistPenalty = Int("ArtistSeparationPenalty", 5) * 10,
            TitlePenalty = Int("TitleSeparationPenalty", 8) * 10,
            TrackPenalty = Int("TrackSeparationPenalty", 10) * 10,
        };
        await sched.SaveRulesAsync(run.O.StationId, rules, ct);
        run.R.Add("regles de station");

        // Surcharges par dossier (SchedulerSettingsOverride = on) appliquees a la categorie du dossier et a ses descendants sans surcharge propre.
        var byFolder = run.S.FolderConfig.GroupBy(f => f.Folder).ToDictionary(g => g.Key, g => g.ToDictionary(x => x.Name, x => x.Value, StringComparer.OrdinalIgnoreCase));
        var overridden = byFolder.Where(kv => kv.Value.TryGetValue("SchedulerSettingsOverride", out var on) && on.Equals("on", StringComparison.OrdinalIgnoreCase)).ToDictionary(kv => kv.Key, kv => kv.Value);
        foreach (var f in run.S.Folders)
        {
            var owner = FindOverride(run, f, overridden);
            if (owner is null || !run.CategoryByFolder.TryGetValue(f.Idx, out int catId)) continue;
            var cfg = overridden[owner.Value];
            int? H(string k) => cfg.TryGetValue(k, out var v) && double.TryParse(v, NumberStyles.Float, CultureInfo.InvariantCulture, out var d) ? (int)Math.Round(d * 60) : null;
            int? P(string k) => cfg.TryGetValue(k, out var v) && int.TryParse(v, out var i) ? i * 10 : null;
            await sched.SaveCategoryRuleAsync(new CategoryRuleDto(catId, H("TitleSeparation"), H("ArtistSeparation"), null, H("TrackSeparation"), null, P("MaxPenalty")), ct);
            run.R.Add("surcharges par categorie");
        }
    }

    private static long? FindOverride(Run run, MlFolder f, Dictionary<long, Dictionary<string, string>> overridden)
    {
        var cur = f;
        for (int guard = 0; guard < 32; guard++)
        {
            if (overridden.ContainsKey(cur.Idx)) return cur.Idx;
            if (cur.Parent is not { } p || !run.Folders.TryGetValue(p, out var parent)) return null;
            cur = parent;
        }
        return null;
    }

    // ------------------------------------------------------------------ listes d'ecran + evenements d'insertion

    private async Task ImportListsAsync(Run run, SchedulingService sched, CancellationToken ct)
    {
        var events = new EventService(_db, _log);
        int order = 1;
        foreach (var sp in run.S.Subplaylists.OrderBy(s => s.Idx))
        {
            // Code et minute : imposes par la correspondance (screens), sinon minute lue dans le nom (« Écran pub H15 » → ECRAN15, a H+15).
            var (code, minute, _) = run.M.ScreenFor(sp);
            var dto = await sched.SaveListAsync(new LogListDto(0, run.O.StationId, code, sp.Name.Trim(), minute, order++, sp.TargetDurationSec > 0 ? sp.TargetDurationSec * 1000 : null), ct);
            run.ListBySubplaylist[sp.Idx] = dto.Id;
            run.R.Add("listes d'ecran");
            if (minute is { } min)
            {
                // En suivant, sans heure fixe : l'ecran part a la fin du titre en cours, comme le conteneur mAirList place apres le bloc musical.
                var actions = new ActionList($"Écran {code}", new PlayoutAction[] { new InsertListAction(code, InsertPosition.Next, EntryTiming.Normal, 0) });
                await events.SaveEventAsync(new EventDto(0, run.O.StationId, $"Écran {code}", true, EventSchedule.Hourly(min.ToString(CultureInfo.InvariantCulture)).ToDto(), actions.ToXml(), null, null), "migration mAirList", ct);
                run.R.Add("evenements d'ecran");
            }
        }
    }

    // ------------------------------------------------------------------ sequences musicales (musictemplates)

    private async Task ImportSequencesAsync(Run run, SchedulingService sched, CancellationToken ct)
    {
        var existing = (await sched.GetTemplatesAsync(run.O.StationId, ct)).ToDictionary(t => t.Code, StringComparer.OrdinalIgnoreCase);
        foreach (var mt in run.S.MusicTemplates)
        {
            XDocument doc;
            try { doc = XDocument.Parse(mt.Xml); } catch (Exception ex) { run.R.Warn($"séquence « {mt.Name} » : XML illisible ({ex.Message})"); continue; }
            var slots = new List<MusicTemplateSlotDto>();
            foreach (var block in doc.Descendants("BlockConfig"))
            {
                int b = int.TryParse((string?)block.Attribute("Block"), out int bb) ? bb : 1;
                foreach (var item in block.Elements("BlockConfigItem"))
                {
                    string folderAttr = (string?)item.Attribute("Folder") ?? "";
                    if (long.TryParse(folderAttr, out long folder) && run.CategoryByFolder.TryGetValue(folder, out int cat))
                        slots.Add(new MusicTemplateSlotDto(0, slots.Count, run.Folders[folder].Name.Trim(), new PickSourceDto(cat, null, null, null, null, null, null, null), b));
                    else run.R.Warn($"séquence « {mt.Name} » bloc {b} : créneau « {folderAttr} » ({item.Element("Mode")?.Value ?? "?"}) non transposable, ignoré");
                }
            }
            if (slots.Count == 0) { run.R.Warn($"séquence « {mt.Name} » : aucun créneau, ignorée"); continue; }
            string code = Slug(mt.Name);
            var saved = await sched.SaveTemplateAsync(new MusicTemplateDto(existing.TryGetValue(code, out var prev) ? prev.Id : 0, run.O.StationId, code, mt.Name.Trim(), "Import mAirList", slots), ct);
            run.SequenceByTemplate[mt.Idx] = saved.Id;
            run.R.Add("sequences musicales");
        }
    }

    // ------------------------------------------------------------------ horloges (templates) et grille

    private async Task ImportClocksAndGridAsync(Run run, SchedulingService sched, CancellationToken ct)
    {
        var listOfTemplate = run.S.TemplateAssignments.GroupBy(a => a.Template).ToDictionary(g => g.Key, g => g.Select(a => a.Subplaylist).OrderBy(x => x).First());
        var existing = (await sched.GetClocksAsync(run.O.StationId, ct)).ToDictionary(c => c.Code, StringComparer.OrdinalIgnoreCase);
        var lists = await sched.GetListsAsync(run.O.StationId, ct);
        foreach (var t in run.S.Templates)
        {
            int listId = listOfTemplate.TryGetValue(t.Idx, out long sp) && run.ListBySubplaylist.TryGetValue(sp, out int lid) ? lid : 0;
            int? targetMs = lists.FirstOrDefault(l => l.Id == listId)?.TargetMs;
            var slots = ConvertTemplate(run, t, listId, targetMs);
            if (slots is null) continue;
            string code = Slug(t.Name);
            var dto = new ClockDto(existing.TryGetValue(code, out var ex) ? ex.Id : 0, run.O.StationId, code, t.Name.Trim(), listId == 0 ? "#4A90E2" : "#E74C3C", "Import mAirList", slots, listId);
            try { var saved = await sched.SaveClockAsync(dto, ct); run.ClockByTemplate[t.Idx] = saved.Id; run.R.Add("horloges"); }
            catch (ArgumentException ex2) { run.R.Warn($"horloge « {t.Name} » refusée : {ex2.Message}"); }
        }

        // Grille : Default → cases ; Special → signale (une exception datee ne se deduit pas d'une regle recurrente).
        var seqByCell = run.S.MusicTemplateAssignments.Where(a => a.Condition.Equals("Default", StringComparison.OrdinalIgnoreCase))
            .ToDictionary(a => (a.Subplaylist, a.Weekday, a.Hour), a => a.Template);
        var cells = new List<GridAssignmentDto>();
        foreach (var a in run.S.TemplateAssignments)
        {
            if (!a.Condition.Equals("Default", StringComparison.OrdinalIgnoreCase)) { run.R.Warn($"affectation « {a.Condition} » jour {a.Weekday} {a.Hour}h → modèle #{a.Template} : non reprise (à poser en exception de date si besoin)"); continue; }
            if (!run.ClockByTemplate.TryGetValue(a.Template, out int clockId)) { run.R.Warn($"case jour {a.Weekday} {a.Hour}h : modèle #{a.Template} sans horloge convertie"); continue; }
            int listId = a.Subplaylist == 0 ? 0 : run.ListBySubplaylist.GetValueOrDefault(a.Subplaylist, -1);
            if (listId < 0) { run.R.Warn($"case jour {a.Weekday} {a.Hour}h : sous-playlist #{a.Subplaylist} inconnue"); continue; }
            int? seq = seqByCell.TryGetValue((a.Subplaylist, a.Weekday, a.Hour), out long mt) && run.SequenceByTemplate.TryGetValue(mt, out int sid) ? sid : null;
            cells.Add(new GridAssignmentDto(a.Weekday % 7, a.Hour, clockId, GridRotation.Default, listId, seq));
        }
        if (cells.Count > 0) { await sched.SetGridAsync(run.O.StationId, cells, ct); run.R.Add("cases de grille", cells.Count); }
    }

    /// <summary>Un modele d'heure mAirList → creneaux d'horloge. Le temps « T » suit la structure pour placer les reperes et les cibles de remplissage.</summary>
    private List<ClockSlotDto>? ConvertTemplate(Run run, MlTemplate t, int listId, int? targetMs)
    {
        XDocument doc;
        try { doc = XDocument.Parse(t.Xml); } catch (Exception ex) { run.R.Warn($"horloge « {t.Name} » : XML illisible ({ex.Message})"); return null; }
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var slots = new List<ClockSlotDto>();
        int pos = 0;
        long tMs = 0;
        int screenEnd = listId != 0 ? (targetMs ?? 90_000) : HourTiming.HourMs;
        void Add(ClockSlotKind kind, string? label, PickSourceDto src, long? mediaId = null, int? templateId = null, int? fillUntil = null, int? maxItems = null, int block = 1, int timing = 0, int offset = 0)
        {
            slots.Add(new ClockSlotDto(0, pos++, kind, label, Math.Clamp(offset, 0, HourTiming.HourMs), timing, mediaId, templateId, src, fillUntil, maxItems, block));
        }
        foreach (var e in doc.Root!.Elements("DBTemplateItem"))
        {
            string cls = (string?)e.Attribute("Class") ?? "";
            double Sec(string a) => double.TryParse((string?)e.Attribute(a), NumberStyles.Float, CultureInfo.InvariantCulture, out var v) ? v : 0;
            int block = int.TryParse((string?)e.Attribute("Block"), out int bb) ? bb : 1;
            int timing = ((string?)e.Attribute("Timing") ?? "").Equals("Hard", StringComparison.OrdinalIgnoreCase) ? 1 : 2;
            switch (cls)
            {
                case "StartOfHour":
                    Add(ClockSlotKind.Marker, (string?)e.Attribute("ItemTitle"), none, timing: timing, offset: 0);
                    break;
                case "EndOfHour":
                    Add(ClockSlotKind.Marker, (string?)e.Attribute("ItemTitle"), none, timing: timing, offset: (int)Math.Min(HourTiming.HourMs, FixTimeMs((string?)e.Attribute("FixTime")) ?? HourTiming.HourMs));
                    break;
                case "Random":
                {
                    long folder = long.TryParse((string?)e.Attribute("Folder"), out var f) ? f : -1;
                    if (!run.CategoryByFolder.TryGetValue(folder, out int cat)) { run.R.Warn($"horloge « {t.Name} » : dossier #{folder} inconnu, créneau ignoré"); break; }
                    string label = run.Folders[folder].Name.Trim();
                    double dur = Sec("Duration");
                    if (dur > 0) { tMs += (long)(dur * 1000); Add(ClockSlotKind.Fill, label, new PickSourceDto(cat, null, null, null, null, null, null, null), fillUntil: (int)Math.Min(tMs, screenEnd)); }
                    else Add(ClockSlotKind.Pick, label, new PickSourceDto(cat, null, null, null, null, null, null, null));
                    break;
                }
                case "Specific":
                {
                    long item = long.TryParse((string?)e.Attribute("Item"), out var i) ? i : -1;
                    if (!run.MediaByItem.TryGetValue(item, out long mediaId)) { run.R.Warn($"horloge « {t.Name} » : élément fixe #{item} non importé, créneau ignoré"); break; }
                    // FixTime dans un ecran (« jingle de fermeture a 1:50 ») est cosmetique chez mAirList : chez nous un repere ferait attendre en silence. Garde seulement en liste principale.
                    var fix = listId == 0 ? FixTimeMs((string?)e.Attribute("FixTime")) : null;
                    string? title = run.Items.GetValueOrDefault(item)?.Title;
                    Add(ClockSlotKind.Item, title, none, mediaId: mediaId, timing: fix is null ? 0 : 2, offset: fix ?? 0);
                    double dur = Sec("Duration");
                    if (dur > 0 && (fix is null)) tMs += (long)(dur * 1000);
                    break;
                }
                case "MusicBlock":
                    tMs += (long)(Sec("Duration") * 1000);
                    Add(ClockSlotKind.Fill, $"Bloc {block}", none, fillUntil: (int)Math.Min(tMs, HourTiming.HourMs), block: block);
                    break;
                case "MusicFill":
                    Add(ClockSlotKind.Fill, $"Bloc {block} (fin d'heure)", none, block: block);
                    break;
                case "AllFromSubPlaylist":
                case "SubPlaylistContainer":
                {
                    // Ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : un creneau Ecran recopie ici les lignes de l'heure de l'ecran, comme
                    // le conteneur mAirList : enchaine, sans heure fixe ni repere (l'ecran suit le bloc musical ; un repere ferait attendre en
                    // silence si le bloc finit tot). Le compteur de temps garde la projection de l'ecran a sa minute (H+15, H+45) pour les bornes des
                    // blocs suivants. L'evenement InsertList de la liste reste : il n'insere pas un ecran deja integre.
                    long sp = long.TryParse((string?)e.Attribute("SubPlaylist"), out var s) ? s : 0;
                    var spl = run.S.Subplaylists.FirstOrDefault(x => x.Idx == sp);
                    int? minute = spl is not null ? run.M.ScreenFor(spl).Minute : null;
                    if (listId == 0 && run.ListBySubplaylist.TryGetValue(sp, out int screenList))
                        slots.Add(new ClockSlotDto(0, pos++, ClockSlotKind.ListInsert, spl?.Name.Trim(), 0, 0, null, null, none, null, null, 1, screenList));
                    else run.R.Warn($"horloge « {t.Name} » : écran (sous-playlist #{sp}) {(listId == 0 ? "sans liste importée" : "dans une horloge d'écran")}, seul son temps est réservé");
                    long projected = minute is { } mn ? mn * 60_000L : tMs;
                    tMs = Math.Max(tMs, projected) + (long)(Sec("Duration") * 1000);
                    break;
                }
                case "Advertising":
                    Add(ClockSlotKind.AdBreak, "Écran", none);
                    break;
                case "External":
                {
                    var hook = e.Descendants("PlaylistItem").FirstOrDefault(p => (string?)p.Attribute("Class") == "AutoHookContainer");
                    if (hook is null) { run.R.Warn($"horloge « {t.Name} » : élément External non reconnu, ignoré"); break; }
                    int count = int.TryParse(hook.Element("Count")?.Value, out int c) ? c : 1;
                    Add(ClockSlotKind.AutoHook, hook.Element("Title")?.Value ?? "Extraits à venir", none, maxItems: Math.Clamp(count, 1, 10));
                    break;
                }
                default:
                    run.R.Warn($"horloge « {t.Name} » : classe « {cls} » non prise en charge, créneau ignoré");
                    break;
            }
        }
        return slots.Count == 0 ? null : slots;
    }

    private static int? FixTimeMs(string? hhmmss)
    {
        if (string.IsNullOrEmpty(hhmmss)) return null;
        return TimeSpan.TryParseExact(hhmmss, @"hh\:mm\:ss", CultureInfo.InvariantCulture, out var ts) || TimeSpan.TryParse(hhmmss, CultureInfo.InvariantCulture, out ts) ? (int)ts.TotalMilliseconds : null;
    }

    // ------------------------------------------------------------------ campagnes

    private async Task ImportCampaignsAsync(Run run, SchedulingService sched, CancellationToken ct)
    {
        var existing = (await sched.GetCampaignsAsync(run.O.StationId, true, ct)).ToDictionary(c => c.Name, StringComparer.OrdinalIgnoreCase);
        var entries = run.S.CampaignEntries.GroupBy(e => (e.Item, e.Campaign)).ToDictionary(g => g.Key, g => g.ToList());
        foreach (var c in run.S.Campaigns)
        {
            if (!run.MediaByItem.TryGetValue(c.Item, out long mediaId)) { run.R.Warn($"campagne #{c.Campaign} : spot #{c.Item} non importé, ignorée"); continue; }
            var item = run.Items[c.Item];
            var start = DateOnly.FromDateTime(c.NotBefore ?? DateTime.Today);
            var end = DateOnly.FromDateTime(c.NotAfter ?? c.NotBefore ?? DateTime.Today);
            if (end < start) end = start;
            string name = string.IsNullOrWhiteSpace(c.Description) ? $"{item.Title} · {start:dd/MM/yyyy}" : c.Description.Trim();
            var slots = new List<AdCampaignSlotDto>();
            foreach (var e in entries.GetValueOrDefault((c.Item, c.Campaign)) ?? new List<MlCampaignEntry>())
            {
                if (!run.ListBySubplaylist.TryGetValue(e.Block, out int listId)) { run.R.Warn($"campagne « {name} » : écran (bloc) {e.Block} sans liste, passage ignoré"); continue; }
                slots.Add(new AdCampaignSlotDto(e.Weekday % 7, e.Hour, listId, 1));
            }
            var dto = new AdCampaignDto(existing.TryGetValue(name, out var ex) ? ex.Id : 0, run.O.StationId, name, string.IsNullOrWhiteSpace(item.Artist) ? null : item.Artist, mediaId, start, end, c.Priority, c.Enabled, "Import mAirList", slots);
            try { await sched.SaveCampaignAsync(dto, ct); run.R.Add("campagnes"); }
            catch (ArgumentException ex2) { run.R.Warn($"campagne « {name} » refusée : {ex2.Message}"); }
        }
    }

    // ------------------------------------------------------------------ as-run (playlistlog)

    private async Task ImportAsRunAsync(Run run, IMairListSource source, CancellationToken ct)
    {
        using (var db0 = _db())
        {
            if (await db0.AsRun.AnyAsync(a => a.StationId == run.O.StationId && a.Source == "mairlist", ct))
            {
                run.R.Warn("as-run : des lignes « mairlist » existent déjà pour cette station ; l'historique n'est pas réimporté (supprimer les lignes Source = mairlist pour recommencer)");
                return;
            }
        }
        var counts = new Dictionary<long, (int Count, DateTime LastUtc)>();
        var batch = new List<AsRunEntry>(2000);
        int total = 0, unknown = 0;
        var db = _db();
        db.ChangeTracker.AutoDetectChangesEnabled = false;
        try
        {
            await foreach (var l in source.PlayLogAsync(run.O.AsRunFromLocal, ct))
            {
                var local = DateTime.SpecifyKind(l.StartLocal, DateTimeKind.Unspecified);
                DateTime utc;
                try { utc = TimeZoneInfo.ConvertTimeToUtc(local, run.Tz); } catch (ArgumentException) { utc = DateTime.SpecifyKind(local.AddHours(-1), DateTimeKind.Utc); }
                long? mediaId = l.Item is { } it && run.MediaByItem.TryGetValue(it, out long mid) ? mid : null;
                var src = l.Item is { } it2 ? run.Items.GetValueOrDefault(it2) : null;
                if (mediaId is null) unknown++;
                int playedMs = (int)Math.Round((l.Duration ?? src?.Duration ?? 0) * 1000);
                batch.Add(new AsRunEntry
                {
                    StationId = run.O.StationId,
                    MediaItemId = mediaId,
                    Kind = src is null ? ItemKind.Other : KindForType(src.Type),
                    Title = Trunc(src?.Title ?? "", 256),
                    Artist = Trunc(src?.Artist ?? "", 256),
                    StartedAtUtc = utc,
                    EndedAtUtc = playedMs > 0 ? utc.AddMilliseconds(playedMs) : null,
                    PlayedMs = playedMs,
                    Source = "mairlist",
                    HolderName = Trunc(l.Studio ?? "", 128),
                    ClientKey = Trunc(l.UniqueId is { Length: > 0 } u ? "ml:" + u : $"ml:{l.StartLocal.Ticks}:{l.Item}", 160),
                    ReceivedAtUtc = utc,
                    ListenersStart = l.ListenersStart is { } ls && ls > 0 ? (int)ls : null,
                    ListenersEnd = l.ListenersStop is { } le && le > 0 ? (int)le : null,
                });
                if (mediaId is { } m) counts[m] = counts.TryGetValue(m, out var c) ? (c.Count + 1, utc > c.LastUtc ? utc : c.LastUtc) : (1, utc);
                total++;
                if (batch.Count >= 2000) await FlushAsync();
            }
            await FlushAsync();
        }
        finally { db.Dispose(); }
        run.R.Add("as-run importes", total);
        if (unknown > 0) run.R.Add("as-run sans element", unknown);

        // Compteurs de diffusion : memoire de separation du generateur des le premier jour.
        using var db2 = _db();
        db2.ChangeTracker.AutoDetectChangesEnabled = false;
        int updated = 0;
        foreach (var chunk in counts.Chunk(500))
        {
            var ids = chunk.Select(c => c.Key).ToList();
            var rows = await db2.MediaItems.Where(m => ids.Contains(m.Id)).ToListAsync(ct);
            foreach (var r in rows) { var (n, last) = counts[r.Id]; r.PlayCount = n; r.LastPlayedAt = last; db2.Entry(r).State = EntityState.Modified; updated++; }
            await db2.SaveChangesAsync(ct);
            db2.ChangeTracker.Clear();
        }
        run.R.Add("compteurs de diffusion", updated);

        async Task FlushAsync()
        {
            if (batch.Count == 0) return;
            db.AsRun.AddRange(batch);
            await db.SaveChangesAsync(ct);
            db.ChangeTracker.Clear();
            batch.Clear();
        }
    }
}

/// <summary>Types de lignes qui ne designent pas un fichier (jamais verifies sur disque).</summary>
public static class PlaylistEntryKinds
{
    public static bool IsVirtual(ItemKind k) => k is ItemKind.Command or ItemKind.Stream or ItemKind.Hook;
}
