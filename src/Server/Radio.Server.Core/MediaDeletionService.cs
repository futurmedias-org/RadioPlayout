using System.Xml.Linq;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core;

/// <summary>
/// Suppression definitive dans la mediatheque (contrat 1.24, complement ADR-0035 du 2026-11-07) : plus de corbeille, la fiche et son fichier partent en un seul
/// geste, partage par l'API et la ligne de commande.
/// <list type="bullet">
/// <item>Refus nommes, rien n'est ecrit pour l'element : a l'antenne, charge dans un deck ou a venir dans la playlist d'antenne (playlist en memoire de ce
/// processus et lignes en base), element fixe d'une horloge, spot d'une campagne (la cascade de la base supprimerait la campagne et sa preuve de passage), sur
/// le cartwall, insere par un evenement, un declencheur ou une liste d'actions, fichier que le serveur ne peut pas effacer.</item>
/// <item>Fichier : efface, sauf s'il sert a une autre fiche (une autre station), s'il est hors des dossiers de la mediatheque (racines de scan, voice tracks : le
/// serveur n'efface jamais ailleurs, et aucun scan ne le reprendra) ou s'il est deja absent ; flux, commandes et extraits a venir n'en ont pas. Il est d'abord
/// renomme a l'ecart : si l'ecriture en base echoue, il reprend sa place ; efface seulement apres.</item>
/// <item>Base, en une transaction : droits et duree recopies sur l'as-run (les releves les gardent), copies d'un
/// doublon promues, appartenance aux dossiers virtuels, fiche, une ligne d'audit par element (artiste, titre, chemin, sort du fichier).</item>
/// <item>Ensuite, les heures planifiees a venir : <see cref="SchedulingService.ReplaceDeletedItemsAsync"/>. L'as-run et les heures passees ou chargees ne
/// changent jamais.</item>
/// </list>
/// Sans <see cref="MediaDeleteRequest.Confirmed"/>, rien n'est ecrit : la reponse est l'apercu (question, refus, lignes des heures a venir touchees).
/// </summary>
public sealed class MediaDeletionService
{
    private const int Chunk = 1000;
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;
    private readonly IReadOnlyList<string> _extraRoots;
    private readonly Func<IReadOnlyList<PlaylistEntry>?>? _livePlaylist;
    private readonly Func<DateTime> _utcNow;

    /// <param name="extraRoots">Dossiers ou le serveur range des fichiers en plus des racines de scan (voice tracks).</param>
    /// <param name="livePlaylist">Playlist d'antenne de la station si ce processus la tient ; null sinon (seules les lignes en base font foi).</param>
    public MediaDeletionService(Func<RadioDbContext> db, ILogger? log = null, IEnumerable<string?>? extraRoots = null, Func<IReadOnlyList<PlaylistEntry>?>? livePlaylist = null, Func<DateTime>? utcNow = null)
    {
        _db = db;
        _log = log ?? NullLogger.Instance;
        _extraRoots = (extraRoots ?? Array.Empty<string?>()).Where(r => !string.IsNullOrWhiteSpace(r)).Select(r => r!).ToList();
        _livePlaylist = livePlaylist;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
    }

    private sealed record Target(long Id, string Title, string Artist, string FilePath, string FilePathHash, ItemKind Kind, int? CategoryId, string? Author, string? Composer,
        string? Publisher, string? Label, string? Isrc, int DurationMs)
    {
        public string Name => MediaDeleteRules.Label(Artist, Title);
    }

    private enum FilePlan { Delete, Missing, Shared, Outside, None }

    /// <param name="user">Compte qui supprime (audit) ; <paramref name="remote"/> : son adresse ; <paramref name="from"/> : son poste, note sur les heures modifiees.</param>
    public async Task<MediaDeleteResultDto> DeleteAsync(int stationId, MediaDeleteRequest request, string user, string? remote = null, string? from = null, CancellationToken ct = default)
    {
        var ids = (request.Ids ?? Array.Empty<long>()).Distinct().ToList();
        if (ids.Count == 0) throw new ArgumentException("Aucun élément à supprimer.");
        if (ids.Count > MediaDeleteRules.MaxItems) throw new ArgumentException($"{MediaDeleteRules.MaxItems} éléments au plus par suppression.");

        List<Target> targets;
        var refused = new Dictionary<long, string>();
        Dictionary<long, FilePlan> plans;
        var sharedWith = new Dictionary<long, string>();
        int futureLines;
        using (var db = _db())
        {
            targets = new List<Target>(ids.Count);
            foreach (var chunk in ids.Chunk(Chunk))
            {
                var list = chunk.ToList();
                targets.AddRange(await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && list.Contains(m.Id))
                    .Select(m => new Target(m.Id, m.Title, m.Artist, m.FilePath, m.FilePathHash, m.Kind, m.CategoryId, m.Author, m.Composer, m.Publisher, m.Label, m.Isrc, m.DurationMs))
                    .ToListAsync(ct));
            }
            targets = targets.OrderBy(t => ids.IndexOf(t.Id)).ToList();
            await RefusalsAsync(db, stationId, targets, refused, ct);
            plans = await FilePlansAsync(db, targets.Where(t => !refused.ContainsKey(t.Id)).ToList(), sharedWith, ct);
            futureLines = await FutureLinesAsync(db, stationId, targets.Where(t => !refused.ContainsKey(t.Id)).Select(t => t.Id).ToList(), ct);
        }
        int ignored = ids.Count - targets.Count;
        var deletable = targets.Where(t => !refused.ContainsKey(t.Id)).ToList();
        var refusals = targets.Where(t => refused.ContainsKey(t.Id)).Select(t => new MediaDeleteRefusalDto(t.Id, t.Name, refused[t.Id])).ToList();

        if (!request.Confirmed)
        {
            int kept = deletable.Count(t => plans[t.Id] is FilePlan.Shared or FilePlan.Outside);
            return new MediaDeleteResultDto(false, deletable.Count, ignored, refusals, Array.Empty<MediaDeletedDto>(), futureLines,
                ConfirmQuestion: deletable.Count == 0 ? null : MediaDeleteRules.Question(deletable.Count, deletable.Count == 1 ? deletable[0].Name : null),
                ConfirmDetail: deletable.Count == 0 ? null : MediaDeleteRules.Detail(deletable.Count, futureLines, refusals, kept));
        }

        // 1) Fichiers mis a l'ecart : un refus ici (droits, verrou) laisse l'element intact.
        var aside = new Dictionary<long, (string Original, string Aside)>();
        foreach (var t in deletable.ToList())
        {
            if (plans[t.Id] != FilePlan.Delete) continue;
            string asidePath = Path.Combine(Path.GetDirectoryName(t.FilePath) ?? "", $".{Path.GetFileName(t.FilePath)}.{Guid.NewGuid():N}.suppression");
            try
            {
                File.Move(t.FilePath, asidePath);
                aside[t.Id] = (t.FilePath, asidePath);
            }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                _log.LogWarning("Suppression de #{Id} {Name} refusée : fichier {Path} impossible à effacer ({Error})", t.Id, t.Name, t.FilePath, ex.Message);
                string why = ex is UnauthorizedAccessException ? "le serveur n'a pas le droit d'effacer son fichier" : "le serveur ne peut pas effacer son fichier (dossier en lecture seule ou fichier ouvert)";
                refused[t.Id] = why + " : rien n'a été supprimé (voyez les droits du dossier sur le serveur)";
                refusals.Add(new MediaDeleteRefusalDto(t.Id, t.Name, refused[t.Id]));
                deletable.Remove(t);
            }
        }

        // 2) Base, en une seule transaction ; en cas d'echec, les fichiers reprennent leur place.
        var promoted = new List<(long Id, string Original)>();
        var now = _utcNow();
        try
        {
            await using var sync = SyncBatch.Begin(_db);
            using var db = _db();
            promoted = await db.Database.CreateExecutionStrategy().ExecuteAsync(() => ApplyAsync(db, stationId, deletable, refusals, plans, user, remote, now, ct));
        }
        catch (Exception)
        {
            foreach (var (original, asidePath) in aside.Values)
            {
                try { File.Move(asidePath, original); }
                catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { _log.LogError("Fichier {Aside} non remis à sa place ({Path}) : {Error}", asidePath, original, ex.Message); }
            }
            throw;
        }

        // 3) Fichiers effaces pour de bon.
        var notes = new List<string>();
        var outcomes = new Dictionary<long, MediaFileOutcome>();
        foreach (var t in deletable)
        {
            outcomes[t.Id] = plans[t.Id] switch
            {
                FilePlan.Missing => MediaFileOutcome.AlreadyMissing,
                FilePlan.Shared => MediaFileOutcome.KeptShared,
                FilePlan.Outside => MediaFileOutcome.KeptOutside,
                FilePlan.None => MediaFileOutcome.NoFile,
                _ => MediaFileOutcome.Deleted,
            };
            if (!aside.TryGetValue(t.Id, out var a)) continue;
            try { File.Delete(a.Aside); }
            catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
            {
                outcomes[t.Id] = MediaFileOutcome.SetAside;
                notes.Add($"le fichier de « {t.Name} » n'a pas pu être effacé : renommé à l'écart, à effacer à la main sur le serveur");
                _log.LogWarning("Fichier de #{Id} mis à l'écart sous {Aside}, effacement impossible : {Error}", t.Id, a.Aside, ex.Message);
            }
        }
        foreach (var t in deletable)
        {
            if (outcomes[t.Id] == MediaFileOutcome.KeptShared) notes.Add($"fichier de « {t.Name} » gardé : il sert aussi à {sharedWith.GetValueOrDefault(t.Id, "une autre station")}");
            else if (outcomes[t.Id] == MediaFileOutcome.KeptOutside) notes.Add($"fichier de « {t.Name} » gardé : hors des dossiers de la médiathèque");
            _log.LogInformation("Médiathèque {Station} : #{Id} {Name} supprimé par {User} ({Path}, fichier {Outcome})", stationId, t.Id, t.Name, user, t.FilePath, outcomes[t.Id]);
        }
        foreach (var (id, original) in promoted) notes.Add($"une copie du même enregistrement (#{id}) reste dans la médiathèque et prend le relais de « {original} »");

        // 4) Heures planifiees a venir : nouveau tirage ou ligne retiree.
        int replaced = 0, removed = 0;
        if (deletable.Count > 0)
        {
            try
            {
                var report = await new SchedulingService(_db, _log).ReplaceDeletedItemsAsync(stationId, deletable.ToDictionary(t => t.Id, t => t.CategoryId), now, user, from, ct);
                replaced = report.Replaced;
                removed = report.Removed;
                notes.AddRange(report.Problems.Select(p => "heure non mise à jour, à regénérer : " + p));
            }
            catch (Exception ex) when (ex is InvalidOperationException or ArgumentException or DbUpdateException)
            {
                notes.Add("heures à venir non mises à jour, à regénérer : " + ex.Message);
                _log.LogWarning("Suppression dans la médiathèque : heures à venir non mises à jour : {Error}", ex.Message);
            }
        }

        var deleted = deletable.Select(t => new MediaDeletedDto(t.Id, t.Name, t.FilePath, outcomes[t.Id])).ToList();
        return new MediaDeleteResultDto(true, deleted.Count, ignored, refusals, deleted, futureLines, replaced, removed, notes.Take(20).ToList());
    }

    private static async Task<List<(long Id, string Original)>> ApplyAsync(RadioDbContext db, int stationId, List<Target> deletable, List<MediaDeleteRefusalDto> refusals,
        Dictionary<long, FilePlan> plans, string user, string? remote, DateTime now, CancellationToken ct)
    {
        db.ChangeTracker.Clear();
        await using var tx = await db.Database.BeginTransactionAsync(ct);
        var promoted = new List<(long Id, string Original)>();
        var byId = deletable.ToDictionary(t => t.Id);
        foreach (var chunk in deletable.Select(t => t.Id).Chunk(Chunk))
        {
            var list = chunk.ToList();
            // Jamais de campagne supprimee en silence par la cascade de la base, meme si elle est apparue depuis l'apercu.
            if (await db.AdCampaigns.AnyAsync(c => list.Contains(c.MediaItemId), ct))
                throw new InvalidOperationException("Une campagne publicitaire vient d'être créée sur un de ces spots : rien n'a été supprimé, recommencez.");

            // Releves de droits : l'as-run garde ce que la fiche disait (le titre et l'artiste y sont deja).
            var aired = await db.AsRun.AsNoTracking().Where(a => a.StationId == stationId && a.MediaItemId != null && list.Contains(a.MediaItemId.Value))
                .Select(a => new { a.Id, MediaItemId = a.MediaItemId!.Value }).ToListAsync(ct);
            foreach (var group in aired.GroupBy(a => a.MediaItemId))
            {
                var t = byId[group.Key];
                foreach (var rows in group.Select(a => a.Id).Chunk(Chunk))
                {
                    var rowIds = rows.ToList();
                    await db.AsRun.Where(a => rowIds.Contains(a.Id)).ExecuteUpdateAsync(s => s
                        .SetProperty(a => a.Author, t.Author).SetProperty(a => a.Composer, t.Composer).SetProperty(a => a.Publisher, t.Publisher)
                        .SetProperty(a => a.Label, t.Label).SetProperty(a => a.Isrc, t.Isrc).SetProperty(a => a.ItemDurationMs, t.DurationMs), ct);
                }
            }

            // Copies d'un doublon : la premiere devient l'original, comme le ferait un nouveau scan.
            var copies = await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && m.DuplicateOfId != null && list.Contains(m.DuplicateOfId.Value) && !list.Contains(m.Id))
                .Select(m => new { m.Id, Original = m.DuplicateOfId!.Value }).ToListAsync(ct);
            if (copies.Count > 0)
            {
                var copyIds = copies.Select(c => c.Id).ToList();
                await db.MediaItems.Where(m => copyIds.Contains(m.Id)).ExecuteUpdateAsync(s => s.SetProperty(m => m.DuplicateOfId, (long?)null).SetProperty(m => m.UpdatedAt, now), ct);
                promoted.AddRange(copies.Select(c => (c.Id, byId[c.Original].Name)));
            }
            await db.VirtualFolderItems.Where(v => list.Contains(v.MediaItemId)).ExecuteDeleteAsync(ct);
            await db.MediaItemCategories.Where(s => list.Contains(s.MediaItemId)).ExecuteDeleteAsync(ct); // categories secondaires
            await db.MediaItems.Where(m => m.StationId == stationId && list.Contains(m.Id)).ExecuteDeleteAsync(ct);
        }
        foreach (var t in deletable)
            db.Audit.Add(new AuditRow
            {
                AtUtc = now,
                User = Trunc(user, 64),
                Action = "media.delete",
                StationId = stationId,
                RemoteAddress = remote,
                Success = true,
                Details = Trunc($"#{t.Id} {t.Name} · {t.FilePath} · {FileText(plans[t.Id])}", 2048)
            });
        foreach (var r in refusals)
            db.Audit.Add(new AuditRow
            {
                AtUtc = now,
                User = Trunc(user, 64),
                Action = "media.delete",
                StationId = stationId,
                RemoteAddress = remote,
                Success = false,
                Details = Trunc($"#{r.Id} {r.Label} · refusé : {r.Reason}", 2048)
            });
        await db.SaveChangesAsync(ct);
        if (deletable.Count > 0) await SyncVersionStore.MarkChangedAsync(db, stationId, new[] { SyncDomains.Media }, ct);
        await tx.CommitAsync(ct);
        return promoted;
    }

    private static string FileText(FilePlan plan) => plan switch
    {
        FilePlan.Delete => "fichier supprimé",
        FilePlan.Missing => "fichier déjà absent",
        FilePlan.Shared => "fichier gardé (il sert à une autre fiche)",
        FilePlan.Outside => "fichier gardé (hors des dossiers de la médiathèque)",
        _ => "sans fichier",
    };

    private static string Trunc(string s, int max) => s.Length > max ? s[..max] : s;

    // ------------------------------------------------------------------ refus

    /// <summary>Ce qui empeche de supprimer, element par element ; la premiere raison trouvee suffit (l'antenne d'abord).</summary>
    private async Task RefusalsAsync(RadioDbContext db, int stationId, List<Target> targets, Dictionary<long, string> refused, CancellationToken ct)
    {
        if (targets.Count == 0) return;
        var ids = targets.Select(t => t.Id).ToHashSet();
        void Refuse(long id, string reason) => refused.TryAdd(id, reason);

        // Playlist d'antenne : en memoire si ce processus la tient (la base est ecrite en differe), et en base (une antenne tenue ailleurs).
        var states = new Dictionary<long, int>();
        void Note(long? id, int status, bool overlay)
        {
            if (id is not { } v || !ids.Contains(v)) return;
            int rank = overlay ? -1 : status; // -1 : voix posee
            if (!states.TryGetValue(v, out var was) || rank > was) states[v] = rank;
        }
        foreach (var e in _livePlaylist?.Invoke() ?? Array.Empty<PlaylistEntry>())
        {
            if (e.Status is not (EntryStatus.Queued or EntryStatus.Loaded or EntryStatus.Playing)) continue;
            Note(e.MediaItemId, (int)e.Status, false);
            Note(e.Overlay?.MediaItemId, (int)e.Status, true);
        }
        foreach (var chunk in ids.Chunk(Chunk))
        {
            var list = chunk.ToList();
            var rows = await db.PlaylistEntries.AsNoTracking()
                .Where(p => p.StationId == stationId && p.Status < 3 && ((p.MediaItemId != null && list.Contains(p.MediaItemId.Value)) || (p.OverlayMediaItemId != null && list.Contains(p.OverlayMediaItemId.Value))))
                .Select(p => new { p.MediaItemId, p.OverlayMediaItemId, p.Status }).ToListAsync(ct);
            foreach (var r in rows) { Note(r.MediaItemId, r.Status, false); Note(r.OverlayMediaItemId, r.Status, true); }
        }
        foreach (var (id, rank) in states)
            Refuse(id, rank switch
            {
                (int)EntryStatus.Playing => "est à l'antenne : attendez la fin de sa diffusion",
                (int)EntryStatus.Loaded => "est chargé dans un deck : retirez-le de la playlist d'abord",
                (int)EntryStatus.Queued => "est à venir dans la playlist d'antenne : retirez-le de la playlist d'abord",
                _ => "est une voix posée dans la playlist d'antenne : retirez la voix d'abord",
            });

        foreach (var chunk in ids.Chunk(Chunk))
        {
            var list = chunk.ToList();
            // Element fixe d'une horloge : chaque heure generee le reprendrait.
            var slots = await db.ClockSlots.AsNoTracking().Where(s => s.MediaItemId != null && list.Contains(s.MediaItemId.Value))
                .Join(db.Clocks.AsNoTracking().Where(c => c.StationId == stationId), s => s.ClockId, c => c.Id, (s, c) => new { Id = s.MediaItemId!.Value, c.Code }).ToListAsync(ct);
            // Element fixe d'un cas d'un creneau Condition (contrat 1.30) : pareil, aux heures ou ce cas vaut.
            slots.AddRange(await (from b in db.ClockSlotBranches.AsNoTracking()
                                  join s in db.ClockSlots.AsNoTracking() on b.ClockSlotId equals s.Id
                                  join c in db.Clocks.AsNoTracking() on s.ClockId equals c.Id
                                  where c.StationId == stationId && b.MediaItemId != null && list.Contains(b.MediaItemId.Value)
                                  select new { Id = b.MediaItemId!.Value, c.Code }).ToListAsync(ct));
            foreach (var g in slots.GroupBy(s => s.Id))
            {
                var codes = g.Select(s => s.Code).Distinct().OrderBy(c => c, StringComparer.Ordinal).ToList();
                Refuse(g.Key, $"est un élément fixe {(codes.Count == 1 ? "de l'horloge" : "des horloges")} {string.Join(", ", codes)} : changez ce créneau d'abord");
            }
            // Spot d'une campagne : la base supprimerait la campagne, ses reservations et sa preuve de passage avec lui.
            var campaigns = await db.AdCampaigns.AsNoTracking().Where(c => c.StationId == stationId && list.Contains(c.MediaItemId)).Select(c => new { c.MediaItemId, c.Name }).ToListAsync(ct);
            foreach (var g in campaigns.GroupBy(c => c.MediaItemId))
            {
                var names = g.Select(c => $"« {c.Name} »").Distinct().ToList();
                Refuse(g.Key, $"est le spot de {(names.Count == 1 ? "la campagne " + names[0] : "des campagnes " + string.Join(", ", names))} : changez son spot ou supprimez la campagne d'abord (sa preuve de passage en dépend)");
            }
        }

        // Cartwall de la station.
        var cartwall = await db.CartwallLayouts.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct);
        if (cartwall is not null)
        {
            CartwallLayout? layout = null;
            try { layout = CartwallLayout.FromJson(cartwall.Json); }
            catch (Exception ex) when (ex is InvalidDataException or System.Text.Json.JsonException) { _log.LogWarning("Cartwall de la station {Station} illisible : {Error}", stationId, ex.Message); }
            foreach (var page in layout?.Pages ?? new List<CartPage>())
                foreach (var cell in page.Cells)
                    if (cell.MediaItemId is { } mid && ids.Contains(mid))
                        Refuse(mid, $"est sur le cartwall (page « {page.Name} », touche {cell.Index + 1}) : videz ce cart d'abord");
        }

        // Evenements, declencheurs et listes d'actions qui l'inserent par son numero.
        var actions = new List<(string Owner, string Xml)>();
        actions.AddRange((await db.Events.AsNoTracking().Where(e => e.StationId == stationId).Select(e => new { e.Name, e.ActionsXml }).ToListAsync(ct)).Select(e => ($"l'événement « {e.Name} »", e.ActionsXml)));
        actions.AddRange((await db.TriggerBindings.AsNoTracking().Where(b => b.StationId == stationId).Select(b => new { b.Name, b.Key, b.ActionsXml }).ToListAsync(ct))
            .Select(b => ($"le déclencheur « {(string.IsNullOrWhiteSpace(b.Name) ? b.Key : b.Name)} »", b.ActionsXml)));
        actions.AddRange((await db.ActionLists.AsNoTracking().Where(l => l.StationId == stationId).Select(l => new { l.Name, l.Xml }).ToListAsync(ct)).Select(l => ($"la liste d'actions « {l.Name} »", l.Xml)));
        foreach (var (owner, xml) in actions)
            foreach (long mid in InsertedIds(xml).Where(ids.Contains))
                Refuse(mid, $"est inséré par {owner} : changez cette action d'abord");
    }

    /// <summary>Numeros d'elements cites par une liste d'actions (attribut mediaItemId), sans dependre de la forme exacte de chaque action.</summary>
    private static IEnumerable<long> InsertedIds(string? xml)
    {
        if (string.IsNullOrWhiteSpace(xml)) return Array.Empty<long>();
        try
        {
            return XDocument.Parse(xml).Descendants().Select(e => (string?)e.Attribute("mediaItemId"))
                .Select(v => long.TryParse(v, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out long id) ? id : 0).Where(id => id > 0).ToList();
        }
        catch (System.Xml.XmlException) { return Array.Empty<long>(); }
    }

    // ------------------------------------------------------------------ fichiers et heures a venir

    private async Task<Dictionary<long, FilePlan>> FilePlansAsync(RadioDbContext db, List<Target> targets, Dictionary<long, string> sharedWith, CancellationToken ct)
    {
        var plans = new Dictionary<long, FilePlan>();
        if (targets.Count == 0) return plans;
        var roots = (await db.ScanRoots.AsNoTracking().Select(r => r.Path).ToListAsync(ct)).Concat(_extraRoots).Select(RootPrefix).Where(r => r is not null).Select(r => r!).Distinct().ToList();
        var ids = targets.Select(t => t.Id).ToList();
        var shared = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var chunk in targets.Where(t => t.FilePathHash.Length > 0).Select(t => t.FilePathHash).Distinct().Chunk(Chunk))
        {
            var hashes = chunk.ToList();
            var others = await db.MediaItems.AsNoTracking().Where(m => hashes.Contains(m.FilePathHash) && !ids.Contains(m.Id))
                .Select(m => new { m.FilePathHash, Station = m.Station!.Code }).ToListAsync(ct);
            foreach (var o in others) shared.TryAdd(o.FilePathHash, "la station " + o.Station);
        }
        foreach (var t in targets)
        {
            if (!HasFile(t)) plans[t.Id] = FilePlan.None;
            else if (t.FilePathHash.Length > 0 && shared.TryGetValue(t.FilePathHash, out var other)) { plans[t.Id] = FilePlan.Shared; sharedWith[t.Id] = other; }
            else if (!File.Exists(t.FilePath)) plans[t.Id] = FilePlan.Missing;
            else if (!IsUnder(t.FilePath, roots)) plans[t.Id] = FilePlan.Outside;
            else plans[t.Id] = FilePlan.Delete;
        }
        return plans;
    }

    /// <summary>Un fichier local : ni flux (adresse), ni commande, ni montage d'extraits rendu a la volee.</summary>
    private static bool HasFile(Target t)
        => t.Kind is not (ItemKind.Stream or ItemKind.Command or ItemKind.Hook) && !string.IsNullOrWhiteSpace(t.FilePath) && !t.FilePath.Contains("://", StringComparison.Ordinal)
           && !t.FilePath.StartsWith(PlaylistEntry.CommandScheme, StringComparison.Ordinal) && !t.FilePath.StartsWith(PlaylistEntry.HookScheme, StringComparison.Ordinal)
           && Path.IsPathFullyQualified(t.FilePath);

    private static string? RootPrefix(string? root)
    {
        if (string.IsNullOrWhiteSpace(root)) return null;
        try
        {
            string full = Path.GetFullPath(root);
            return full.EndsWith(Path.DirectorySeparatorChar) ? full : full + Path.DirectorySeparatorChar;
        }
        catch (Exception ex) when (ex is ArgumentException or NotSupportedException or PathTooLongException) { return null; }
    }

    private static bool IsUnder(string path, IReadOnlyList<string> roots)
    {
        string full;
        try { full = Path.GetFullPath(path); }
        catch (Exception ex) when (ex is ArgumentException or NotSupportedException or PathTooLongException) { return false; }
        var cmp = OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
        return roots.Any(r => full.StartsWith(r, cmp));
    }

    /// <summary>Lignes des heures planifiees a venir, non chargees, qui programment ces elements (lignes et voix posees ; les copies d'un ecran integre suivent leur ecran).</summary>
    private async Task<int> FutureLinesAsync(RadioDbContext db, int stationId, List<long> ids, CancellationToken ct)
    {
        if (ids.Count == 0) return 0;
        var floor = GridResolver.FloorHour(_utcNow());
        int count = 0;
        foreach (var chunk in ids.Chunk(Chunk))
        {
            var list = chunk.ToList();
            count += await db.LogEntries.AsNoTracking().CountAsync(e => e.StationId == stationId && e.ScreenListId == null
                && ((e.MediaItemId != null && list.Contains(e.MediaItemId.Value)) || (e.OverlayMediaItemId != null && list.Contains(e.OverlayMediaItemId.Value)))
                && e.LogHour!.State != 1 && e.LogHour.HourStartUtc >= floor, ct);
        }
        return count;
    }
}
