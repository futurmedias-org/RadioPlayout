using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Actions;

/// <summary>
/// Effets des actions cote serveur : playlist et automation de <see cref="StationPlayoutService"/>, mediatheque en base.
/// Positions : Top = premier element en attente (le prochain a partir), Next = juste apres celui-ci, End = fin.
/// Le cartwall n'existe pas sur le serveur headless : TriggerCart / StopCarts sont journalises, pas executes.
/// </summary>
public sealed class ServerActionHost : IActionHost
{
    private readonly StationPlayoutService _service;
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;
    private readonly Random _rng = new();

    public ServerActionHost(StationPlayoutService service, Func<RadioDbContext> db, ILogger? log = null)
    {
        _service = service;
        _db = db;
        _log = log ?? NullLogger.Instance;
    }

    private Playlist Playlist => _service.Store.Playlist;

    public Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
        => InsertMediaAsync(mediaItemId, filePath, position, timing, fixedTimeUtc, EntryOrigin.Other, ct);

    /// <summary>
    /// Comme l'action InsertMedia, avec l'origine de la ligne : <see cref="EntryOrigin.Manual"/> pour une insertion depuis un poste
    /// (commande Insert de l'API), qui passe apres l'heure fixe si elle n'a pas eu le temps de partir avant (complement ADR-0011).
    /// </summary>
    public async Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, EntryOrigin origin, CancellationToken ct)
        => Insert(await BuildEntryAsync(mediaItemId, filePath, timing, fixedTimeUtc, origin, ct), position);

    /// <summary>Ligne a inserer : extraits a venir, commande, fichier hors mediatheque, ou element de la mediatheque (note « action »).</summary>
    private async Task<PlaylistEntry> BuildEntryAsync(long? mediaItemId, string? filePath, EntryTiming timing, DateTime? fixedTimeUtc, EntryOrigin origin, CancellationToken ct)
    {
        if (mediaItemId is null && filePath is { } hookPath && hookPath.StartsWith(PlaylistEntry.HookScheme, StringComparison.Ordinal))
        {
            // « Extraits à venir » (ADR-0029) : element a rendre par l'automation au prechargement, jamais un fichier de la mediatheque.
            var hook = PlaylistEntry.HookPlaceholder(int.TryParse(hookPath.AsSpan(PlaylistEntry.HookScheme.Length), out int n) ? n : 3);
            hook.Timing = timing; hook.FixedTimeUtc = fixedTimeUtc; hook.Note = "action"; hook.Origin = origin;
            return hook;
        }
        if (mediaItemId is null && filePath is { } cmdPath && cmdPath.StartsWith(PlaylistEntry.CommandScheme, StringComparison.Ordinal))
        {
            // « Commande » (ADR-0030) : texte d'actions execute quand son tour vient ; jamais un fichier.
            var command = PlaylistEntry.CommandEntry(cmdPath[PlaylistEntry.CommandScheme.Length..]);
            command.Timing = timing; command.FixedTimeUtc = fixedTimeUtc; command.Note = "action"; command.Origin = origin;
            return command;
        }
        using var db = _db();
        MediaItem? item = null;
        if (mediaItemId is { } id) item = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.Id == id && m.StationId == _service.StationId, ct);
        else if (!string.IsNullOrEmpty(filePath))
        {
            string hash = RadioDbContext.HashPath(filePath);
            item = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.StationId == _service.StationId && m.FilePathHash == hash, ct);
        }
        if (item is null)
        {
            if (string.IsNullOrEmpty(filePath)) throw new InvalidOperationException($"élément #{mediaItemId} introuvable dans la médiathèque de la station");
            // Fichier hors mediatheque : insere tel quel (marqueurs par defaut), l'automation le decodera.
            var loose = PlaylistEntry.IsUrlPath(filePath) ? PlaylistEntry.StreamEntry(filePath) : new PlaylistEntry { Kind = ItemKind.Other, Title = System.IO.Path.GetFileNameWithoutExtension(filePath), FilePath = filePath };
            loose.Timing = timing; loose.FixedTimeUtc = fixedTimeUtc; loose.Note = "action"; loose.Origin = origin;
            return loose;
        }
        if (item.IsMissing) throw new InvalidOperationException($"fichier manquant : {item.FilePath}");
        var entry = PlaylistStore.FromMedia(item, timing, fixedTimeUtc);
        entry.Note = "action";
        entry.Origin = origin;
        return entry;
    }

    /// <summary>
    /// <see cref="IActionHost.InsertMediaAtAsync"/> : insertion a la main a un index, <b>sans les gardes du direct</b>. Plus appelee par la
    /// telecommande depuis le 2026-11-15 (la commande Insert passe par <see cref="InsertByOperatorAsync"/>) ; gardee pour l'interface partagee
    /// avec le poste et pour les tests. Un nouvel appelant d'operateur doit passer par <see cref="InsertByOperatorAsync"/>.
    /// </summary>
    public async Task InsertMediaAtAsync(long mediaItemId, int index, CancellationToken ct)
    {
        var entry = await MediaEntryAsync(mediaItemId, ct);
        // Jamais avant la premiere ligne en attente : ce qui est passe ou a l'antenne ne bouge pas.
        int target = Playlist.With(list => { int first = list.FindIndex(e => e.IsPending); return first < 0 ? list.Count : Math.Clamp(index, first, list.Count); });
        Playlist.Insert(target, entry);
    }

    private async Task<PlaylistEntry> MediaEntryAsync(long mediaItemId, CancellationToken ct)
    {
        using var db = _db();
        var item = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.Id == mediaItemId && m.StationId == _service.StationId, ct)
            ?? throw new InvalidOperationException($"élément #{mediaItemId} introuvable dans la médiathèque de la station");
        if (item.IsMissing) throw new InvalidOperationException($"fichier manquant : {item.FilePath}");
        var entry = PlaylistStore.FromMedia(item, EntryTiming.Normal, null);
        entry.Note = "médiathèque";
        entry.Origin = EntryOrigin.Manual;
        return entry;
    }

    /// <summary>
    /// Insertion d'un operateur (commande Insert de la telecommande, complement ADR-0008 du 2026-11-15) : a l'index donne (element de la
    /// mediatheque) ou a la position (Top, Next, End), jugee et inseree sous le verrou de la playlist par <see cref="PlaylistEditRules"/> :
    /// jamais devant une ligne qui part, ni au milieu d'un ecran, ni juste devant une heure fixe imminente (l'index est recale apres).
    /// Les insertions des listes d'actions et de l'automation ne passent pas par ici. <paramref name="context"/> est lu apres la lecture de
    /// l'element en base, juste avant l'insertion : l'etat de l'antenne juge est celui de l'instant ou la ligne entre.
    /// </summary>
    public async Task<PlaylistEditVerdict> InsertByOperatorAsync(long? mediaItemId, string? filePath, int? index, InsertPosition position, Func<PlaylistEditContext> context, CancellationToken ct)
    {
        var entry = index is not null && mediaItemId is { } media
            ? await MediaEntryAsync(media, ct)
            : await BuildEntryAsync(mediaItemId, filePath, EntryTiming.Normal, null, EntryOrigin.Manual, ct);
        var (verdict, _) = PlaylistEditRules.ApplyInsert(Playlist, entry, list => index is { } i && mediaItemId is not null ? i : PositionIndex(list, position), context());
        return verdict;
    }

    /// <summary>Index des positions d'insertion : Top = premier element en attente, Next = juste apres lui, End = fin.</summary>
    private static int PositionIndex(IReadOnlyList<PlaylistEntry> list, InsertPosition position)
    {
        if (position == InsertPosition.End) return list.Count;
        int first = -1;
        for (int i = 0; i < list.Count; i++) if (list[i].IsPending) { first = i; break; }
        if (first < 0) return list.Count;
        return position == InsertPosition.Top ? first : Math.Min(first + 1, list.Count);
    }

    /// <summary>
    /// Candidats d'une source (categorie avec sous-categories et / ou dossier virtuel avec sous-arbre), les moins recemment diffuses
    /// d'abord, sans ceux deja en attente dans la playlist. Sans source : toute la mediatheque. Pour l'action InsertFromSource ; le
    /// secours et les bouche-trous ont leur propre tirage depuis le 2026-09-29 (Health.AirFillService). Null = dossier virtuel inconnu.
    /// </summary>
    private async Task<List<MediaItem>?> SourcePoolAsync(int? categoryId, int? virtualFolderId, int size, CancellationToken ct)
    {
        using var db = _db();
        var q = db.MediaItems.AsNoTracking().Where(m => m.StationId == _service.StationId && !m.IsMissing && m.IsEnabled && m.DuplicateOfId == null);
        if (categoryId is { } cat)
        {
            var cats = await db.Categories.Where(c => c.StationId == _service.StationId && (c.Id == cat || c.ParentId == cat)).Select(c => c.Id).ToListAsync(ct);
            // Categories secondaires comprises : la categorie tire aussi les titres qui y sont en secondaire.
            q = q.Where(m => (m.CategoryId != null && cats.Contains(m.CategoryId.Value)) || m.SecondaryCategories.Any(s => cats.Contains(s.CategoryId)));
        }
        if (virtualFolderId is { } folder)
        {
            var root = await db.VirtualFolders.AsNoTracking().FirstOrDefaultAsync(f => f.Id == folder && f.StationId == _service.StationId, ct);
            if (root is null) return null;
            string prefix = root.Path.TrimEnd('/') + "/";
            var folders = await db.VirtualFolders.Where(f => f.StationId == _service.StationId && (f.Id == folder || f.Path.StartsWith(prefix))).Select(f => f.Id).ToListAsync(ct);
            q = q.Where(m => m.Folders.Any(x => folders.Contains(x.VirtualFolderId)));
        }
        // Les moins recemment diffuses d'abord, tirage dans une fenetre : meme esprit que la programmation, sans l'historique complet.
        var pool = await q.OrderBy(m => m.LastPlayedAt).ThenBy(m => m.Id).Take(size).ToListAsync(ct);
        var recent = Playlist.Snapshot().Where(e => e.IsPending && e.MediaItemId is not null).Select(e => e.MediaItemId!.Value).ToHashSet();
        pool.RemoveAll(m => recent.Contains(m.Id));
        return pool;
    }

    public async Task<int> InsertFromSourceAsync(int? categoryId, int? virtualFolderId, int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
    {
        var pool = await SourcePoolAsync(categoryId, virtualFolderId, Math.Max(20, count * 5), ct);
        if (pool is null) return 0;
        int inserted = 0;
        int insertAt = -1;
        while (inserted < count && pool.Count > 0)
        {
            var m = pool[_rng.Next(pool.Count)];
            pool.Remove(m);
            var entry = PlaylistStore.FromMedia(m, inserted == 0 ? timing : EntryTiming.Normal, inserted == 0 ? fixedTimeUtc : null);
            entry.Note = "action";
            if (position == InsertPosition.End) Playlist.Append(entry);
            else
            {
                if (insertAt < 0) insertAt = IndexFor(position);
                Playlist.Insert(insertAt++, entry);
            }
            inserted++;
        }
        return inserted;
    }

    /// <summary>
    /// Insere la liste de log separee « list » (code, ex. ECRAN15) pour l'heure de l'evenement : les lignes planifiees passent
    /// en playlist dans l'ordre, la premiere avec le timing demande. L'heure est marquee chargee (State 1) et chaque ligne
    /// garde l'identifiant de playlist : l'as-run remonte a la liste d'origine (reporting publicitaire).
    /// </summary>
    public async Task<int> InsertListAsync(string list, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, DateTime nominalUtc, CancellationToken ct)
    {
        using var db = _db();
        string code = list.Trim().ToUpperInvariant();
        var logList = await db.LogLists.AsNoTracking().FirstOrDefaultAsync(l => l.StationId == _service.StationId && l.Code == code, ct);
        if (logList is null) { _log.LogWarning("InsertList : liste {List} inconnue pour la station {Station}", code, _service.StationCode); return 0; }
        var hourStart = Scheduling.GridResolver.FloorHour(nominalUtc);
        // Ecran integre a l'heure principale par un creneau Ecran (complement ADR-0011 du 2026-09-30) : ses lignes y sont deja (ou y seront au
        // chargement de l'heure) ; pas de seconde insertion, et ce n'est pas une erreur (l'action rend le nombre de lignes deja la).
        int integrated = await db.LogEntries.CountAsync(e => e.StationId == _service.StationId && e.ScreenListId == logList.Id
            && e.LogHour!.LogListId == 0 && e.LogHour.HourStartUtc == hourStart, ct);
        if (integrated > 0)
        {
            _log.LogInformation("InsertList {List} : écran intégré à l'heure principale de {Hour:HH:mm} UTC ({N} ligne(s)) : pas de seconde insertion", code, hourStart, integrated);
            return integrated;
        }
        var hour = await db.LogHours.Include(h => h.Entries).FirstOrDefaultAsync(h => h.StationId == _service.StationId && h.LogListId == logList.Id && h.HourStartUtc == hourStart, ct);
        // Etat 2 (integree) sans copie dans l'heure principale (etat incoherent) : l'ecran passe quand meme, par son evenement.
        if (hour is null || hour.State is not (0 or Scheduling.ScreenIntegration.IntegratedState) || hour.Entries.Count == 0)
        {
            _log.LogWarning("InsertList : liste {List} sans heure planifiee a {Hour:HH:mm} UTC (ou deja inseree)", code, hourStart);
            return 0;
        }
        var rows = hour.Entries.OrderBy(e => e.Position).ToList();
        var entries = rows.Select(Scheduling.SchedulingMapping.ToPlaylistEntry).ToList();
        for (int i = 0; i < entries.Count; i++)
        {
            entries[i].Note = code;
            entries[i].Screen = logList.Name; // groupe au poste, comme un ecran integre
            entries[i].Timing = i == 0 ? timing : EntryTiming.Normal;
            entries[i].FixedTimeUtc = i == 0 ? fixedTimeUtc : null;
        }
        // Base d'abord (pas de double insertion au prochain tir), playlist ensuite.
        hour.State = 1;
        foreach (var r in rows) r.State = 1;
        await db.SaveChangesAsync(ct);
        if (position == InsertPosition.End)
        {
            var appended = Playlist.AppendRange(entries);
            for (int i = 0; i < rows.Count; i++) rows[i].PlaylistEntryId = appended[i].Id;
        }
        else
        {
            int at = IndexFor(position);
            // La playlist insere une copie numerotee : c'est son identifiant qui relie l'as-run a la liste d'origine (reporting publicitaire).
            for (int i = 0; i < entries.Count; i++) rows[i].PlaylistEntryId = Playlist.Insert(at + i, entries[i]).Id;
        }
        try { await db.SaveChangesAsync(ct); }
        catch (Exception ex) { _log.LogWarning(ex, "InsertList : identifiants de playlist non enregistres pour {List} {Hour:HH:mm}", code, hourStart); }
        _log.LogInformation("InsertList {List} : {N} ligne(s) inseree(s) pour {Hour:HH:mm} UTC", code, entries.Count, hourStart);
        return entries.Count;
    }

    private void Insert(PlaylistEntry entry, InsertPosition position)
    {
        if (position == InsertPosition.End) Playlist.Append(entry);
        else Playlist.Insert(IndexFor(position), entry);
    }

    private int IndexFor(InsertPosition position) => Playlist.With(list => PositionIndex(list, position));

    public void PlayNext() => _service.Engine.PlayNext();
    public void Fade(TimeSpan? fade) => _service.Engine.FadeCurrent(fade);
    public void Stop(bool fade) { if (fade) _service.Engine.FadeCurrent(TimeSpan.FromSeconds(1)); else _service.Engine.StopAll(); }
    public void SkipNext() => _service.Engine.SkipNext();
    public void Resume() => _service.Engine.ResumeAtCurrentTime();
    public void SetMode(PlayoutMode mode) => _service.Engine.Mode = mode;

    public void TriggerCart(string? page, int index) => _log.LogInformation("TriggerCart {Page}/{Index} ignore : pas de cartwall sur le serveur (action de studio)", page, index);
    public void StopCarts(bool fade) => _log.LogInformation("StopCarts ignore : pas de cartwall sur le serveur (action de studio)");

    public void Log(string level, string message)
    {
        var lvl = level.ToLowerInvariant() switch { "error" or "erreur" => LogLevel.Error, "warning" or "warn" or "alerte" => LogLevel.Warning, _ => LogLevel.Information };
        _log.Log(lvl, "Action Log : {Message}", message);
        if (lvl >= LogLevel.Warning) _service.RaiseIncident(new IncidentDto(DateTime.UtcNow, "action", message, null, "server"));
    }
}
