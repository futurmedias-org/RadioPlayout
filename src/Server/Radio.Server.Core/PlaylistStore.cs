using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core;

/// <summary>
/// Playlist persistante d'une station : chargee en memoire au demarrage (l'antenne tourne ensuite sans la base),
/// chaque changement est ecrit en differe via <see cref="DurableWriter"/>.
/// </summary>
public sealed class PlaylistStore
{
    private readonly Func<RadioDbContext> _db;
    private readonly DurableWriter _writer;
    private readonly ILogger _log;
    private readonly int _stationId;
    private Playlist? _playlist;
    private int _persistedVersion = -1;

    public PlaylistStore(int stationId, Func<RadioDbContext> db, DurableWriter writer, ILogger? log = null)
    {
        _stationId = stationId;
        _db = db;
        _writer = writer;
        _log = log ?? NullLogger.Instance;
    }

    public Playlist Playlist => _playlist ?? throw new InvalidOperationException("LoadAsync d'abord");

    /// <summary>Attend que les changements de la playlist soient ecrits en base (ecriture differee) ; faux si ce n'est pas fait dans le delai, ou si la base en a ecarte.</summary>
    public Task<bool> FlushAsync(TimeSpan timeout) => _writer.FlushWrittenAsync(timeout);

    /// <summary>Nombre de lignes terminees rechargees au demarrage (affichage) ; les plus anciennes sont supprimees de la base.</summary>
    public const int LoadedDoneWindow = 50;

    /// <summary>
    /// Charge la playlist (elements non termines + les <see cref="LoadedDoneWindow"/> derniers termines pour l'affichage). La retention
    /// du service (<see cref="Radio.Automation.PlaylistRetention"/>) reduit ensuite cet historique a l'heure locale en cours ; les lignes
    /// terminees plus anciennes que cette fenetre ne seront jamais rechargees, elles sont supprimees de la base ici.
    /// </summary>
    public async Task<Playlist> LoadAsync(CancellationToken ct = default)
    {
        var playlist = new Playlist();
        _persisted.Clear();
        int orphans;
        using (var db = _db())
        {
            var rows = await db.PlaylistEntries.AsNoTracking()
                .Where(r => r.StationId == _stationId)
                .OrderBy(r => r.Sequence).ThenBy(r => r.Id)
                .ToListAsync(ct);
            var done = rows.Where(r => r.Status >= 3).TakeLast(LoadedDoneWindow).ToList();
            var pending = rows.Where(r => r.Status < 3);
            long maxId = rows.Count == 0 ? 0 : rows.Max(r => r.Id);
            playlist.Mutate(list =>
            {
                foreach (var r in done.Concat(pending))
                {
                    var e = ToEntry(r);
                    // Etat tel qu'il est en base : le diff de OnChanged ne reecrit que ce qui change ensuite, et surtout detecte la
                    // disparition de ces lignes (retention, « Retirer les joues ») pour les supprimer de PlaylistEntries.
                    _persisted[e.Id] = (r.Sequence, Fingerprint(e));
                    // Etats transitoires laisses par l'arret : ce qui etait precharge redevient en attente. Ce qui etait a l'antenne le
                    // RESTE (avant le 2026-10-03 il etait marque joue « interrompu » et la reprise lancait le suivant : chaque redemarrage
                    // sautait le titre en cours). La premiere prise d'antenne le reprend a sa position (AutomationEngine.ResumeAfterRestart)
                    // ou le termine « interrompu (redémarrage) » ; en attendant, la base garde l'etat d'avant (un second arret le retrouve).
                    if (e.Status == EntryStatus.Loaded) e.Status = EntryStatus.Queued;
                    list.Add(e);
                }
            });
            // Liens en attente du log : un identifiant pre-attribue par un rechargement coupe n'est jamais redonne.
            long pendingMax = await db.LogEntries.AsNoTracking().Where(e => e.StationId == _stationId && e.State == 0 && e.PlaylistEntryId != null)
                .MaxAsync(e => (long?)e.PlaylistEntryId, ct) ?? 0;
            maxId = Math.Max(maxId, pendingMax);
            while (playlist.NewId() <= maxId) { }

            // Lignes terminees hors fenetre : jamais rechargees, donc jamais vues par le diff ; sans ce nettoyage elles s'accumuleraient
            // en base a chaque redemarrage (fuites anterieures a la retention comprises). L'as-run reste l'historique.
            var keep = done.Select(r => r.Id).ToList();
            orphans = await db.PlaylistEntries
                .Where(r => r.StationId == _stationId && r.Status >= 3 && !keep.Contains(r.Id))
                .ExecuteDeleteAsync(ct);
        }
        _playlist = playlist;
        _persistedVersion = playlist.Version;
        playlist.Changed += OnChanged;
        _log.LogInformation("Playlist station {Station} chargee : {N} elements ({Orphans} ligne(s) terminee(s) hors fenetre supprimee(s))",
            _stationId, playlist.Snapshot().Count, orphans);
        return playlist;
    }

    private readonly Dictionary<long, (int Sequence, string Fingerprint)> _persisted = new();

    /// <summary>Empreinte des champs persistes : seules les lignes dont l'empreinte ou la position change sont reecrites (une transition d'etat = 1 ligne, pas 400).</summary>
    private static string Fingerprint(PlaylistEntry e)
        => string.Join('|', e.Status, e.Timing, e.FixedTimeUtc?.Ticks, e.ScheduledAtUtc?.Ticks, e.StartedAtUtc?.Ticks, e.EndedAtUtc?.Ticks, e.Note, e.FilePath, e.FadeOutMs, e.Cues.CueInMs, e.Cues.CueOutMs, e.Cues.SegueMs,
            e.Origin, e.LogHourUtc?.Ticks, e.Screen, e.Overlay, e.Duck, e.AirAnchorUtc?.Ticks, e.AirStoppedAtUtc?.Ticks);

    private void OnChanged()
    {
        if (_playlist is null) return;
        int version = _playlist.Version;
        if (version == _persistedVersion) return;
        _persistedVersion = version;
        var snapshot = _playlist.Snapshot();

        // Diff en memoire : lignes ajoutees / modifiees / deplacees, et lignes en attente disparues.
        var changed = new List<(PlaylistEntry Entry, int Sequence)>();
        var seen = new HashSet<long>();
        for (int seq = 0; seq < snapshot.Count; seq++)
        {
            var e = snapshot[seq];
            seen.Add(e.Id);
            string fp = Fingerprint(e);
            if (!_persisted.TryGetValue(e.Id, out var p) || p.Sequence != seq || p.Fingerprint != fp)
            {
                changed.Add((e, seq));
                _persisted[e.Id] = (seq, fp);
            }
        }
        var removed = _persisted.Keys.Where(id => !seen.Contains(id)).ToList();
        foreach (var id in removed) _persisted.Remove(id);
        if (changed.Count == 0 && removed.Count == 0) return;

        _writer.Enqueue($"playlist:{_stationId}:{version}", async (db, ct) =>
        {
            var ids = changed.Select(c => c.Entry.Id).Concat(removed).ToList();
            var existing = await db.PlaylistEntries.Where(r => r.StationId == _stationId && ids.Contains(r.Id)).ToDictionaryAsync(r => r.Id, ct);
            foreach (var (e, seq) in changed)
            {
                if (!existing.TryGetValue(e.Id, out var row))
                {
                    row = new PlaylistEntryRow { Id = e.Id, StationId = _stationId };
                    db.PlaylistEntries.Add(row);
                }
                Apply(row, e, seq);
            }
            // Lignes disparues de la playlist en memoire (elements retires, lignes jouees purgees par la retention ou par
            // « Retirer les elements joues ») : leur ligne part aussi, sinon LoadAsync les ressusciterait au prochain demarrage.
            // L'historique de diffusion est l'as-run (et les compteurs des medias), pas PlaylistEntries.
            foreach (var id in removed)
                if (existing.TryGetValue(id, out var orphan)) db.PlaylistEntries.Remove(orphan);
            await db.SaveChangesAsync(ct);
        });
    }

    /// <summary>Ajoute des elements de la mediatheque en fin de playlist.</summary>
    public void AppendMedia(IEnumerable<MediaItem> items, EntryTiming timing = EntryTiming.Normal, DateTime? fixedTimeUtc = null)
    {
        foreach (var m in items) Playlist.Append(FromMedia(m, timing, fixedTimeUtc));
    }

    public static PlaylistEntry FromMedia(MediaItem m, EntryTiming timing = EntryTiming.Normal, DateTime? fixedTimeUtc = null)
    {
        var cues = m.EffectiveCues();
        return new PlaylistEntry
        {
            MediaItemId = m.Id,
            Kind = m.Kind,
            Title = m.Title,
            Artist = m.Artist,
            FilePath = m.FilePath,
            DurationMs = m.DurationMs,
            Cues = cues,
            Timing = timing,
            FixedTimeUtc = fixedTimeUtc,
            FadeOutMs = cues.FadeOutMs ?? 3000,
        };
    }

    public static PlaylistEntry ToEntry(PlaylistEntryRow r) => new()
    {
        Id = r.Id,
        MediaItemId = r.MediaItemId,
        Kind = r.Kind,
        Title = r.Title,
        Artist = r.Artist,
        FilePath = r.FilePath,
        DurationMs = r.DurationMs,
        Cues = new CuePointsDto(r.CueInMs, r.CueOutMs, r.IntroEndMs, r.OutroStartMs, r.SegueMs, null, r.FadeOutMs, r.GainDb),
        Timing = (EntryTiming)r.Timing,
        FixedTimeUtc = r.FixedTimeUtc,
        FadeOutMs = r.FadeOutMs,
        Status = (EntryStatus)r.Status,
        ScheduledAtUtc = r.ScheduledAtUtc,
        StartedAtUtc = r.StartedAtUtc,
        EndedAtUtc = r.EndedAtUtc,
        Note = r.Note,
        Origin = Enum.IsDefined(typeof(EntryOrigin), r.Origin) ? (EntryOrigin)r.Origin : EntryOrigin.Other,
        LogHourUtc = r.LogHourUtc is { } h ? DateTime.SpecifyKind(h, DateTimeKind.Utc) : null,
        Screen = r.Screen,
        Overlay = r.ReadOverlay(),
        Duck = r.ReadDuck(), // voix posee et baisse sous la voix (complement ADR-0014 du 2026-10-01)
        // Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : la base rend des dates sans fuseau, ce sont des UTC.
        AirAnchorUtc = r.AirAnchorUtc is { } a ? DateTime.SpecifyKind(a, DateTimeKind.Utc) : null,
        AirStoppedAtUtc = r.AirStoppedAtUtc is { } s ? DateTime.SpecifyKind(s, DateTimeKind.Utc) : null,
    };

    public static void Apply(PlaylistEntryRow row, PlaylistEntry e, int sequence)
    {
        row.Sequence = sequence; row.MediaItemId = e.MediaItemId; row.Kind = e.Kind; row.Title = e.Title; row.Artist = e.Artist; row.FilePath = e.FilePath;
        row.DurationMs = e.DurationMs; row.CueInMs = e.Cues.CueInMs; row.CueOutMs = e.Cues.CueOutMs; row.SegueMs = e.Cues.SegueMs; row.IntroEndMs = e.Cues.IntroEndMs;
        row.OutroStartMs = e.Cues.OutroStartMs; row.FadeOutMs = e.FadeOutMs; row.GainDb = e.Cues.GainDb; row.Timing = (int)e.Timing; row.FixedTimeUtc = e.FixedTimeUtc;
        row.Status = (int)e.Status; row.ScheduledAtUtc = e.ScheduledAtUtc; row.StartedAtUtc = e.StartedAtUtc; row.EndedAtUtc = e.EndedAtUtc; row.Note = e.Note;
        row.Origin = (int)e.Origin; row.LogHourUtc = e.LogHourUtc; row.Screen = e.Screen is { Length: > 128 } s ? s[..128] : e.Screen;
        row.WriteOverlay(e.Overlay); row.WriteDuck(e.Duck);
        row.AirAnchorUtc = e.AirAnchorUtc; row.AirStoppedAtUtc = e.AirStoppedAtUtc;
        row.UpdatedAtUtc = DateTime.UtcNow;
    }

    public static PlaylistEntryDto ToDto(PlaylistEntry e) => PlaylistDtoMapping.ToDto(e);

    public static PlaylistEntry FromDto(PlaylistEntryDto d) => PlaylistDtoMapping.FromDto(d);
}
