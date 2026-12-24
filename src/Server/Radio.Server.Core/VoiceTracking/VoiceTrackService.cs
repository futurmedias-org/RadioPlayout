using System.Buffers.Binary;
using System.Globalization;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.VoiceTracking;

/// <summary>
/// Voice tracks cote serveur : le client enregistre un WAV, le serveur le range dans le dossier VT de la station
/// (&lt;racine&gt;/&lt;code station&gt;/&lt;yyyy&gt;/&lt;MM&gt;/), en fait un MediaItem ordinaire (Kind Voicetrack) et l'insere
/// dans une heure de log planifiee juste apres la ligne visee, en revisant le segue de cette ligne.
/// Aucune entite dediee : les VT se reconnaissent a Kind = Voicetrack, la date d'enregistrement est AddedAt,
/// l'auteur est dans Comment (« VT par nom »). Ecriture directe (action d'operateur), pas de differe.
/// </summary>
public sealed class VoiceTrackService
{
    /// <summary>Longueur maximale retenue pour le nom de l'auteur (Comment est limite a 1024, SearchText a 768).</summary>
    public const int MaxRecordedByLength = 128;

    private readonly Func<RadioDbContext> _db;
    private readonly string _root;
    private readonly ILogger _log;
    private readonly Func<DateTime> _utcNow;

    /// <param name="rootDirectory">Racine des voice tracks (un sous-dossier par station, puis annee et mois).</param>
    /// <param name="utcNow">Horloge (tests) : une heure commencee ne se prepare plus ; null = DateTime.UtcNow.</param>
    public VoiceTrackService(Func<RadioDbContext> db, string rootDirectory, ILogger? log = null, Func<DateTime>? utcNow = null)
    {
        _db = db;
        _root = Path.GetFullPath(rootDirectory);
        _log = log ?? NullLogger.Instance;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
    }

    public string RootDirectory => _root;

    // ------------------------------------------------------------------
    // Enregistrement
    // ------------------------------------------------------------------

    /// <summary>
    /// Ecrit le fichier (tmp puis renommage atomique) et cree le MediaItem avec les marqueurs manuels du VT.
    /// applyToPreviousMedia : par defaut false. Un voice track modifie l'instance du titre precedent dans le log ou la
    /// playlist (son segue avance pour que la voix couvre la fin), jamais le titre lui-meme en mediatheque : le meme
    /// titre rejoue ailleurs sans VT doit garder son segue d'origine. On ne touche au MediaItem precedent que sur
    /// demande explicite de l'appelant (cas d'un habillage dedie, par exemple).
    /// </summary>
    public async Task<VoiceTrackDto> RegisterAsync(RegisterVoiceTrackRequest req, Stream wavContent, bool applyToPreviousMedia = false, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(req);
        ArgumentNullException.ThrowIfNull(wavContent);
        if (req.DurationMs <= 0) throw new ArgumentException("La durée du voice track doit être positive.");
        if (string.IsNullOrWhiteSpace(req.RecordedBy)) throw new ArgumentException("L'auteur du voice track est obligatoire.");
        var cues = req.Cues ?? new CuePointsDto(0, req.DurationMs, null, null, null, null, null, 0);
        var cueErrors = CueRules.Validate(cues, req.DurationMs);
        if (cueErrors.Count > 0) throw new ArgumentException("Marqueurs du voice track incohérents : " + string.Join(" ", cueErrors));

        using var db = _db();
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == req.StationId, ct)
                      ?? throw new ArgumentException($"Station #{req.StationId} inconnue");
        var recordedAt = req.RecordedAtUtc == default ? DateTime.UtcNow : DateTime.SpecifyKind(req.RecordedAtUtc, DateTimeKind.Utc);
        var recordedBy = req.RecordedBy.Trim();
        // Auteur borne : il alimente Comment (1024) et SearchText (768), une valeur aberrante ne doit pas faire echouer SaveChanges sur MariaDB.
        if (recordedBy.Length > MaxRecordedByLength) recordedBy = recordedBy[..MaxRecordedByLength];
        var title = string.IsNullOrWhiteSpace(req.Title) ? $"Voice track {recordedAt:yyyy-MM-dd HH:mm} UTC" : req.Title.Trim();
        if (title.Length > 256) title = title[..256];

        // 1) Fichier : dossier <code>/<yyyy>/<MM>/, nom sur et date, ecriture dans un .tmp puis renommage (jamais de fichier a moitie ecrit visible).
        // Le .tmp est cree en CreateNew : c'est lui qui reserve le nom, deux enregistrements simultanes ne peuvent pas se le disputer.
        // Le catch ne supprime que le .tmp que NOUS avons cree (sur Linux, File.Delete reussit meme si un autre processus tient le fichier ouvert).
        string dir = Path.Combine(_root, SafeSegment(station.Code, "station"), recordedAt.ToString("yyyy", CultureInfo.InvariantCulture), recordedAt.ToString("MM", CultureInfo.InvariantCulture));
        Directory.CreateDirectory(dir);
        var (finalPath, tmp) = OpenReservedFile(dir, recordedAt, req.FileName);
        string tmpPath = finalPath + ".tmp";
        long size;
        try
        {
            await using (tmp)
            {
                await wavContent.CopyToAsync(tmp, ct);
                await tmp.FlushAsync(ct);
                size = tmp.Length;
            }
            if (size == 0) throw new ArgumentException("Le contenu WAV est vide.");
            File.Move(tmpPath, finalPath, overwrite: false);
        }
        catch
        {
            TryDelete(tmpPath);
            throw;
        }

        // 2) MediaItem : Kind Voicetrack, marqueurs manuels d'apres la session, categorie « VT » si la station l'a.
        var (sampleRate, channels, bits) = ReadWavFormat(finalPath);
        int? vtCategory = await db.Categories.Where(c => c.StationId == station.Id && c.Code == VoiceTrackConventions.CategoryCode).OrderBy(c => c.Id).Select(c => (int?)c.Id).FirstOrDefaultAsync(ct);
        var now = DateTime.UtcNow;
        var item = new MediaItem
        {
            StationId = station.Id,
            CategoryId = vtCategory,
            Kind = ItemKind.Voicetrack,
            FilePath = finalPath,
            FilePathHash = RadioDbContext.HashPath(finalPath),
            FileSize = size,
            FileModifiedAt = File.GetLastWriteTimeUtc(finalPath),
            Title = title,
            Artist = VoiceTrackConventions.Artist,
            Comment = VoiceTrackConventions.Comment(recordedBy),
            SearchText = RadioDbContext.NormalizeSearchText(title, VoiceTrackConventions.Artist, recordedBy),
            DurationMs = req.DurationMs,
            SampleRate = sampleRate,
            Channels = channels,
            Codec = "wav",
            BitrateKbps = sampleRate is { } sr && channels is { } ch && bits is { } b ? sr * ch * b / 1000 : null,
            CueInMs = cues.CueInMs,
            CueOutMs = cues.CueOutMs,
            SegueMs = cues.SegueMs,
            FadeOutMs = cues.FadeOutMs,
            FadeInMs = cues.FadeInMs,
            IntroEndMs = cues.IntroEndMs,
            OutroStartMs = cues.OutroStartMs,
            GainOverrideDb = cues.GainDb != 0 ? cues.GainDb : null,
            AddedAt = recordedAt,
            UpdatedAt = now,
        };
        db.MediaItems.Add(item);

        // 3) Marqueurs du precedent : seulement sur demande explicite (voir resume de la methode).
        if (applyToPreviousMedia && req.PreviousMediaItemId is { } prevId && req.PreviousCues is { } prevCues)
        {
            var prev = await db.MediaItems.FirstOrDefaultAsync(m => m.Id == prevId && m.StationId == station.Id, ct);
            if (prev is null) _log.LogWarning("Voice track : élément précédent #{Id} introuvable, marqueurs non appliqués", prevId);
            else
            {
                prev.SegueMs = prevCues.SegueMs;
                prev.FadeOutMs = prevCues.FadeOutMs;
                prev.UpdatedAt = now;
            }
        }

        try { await db.SaveChangesAsync(ct); }
        catch
        {
            // La base a refuse : on ne laisse pas un fichier orphelin.
            TryDelete(finalPath);
            throw;
        }
        _log.LogInformation("Voice track #{Id} enregistré pour {Station} par {Who} : {Path} ({Ms} ms)", item.Id, station.Code, recordedBy, finalPath, item.DurationMs);
        return ToDto(item);
    }

    /// <summary>
    /// Enregistre puis, si la demande vise une ligne de log, insere le VT apres elle (LogEntryIdBefore) ou avant elle (LogEntryIdAfter,
    /// contrat 1.6), avec la baisse sous la voix (Duck). PlaylistEntryIdBefore / After ne sont pas traites ici (playlist en memoire, cote antenne).
    /// </summary>
    public async Task<VoiceTrackPlacementDto> RegisterAndInsertAsync(RegisterVoiceTrackRequest req, Stream wavContent, bool applyToPreviousMedia = false, CancellationToken ct = default,
        string? editedBy = null, string? editedFrom = null)
    {
        ArgumentNullException.ThrowIfNull(req);
        if (req.LogEntryIdSlot is { } slotId)
        {
            // Emplacement (contrat 1.13) : verifie avant d'ecrire le fichier, pour ne pas laisser de voice track orphelin sur un refus previsible.
            if (req.LogEntryIdBefore is not null || req.LogEntryIdAfter is not null || req.PlaylistEntryIdBefore is not null || req.PlaylistEntryIdAfter is not null)
                throw new ArgumentException("Un voice track remplit un emplacement ou se pose avant / après une ligne, pas les deux.");
            await CheckSlotAsync(req.StationId, slotId, ct);
            var recorded = await RegisterAsync(req, wavContent, applyToPreviousMedia, ct);
            return new VoiceTrackPlacementDto(recorded, await FillSlotAsync(req.StationId, slotId, recorded.MediaItemId, req.PreviousCues, req.Duck, editedBy, editedFrom, ct));
        }
        var track = await RegisterAsync(req, wavContent, applyToPreviousMedia, ct);
        LogHourDto? hour = null;
        if (req.LogEntryIdBefore is { } before) hour = await InsertIntoLogAsync(req.StationId, before, track.MediaItemId, req.PreviousCues, ct, req.Duck, editedBy, editedFrom);
        else if (req.LogEntryIdAfter is { } after) hour = await InsertBeforeInLogAsync(req.StationId, after, track.MediaItemId, ct, req.Duck, editedBy, editedFrom);
        return new VoiceTrackPlacementDto(track, hour);
    }

    // ------------------------------------------------------------------
    // Insertion dans le log
    // ------------------------------------------------------------------

    /// <summary>
    /// Insere le VT juste apres la ligne donnee, dans son heure de log (planifiee seulement : une heure deja chargee dans
    /// la playlist est refusee, elle se modifie dans la playlist). La ligne precedente recoit le segue et le fondu de
    /// previousCues (les autres marqueurs sont conserves), puis l'heure est recalculee : positions, heures projetees
    /// (HourTiming.Apply), conflits de duree, note « voice track inséré à la main ». Reecriture minimale equivalente a
    /// SchedulingService.EditAsync (methode privee) ; sans catalogue ni historique de rotation, inutiles ici.
    /// </summary>
    public Task<LogHourDto?> InsertIntoLogAsync(int stationId, long logEntryIdBefore, long voiceTrackMediaItemId, CuePointsDto? previousCues, CancellationToken ct = default,
        VoiceDuckDto? duck = null, string? editedBy = null, string? editedFrom = null)
        => PlaceInLogAsync(stationId, logEntryIdBefore, before: false, voiceTrackMediaItemId, previousCues, duck, editedBy, editedFrom, ct);

    /// <summary>
    /// Voix « avant B » dans une heure planifiee (complement ADR-0014 du 2026-10-01) : le VT est insere juste avant la ligne donnee, qui part
    /// sous la voix a son segue ; rien n'est retouche sur B. Si B portait une heure (fixe ou souple, le top de l'heure par exemple), le VT
    /// la reprend et B devient enchaine : la voix part a l'heure, B sous elle. Memes refus et meme recalcul que l'insertion apres une ligne.
    /// </summary>
    public Task<LogHourDto?> InsertBeforeInLogAsync(int stationId, long logEntryIdAfter, long voiceTrackMediaItemId, CancellationToken ct = default,
        VoiceDuckDto? duck = null, string? editedBy = null, string? editedFrom = null)
        => PlaceInLogAsync(stationId, logEntryIdAfter, before: true, voiceTrackMediaItemId, null, duck, editedBy, editedFrom, ct);

    private async Task<LogHourDto?> PlaceInLogAsync(int stationId, long anchorId, bool before, long voiceTrackMediaItemId, CuePointsDto? previousCues, VoiceDuckDto? duck,
        string? editedBy, string? editedFrom, CancellationToken ct)
    {
        using var db = _db();
        var anchor = await db.LogEntries.AsNoTracking().FirstOrDefaultAsync(e => e.Id == anchorId && e.StationId == stationId, ct);
        if (anchor is null) return null;
        var hour = await db.LogHours.Include(h => h.Entries).FirstOrDefaultAsync(h => h.Id == anchor.LogHourId && h.StationId == stationId, ct);
        if (hour is null) return null;
        if (hour.State != 0) throw new InvalidOperationException($"L'heure {hour.HourStartUtc:u} est déjà chargée dans la playlist : insérez le voice track dans la playlist.");

        var vt = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.Id == voiceTrackMediaItemId && m.StationId == stationId, ct)
                 ?? throw new ArgumentException($"Voice track #{voiceTrackMediaItemId} introuvable pour cette station");
        if (vt.Kind != ItemKind.Voicetrack) throw new ArgumentException($"L'élément #{voiceTrackMediaItemId} n'est pas un voice track");

        var rows = hour.Entries.OrderBy(e => e.Position).ToList();
        var list = rows.Select(r => PlannedEntry.From(r)).ToList();
        int index = list.FindIndex(e => e.RowId == anchor.Id);
        if (index < 0) return null;
        // Un emplacement vide ne s'entend pas : une voix ne se cale pas sur lui (contrat 1.13).
        if (anchor.IsEmptyVoiceSlot())
            throw new ArgumentException("Cette ligne est un emplacement voice track encore vide : remplissez-le, ou posez la voix par rapport à une ligne qui s'entend.");
        int insertAt = before ? index : index + 1;
        // Un ecran integre reste d'un seul tenant : une voix se pose avant son premier spot ou apres son dernier, jamais au milieu.
        if (insertAt > 0 && insertAt < list.Count && list[insertAt - 1].ScreenListId is { } screen && list[insertAt].ScreenListId == screen)
            throw new InvalidOperationException($"Cette ligne fait partie de l'écran « {list[insertAt].ScreenName ?? "écran"} » intégré à l'heure : posez la voix avant son premier spot ou après son dernier.");

        // Ligne precedente : segue avance a l'instant ou la voix commence, fondu de la session ; le reste inchange.
        if (!before && previousCues is not null)
        {
            var old = list[index];
            // La voix peut avoir commence pendant l'intro du precedent (sweeper, jingle) : l'intro est ramenee au nouveau segue
            // pour que les marqueurs restent coherents (fin d'intro <= segue), comme le fait le planificateur.
            int? segue = previousCues.SegueMs ?? old.Cues.SegueMs;
            int? intro = old.Cues.IntroEndMs is { } oi && segue is { } s && oi > s ? s : old.Cues.IntroEndMs;
            var revised = old.Cues with { SegueMs = segue, FadeOutMs = previousCues.FadeOutMs ?? old.Cues.FadeOutMs, IntroEndMs = intro };
            var errors = CueRules.Validate(revised, old.DurationMs);
            if (errors.Count > 0) throw new ArgumentException("Marqueurs révisés du précédent incohérents : " + string.Join(" ", errors));
            list[index] = old.WithCues(revised);
        }

        // Ligne VT : copie figee de l'element, timing normal, etiquette « VT ».
        var vtCues = vt.EffectiveCues();
        var entry = new PlannedEntry
        {
            MediaItemId = vt.Id,
            Kind = vt.Kind,
            Title = vt.Title,
            Artist = vt.Artist,
            FilePath = vt.FilePath,
            DurationMs = vt.DurationMs,
            Cues = vtCues,
            FadeOutMs = vtCues.FadeOutMs ?? 3000,
            AirLengthMs = Candidate.AirLength(vtCues, vt.DurationMs),
            CategoryId = vt.CategoryId,
            Timing = EntryTiming.Normal,
            SourceLabel = "VT",
            Note = "voice track inséré à la main",
            Duck = duck is null ? null : VoiceOverlayRules.Normalize(duck),
        };
        if (before && list[index].Timing != EntryTiming.Normal)
        {
            // Voix avant une ligne a heure imposee : la voix part a l'heure, la ligne enchaine sous elle.
            entry.Timing = list[index].Timing;
            entry.FixedTimeUtc = list[index].FixedTimeUtc;
            list[index].Timing = EntryTiming.Normal;
            list[index].FixedTimeUtc = null;
        }
        list.Insert(insertAt, entry);
        hour.IsManuallyEdited = true; // le generateur ne l'ecrase plus sans confirmation (option « conserver les heures modifiees »)
        hour.Version++; hour.EditedBy = editedBy ?? "opérateur"; hour.EditedFrom = editedFrom; hour.EditedAtUtc = DateTime.UtcNow; // audit (ADR-0031)

        // Recalcul de l'heure : memes conflits conserves que l'editeur (on jette ceux de duree, recalcules), tolerance des regles de la station.
        int tolSec = await db.RotationRules.AsNoTracking().Where(r => r.StationId == stationId).Select(r => (int?)r.HourToleranceSec).FirstOrDefaultAsync(ct) ?? new RotationRules().HourToleranceSec;
        var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        var conflicts = SchedulingMapping.ConflictsFromJson(hour.ConflictsJson)
            .Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun or ScheduleConflictKind.MarkerGap or ScheduleConflictKind.MarkerOverrun or ScheduleConflictKind.ManualEdit))
            .Select(c => c with { Position = null })
            .ToList();
        (hour.PlannedMs, hour.DeltaMs) = HourTiming.Apply(hour.HourStartUtc, list, TimeSpan.FromSeconds(Math.Max(0, tolSec)), conflicts, HourTiming.HourMs, tz);
        var nowLocal = TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, tz);
        conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour.HourStartUtc, insertAt,
            $"Voice track inséré à la main le {nowLocal:dd/MM} à {nowLocal:HH:mm} ({vt.Title}).",
            ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info), $"voice track n° {vt.Id} · position {insertAt + 1} · {DateTime.UtcNow:u}"));
        hour.ConflictsJson = SchedulingMapping.ConflictsToJson(conflicts);

        // Reecriture : lignes conservees mises a jour (positions, marqueurs, heures projetees), ligne VT ajoutee.
        var byId = rows.ToDictionary(r => r.Id);
        int pos = 0;
        foreach (var e in list)
        {
            if (e.RowId is { } rid && byId.Remove(rid, out var row)) SchedulingMapping.Apply(row, e, pos++);
            else hour.Entries.Add(SchedulingMapping.ToRow(e, stationId, hour.Id, pos++));
        }
        foreach (var orphan in byId.Values) { hour.Entries.Remove(orphan); db.LogEntries.Remove(orphan); }
        await db.SaveChangesAsync(ct);
        _log.LogInformation("Voice track #{Vt} inséré dans l'heure {Hour:u} de la station {Station} en position {Pos}", vt.Id, hour.HourStartUtc, stationId, insertAt);
        return SchedulingMapping.ToDto(hour);
    }

    // ------------------------------------------------------------------
    // Voix posee pendant une ligne de log (complement ADR-0014 du 2026-10-01)
    // ------------------------------------------------------------------

    /// <summary>
    /// Voix posee prete a jouer sur ce serveur : le voice track MediaItemId de la station fait foi (chemin, titre, duree copies de la
    /// mediatheque : le chemin envoye par un poste n'est jamais cru), cue-in / cue-out bornes au fichier, reglages bornes. Leve
    /// ArgumentException (voix absente, pas un voice track, incoherente).
    /// </summary>
    public async Task<VoiceOverlayDto> ResolveOverlayAsync(int stationId, VoiceOverlayDto overlay, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(overlay);
        if (overlay.MediaItemId is not { } mid) throw new ArgumentException("La voix doit être un voice track enregistré (mediaItemId manquant).");
        using var db = _db();
        var vt = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.Id == mid && m.StationId == stationId, ct)
                 ?? throw new ArgumentException($"Voice track #{mid} introuvable pour cette station");
        if (vt.Kind != ItemKind.Voicetrack) throw new ArgumentException($"L'élément #{mid} n'est pas un voice track");
        int cueOut = overlay.CueOutMs <= 0 || overlay.CueOutMs > vt.DurationMs ? vt.DurationMs : overlay.CueOutMs;
        return VoiceOverlayRules.Normalize(overlay with { FilePath = vt.FilePath, Title = vt.Title, DurationMs = vt.DurationMs, CueOutMs = cueOut });
    }

    /// <summary>
    /// Pose, deplace ou retire (null) la voix posee pendant une ligne d'une heure planifiee. Heure chargee dans la playlist : refusee (la voix se
    /// pose alors dans la playlist) ; ligne d'un ecran integre, commande ou voice track : refusee. Aucun recalcul de l'heure : une voix posee
    /// n'ajoute aucun temps d'antenne ; l'heure passe « modifiée à la main » (audit ADR-0031) avec une note qui dit ce qui a change.
    /// </summary>
    public async Task<LogHourDto> SetOverlayAsync(int stationId, long logEntryId, VoiceOverlayDto? overlay, string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        var resolved = overlay is null ? null : await ResolveOverlayAsync(stationId, overlay, ct);
        using var db = _db();
        var row = await db.LogEntries.AsNoTracking().FirstOrDefaultAsync(e => e.Id == logEntryId && e.StationId == stationId, ct)
                  ?? throw new ArgumentException($"Ligne de log #{logEntryId} inconnue");
        var hour = await db.LogHours.Include(h => h.Entries).FirstAsync(h => h.Id == row.LogHourId, ct);
        if (hour.State != 0) throw new InvalidOperationException($"L'heure {hour.HourStartUtc:u} est déjà chargée dans la playlist : posez la voix dans la playlist.");
        var target = hour.Entries.First(e => e.Id == logEntryId);
        if (target.ScreenListId is not null)
            throw new InvalidOperationException($"Cette ligne fait partie de l'écran « {target.ScreenName ?? "écran"} » intégré à l'heure : une voix ne se pose pas sur un spot.");
        if (resolved is not null)
        {
            if (!VoiceOverlayRules.CanHost(target.Kind, target.FilePath)) throw new ArgumentException("Cette ligne ne peut pas porter de voix (commande ou voice track).");
            var cues = new CuePointsDto(target.CueInMs, target.CueOutMs, target.IntroEndMs, target.OutroStartMs, target.SegueMs, null, target.FadeOutMs, target.GainDb);
            var errors = VoiceOverlayRules.Validate(resolved, AirTime.LineMs(target.Kind, target.FilePath, cues, target.DurationMs));
            if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));
        }
        var before = target.ReadOverlay();
        if (before is null && resolved is null) return SchedulingMapping.ToDto(hour); // rien a retirer
        target.WriteOverlay(resolved);

        hour.IsManuallyEdited = true;
        hour.Version++; hour.EditedBy = editedBy ?? "opérateur"; hour.EditedFrom = editedFrom; hour.EditedAtUtc = DateTime.UtcNow;
        var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        var local = TimeZoneInfo.ConvertTimeFromUtc(hour.EditedAtUtc.Value, tz);
        string what = resolved is null ? $"Voix posée retirée de « {target.Title} »"
            : before is null ? $"Voix posée pendant « {target.Title} » à {Clock(resolved.OffsetMs)}"
            : $"Voix posée pendant « {target.Title} » réglée à {Clock(resolved.OffsetMs)}";
        var conflicts = SchedulingMapping.ConflictsFromJson(hour.ConflictsJson).Where(c => c.Kind != ScheduleConflictKind.ManualEdit).ToList();
        conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour.HourStartUtc, target.Position,
            $"{what} le {local:dd/MM} à {local:HH:mm} par {hour.EditedBy}{(editedFrom is null ? "" : " (" + editedFrom + ")")} · v{hour.Version}.",
            ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info),
            $"voix posée · ligne n° {target.Id} · position {target.Position + 1} · {(resolved is null ? "retirée" : $"voice track n° {resolved.MediaItemId}, {resolved.DuckDb:0} dB")} · {hour.EditedAtUtc:u}"));
        hour.ConflictsJson = SchedulingMapping.ConflictsToJson(conflicts);
        await db.SaveChangesAsync(ct);
        _log.LogInformation("{What} (heure {Hour:u}, station {Station}, par {Who})", what, hour.HourStartUtc, stationId, hour.EditedBy);
        return SchedulingMapping.ToDto(hour);
    }

    /// <summary>« 1:30 », « 12:05 » : position dans l'element, lisible par l'operateur.</summary>
    private static string Clock(int ms) => $"{ms / 60_000}:{ms / 1000 % 60:00}";

    // ------------------------------------------------------------------
    // Emplacements voice track prevus par l'horloge (complement ADR-0014 du 2026-11-02, contrat 1.13)
    // ------------------------------------------------------------------

    /// <summary>
    /// Refus previsibles d'un remplissage, sans rien ecrire : ligne inconnue (ArgumentException), pas un emplacement (ArgumentException), heure deja
    /// chargee dans la playlist ou commencee (InvalidOperationException). Appele avant d'ecrire le fichier d'une prise qui vise un emplacement.
    /// </summary>
    public async Task CheckSlotAsync(int stationId, long slotEntryId, CancellationToken ct = default)
    {
        using var db = _db();
        _ = await LoadSlotAsync(db, stationId, slotEntryId, tracked: false, ct);
    }

    /// <summary>
    /// Remplit un emplacement avec un voice track enregistre : la voix prend sa place (meme ligne, meme position, meme heure fixe eventuelle). La
    /// ligne jouable qui precede l'emplacement dans l'heure (ni commande, ni emplacement vide) recoit les marqueurs revises de la prise
    /// (<paramref name="previousCues"/> : segue a l'instant ou la voix commence, fondu ; fin d'intro ramenee), comme pour une voix libre ; ses
    /// marqueurs d'avant sont gardes sur l'emplacement. Reenregistrer = remplir a nouveau : le precedent retrouve d'abord ses marqueurs d'avant,
    /// la prise remplacee n'est plus referencee (la purge la retirera selon ses regles). L'auteur et la date sont ceux du voice track (« VT par »,
    /// date d'enregistrement), notes sur la ligne. L'heure est recalculee (departs prevus, duree, ecart, ecrans compris) ; elle n'est pas marquee
    /// « modifiée à la main » (sa structure est celle de l'horloge) mais sa voix enregistree la protege de toute regeneration ; audit tenu.
    /// Refus : ligne inconnue, pas un emplacement, voice track introuvable ou d'une autre nature, marqueurs incoherents (ArgumentException) ;
    /// heure chargee ou commencee (InvalidOperationException).
    /// </summary>
    public async Task<LogHourDto> FillSlotAsync(int stationId, long slotEntryId, long voiceTrackMediaItemId, CuePointsDto? previousCues = null, VoiceDuckDto? duck = null,
        string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        using var db = _db();
        var (hour, rows, slot, tz) = await LoadSlotAsync(db, stationId, slotEntryId, tracked: true, ct);
        var vt = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.Id == voiceTrackMediaItemId && m.StationId == stationId, ct)
                 ?? throw new ArgumentException($"Voice track #{voiceTrackMediaItemId} introuvable pour cette station");
        if (vt.Kind != ItemKind.Voicetrack) throw new ArgumentException($"L'élément #{voiceTrackMediaItemId} n'est pas un voice track");
        long? replaced = slot.MediaItemId;

        // 1) Reprise : le precedent retrouve ses marqueurs d'avant la prise remplacee ; la nouvelle prise a ete calee sur eux.
        RestorePrevious(rows, slot);
        // 2) Le precedent jouable de l'heure recoit le segue et le fondu de la prise.
        VoiceSlotRevision? revision = null;
        if (previousCues is not null && PreviousAudible(rows, slot) is { } previous)
        {
            var old = Cues(previous);
            int? segue = previousCues.SegueMs ?? old.SegueMs;
            int? intro = old.IntroEndMs is { } oi && segue is { } s && oi > s ? s : old.IntroEndMs;
            var revised = old with { SegueMs = segue, FadeOutMs = previousCues.FadeOutMs ?? old.FadeOutMs, IntroEndMs = intro };
            var errors = CueRules.Validate(revised, previous.DurationMs);
            if (errors.Count > 0) throw new ArgumentException("Marqueurs révisés du précédent incohérents : " + string.Join(" ", errors));
            revision = new VoiceSlotRevision(previous.Id, previous.SegueMs, previous.FadeOutMs, previous.IntroEndMs);
            previous.SegueMs = revised.SegueMs;
            previous.FadeOutMs = revised.FadeOutMs ?? previous.FadeOutMs;
            previous.IntroEndMs = revised.IntroEndMs;
            previous.AirLengthMs = AirTime.LineMs(previous.Kind, previous.FilePath, Cues(previous), previous.DurationMs);
        }
        // 3) L'emplacement prend la voix : copie figee du voice track, comme toute ligne de log.
        var vtCues = vt.EffectiveCues();
        slot.MediaItemId = vt.Id; slot.Kind = ItemKind.Voicetrack; slot.Title = vt.Title; slot.Artist = vt.Artist; slot.FilePath = vt.FilePath; slot.DurationMs = vt.DurationMs;
        slot.CueInMs = vtCues.CueInMs; slot.CueOutMs = vtCues.CueOutMs; slot.SegueMs = vtCues.SegueMs; slot.IntroEndMs = vtCues.IntroEndMs; slot.OutroStartMs = vtCues.OutroStartMs;
        slot.FadeOutMs = vtCues.FadeOutMs ?? 3000; slot.GainDb = vtCues.GainDb;
        slot.AirLengthMs = Candidate.AirLength(vtCues, vt.DurationMs);
        slot.WriteDuck(duck);
        slot.WriteOverlay(null);
        VoiceSlotRevision.Write(slot, revision);
        // L'auteur reste sur le voice track (« VT par … », rendu par la lecture des voix) : la note de la ligne, lue aussi par l'agent de
        // programmation (lire_log), ne porte pas de nom.
        var recordedLocal = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(vt.AddedAt, DateTimeKind.Utc), tz);
        slot.Note = $"voice track enregistré le {recordedLocal:dd/MM} à {recordedLocal:HH:mm}";
        Touch(hour, editedBy, editedFrom);
        await db.SaveChangesAsync(ct);
        await RetimeAsync(stationId, hour.HourStartUtc, ct);
        _log.LogInformation("Emplacement voice track {Slot} rempli par le voice track #{Vt}{Retake} (heure {Hour:u}, station {Station}, par {Who})",
            slot.Id, vt.Id, replaced is { } r ? $" (remplace #{r})" : "", hour.HourStartUtc, stationId, hour.EditedBy);
        return await HourAsync(hour.Id, ct);
    }

    /// <summary>
    /// Vide un emplacement : il redevient « à enregistrer » (duree nominale, sans fichier), le precedent retrouve ses marqueurs d'avant la prise,
    /// la prise retiree n'est plus referencee (purgeable selon les regles existantes). Emplacement deja vide : rien a faire, l'heure est rendue
    /// telle quelle. Memes refus que le remplissage.
    /// </summary>
    public async Task<LogHourDto> ClearSlotAsync(int stationId, long slotEntryId, string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        using var db = _db();
        var (hour, rows, slot, _) = await LoadSlotAsync(db, stationId, slotEntryId, tracked: true, ct);
        if (slot.MediaItemId is not { } removed) return SchedulingMapping.ToDto(hour);
        RestorePrevious(rows, slot);
        int ms = VoiceSlotRules.Nominal(slot.VoiceSlotMs);
        slot.MediaItemId = null; slot.Kind = ItemKind.Voicetrack; slot.Title = VoiceSlotRules.Title(slot.SourceLabel); slot.Artist = VoiceTrackConventions.Artist; slot.FilePath = "";
        slot.DurationMs = ms; slot.CueInMs = 0; slot.CueOutMs = ms; slot.SegueMs = ms; slot.IntroEndMs = null; slot.OutroStartMs = null; slot.FadeOutMs = 0; slot.GainDb = 0;
        slot.AirLengthMs = ms;
        slot.WriteDuck(null);
        slot.WriteOverlay(null);
        slot.Note = VoiceSlotRules.PendingNote;
        Touch(hour, editedBy, editedFrom);
        await db.SaveChangesAsync(ct);
        await RetimeAsync(stationId, hour.HourStartUtc, ct);
        _log.LogInformation("Emplacement voice track {Slot} vidé (voice track #{Vt} retiré, heure {Hour:u}, station {Station}, par {Who})", slot.Id, removed, hour.HourStartUtc, stationId, hour.EditedBy);
        return await HourAsync(hour.Id, ct);
    }

    /// <summary>Emplacement, son heure (lignes suivies si <paramref name="tracked"/>) et le fuseau de la station, apres les refus communs.</summary>
    private async Task<(LogHourRow Hour, List<LogEntryRow> Rows, LogEntryRow Slot, TimeZoneInfo Tz)> LoadSlotAsync(RadioDbContext db, int stationId, long slotEntryId, bool tracked, CancellationToken ct)
    {
        var row = await db.LogEntries.AsNoTracking().FirstOrDefaultAsync(e => e.Id == slotEntryId && e.StationId == stationId, ct)
                  ?? throw new ArgumentException($"Ligne de log #{slotEntryId} inconnue");
        if (!row.IsVoiceSlot())
            throw new ArgumentException($"La ligne #{slotEntryId} (« {row.Title} ») n'est pas un emplacement voice track : posez une voix libre avant, après ou pendant elle.");
        var query = db.LogHours.Include(h => h.Entries);
        var hour = tracked ? await query.FirstAsync(h => h.Id == row.LogHourId, ct) : await query.AsNoTracking().FirstAsync(h => h.Id == row.LogHourId, ct);
        var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hour.HourStartUtc, DateTimeKind.Utc), tz);
        if (hour.State != 0)
            throw new InvalidOperationException($"L'heure de {local:dd/MM HH:mm} est déjà chargée dans la playlist d'antenne : sa voix ne se prépare plus ici (posez-la dans la playlist).");
        if (hour.HourStartUtc <= _utcNow())
            throw new InvalidOperationException($"L'heure de {local:dd/MM HH:mm} est commencée ou passée : sa voix ne se prépare plus.");
        var rows = hour.Entries.OrderBy(e => e.Position).ToList();
        return (hour, rows, rows.First(e => e.Id == slotEntryId), tz);
    }

    /// <summary>Ligne jouable qui precede l'emplacement dans son heure : ni commande (aucun temps d'antenne), ni emplacement vide ; null en tete d'heure.</summary>
    internal static LogEntryRow? PreviousAudible(IReadOnlyList<LogEntryRow> ordered, LogEntryRow slot)
    {
        for (int i = ordered.Count - 1; i >= 0; i--)
        {
            var r = ordered[i];
            if (r.Position >= slot.Position) continue;
            if (r.IsEmptyVoiceSlot() || AirTime.IsCommand(r.Kind, r.FilePath)) continue;
            return r;
        }
        return null;
    }

    /// <summary>Remet sur la ligne revisee par la prise de l'emplacement ses marqueurs d'avant (si elle est toujours dans l'heure), puis oublie la revision.</summary>
    private static void RestorePrevious(IReadOnlyList<LogEntryRow> rows, LogEntryRow slot)
    {
        if (VoiceSlotRevision.Read(slot) is { } rev && rows.FirstOrDefault(r => r.Id == rev.EntryId) is { } p)
        {
            p.SegueMs = rev.SegueMs;
            if (rev.FadeOutMs is { } f) p.FadeOutMs = f;
            p.IntroEndMs = rev.IntroEndMs;
            p.AirLengthMs = AirTime.LineMs(p.Kind, p.FilePath, Cues(p), p.DurationMs);
        }
        VoiceSlotRevision.Write(slot, null);
    }

    private static CuePointsDto Cues(LogEntryRow r) => new(r.CueInMs, r.CueOutMs, r.IntroEndMs, r.OutroStartMs, r.SegueMs, null, r.FadeOutMs, r.GainDb);

    /// <summary>Audit de l'heure (ADR-0031) : version, auteur, poste, date.</summary>
    private void Touch(LogHourRow hour, string? editedBy, string? editedFrom)
    {
        hour.Version++;
        hour.EditedBy = editedBy ?? "opérateur";
        hour.EditedFrom = editedFrom;
        hour.EditedAtUtc = _utcNow();
    }

    /// <summary>Recalcul de l'heure principale apres un remplissage ou un vidage : departs prevus, duree, ecart et conflits de duree, ecrans compris.</summary>
    private Task<int> RetimeAsync(int stationId, DateTime hourStartUtc, CancellationToken ct)
        => new SchedulingService(_db, _log).RetimeMainHoursAsync(stationId, hourStartUtc, hourStartUtc.AddHours(1), null, ct);

    private async Task<LogHourDto> HourAsync(long hourId, CancellationToken ct)
    {
        using var db = _db();
        return SchedulingMapping.ToDto(await db.LogHours.AsNoTracking().Include(h => h.Entries).FirstAsync(h => h.Id == hourId, ct));
    }


    // ------------------------------------------------------------------
    // Purge et liste
    // ------------------------------------------------------------------

    /// <summary>
    /// Supprime les voice tracks plus vieux que la retention qui ne sont plus references (log, playlist, creneau d'horloge ou cas d'un creneau
    /// Condition), et leurs fichiers.
    /// Seuls les fichiers ranges sous la racine VT sont concernes : un element Kind Voicetrack issu d'un scan (ScanRoot.DefaultKind)
    /// pointe vers la mediatheque de l'utilisateur et ne doit jamais etre efface par la purge. Retourne le nombre supprime.
    /// </summary>
    public async Task<int> PurgeAsync(int stationId, TimeSpan olderThan, CancellationToken ct = default)
    {
        if (olderThan < TimeSpan.Zero) throw new ArgumentOutOfRangeException(nameof(olderThan));
        var cutoff = DateTime.UtcNow - olderThan;
        using var db = _db();
        var stale = await db.MediaItems
            .Where(m => m.StationId == stationId && m.Kind == ItemKind.Voicetrack && m.AddedAt < cutoff
                        && !db.LogEntries.Any(e => e.MediaItemId == m.Id || e.OverlayMediaItemId == m.Id)
                        && !db.PlaylistEntries.Any(p => p.MediaItemId == m.Id || p.OverlayMediaItemId == m.Id)
                        && !db.ClockSlots.Any(s => s.MediaItemId == m.Id)
                        && !db.ClockSlotBranches.Any(b => b.MediaItemId == m.Id)) // element fixe d'un cas d'un creneau Condition (contrat 1.30)
            .ToListAsync(ct);
        if (stale.Count == 0) return 0;
        foreach (var m in stale)
        {
            if (!IsUnderRoot(m.FilePath)) continue;
            // Le fichier d'abord : s'il resiste, la ligne reste et on reessaiera a la prochaine purge.
            if (!TryDelete(m.FilePath)) continue;
            db.MediaItems.Remove(m);
        }
        int removed = db.ChangeTracker.Entries<MediaItem>().Count(e => e.State == EntityState.Deleted);
        await db.SaveChangesAsync(ct);
        _log.LogInformation("Purge des voice tracks station {Station} : {N} supprimé(s) (plus vieux que {Days:F0} j, non référencés)", stationId, removed, olderThan.TotalDays);
        return removed;
    }

    /// <summary>Voice tracks enregistres dans [fromUtc, toUtc[ (date d'enregistrement = AddedAt), du plus ancien au plus recent.</summary>
    public async Task<List<VoiceTrackDto>> ListAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.MediaItems.AsNoTracking()
            .Where(m => m.StationId == stationId && m.Kind == ItemKind.Voicetrack && m.AddedAt >= fromUtc && m.AddedAt < toUtc)
            .OrderBy(m => m.AddedAt).ThenBy(m => m.Id)
            .ToListAsync(ct);
        return rows.Select(ToDto).ToList();
    }

    public static VoiceTrackDto ToDto(MediaItem m)
        => new(m.Id, m.FilePath, m.DurationMs, m.EffectiveCues(), DateTime.SpecifyKind(m.AddedAt, DateTimeKind.Utc), VoiceTrackConventions.RecordedByFromComment(m.Comment), m.Title);

    // ------------------------------------------------------------------
    // Outils
    // ------------------------------------------------------------------


    /// <summary>
    /// Reserve un nom de fichier definitif libre (« yyyyMMdd-HHmmss-<nom sur>.wav », suffixe numerique en cas de collision) en creant
    /// son .tmp en mode CreateNew, et retourne le flux ouvert dessus. Un .tmp deja present (enregistrement concurrent ou reste d'un
    /// plantage) fait passer au nom suivant : il n'est jamais ecrase ni supprime.
    /// </summary>
    private static (string FinalPath, FileStream Tmp) OpenReservedFile(string dir, DateTime recordedAtUtc, string? proposed)
    {
        string stem = SafeSegment(Path.GetFileNameWithoutExtension(proposed ?? ""), "vt");
        if (stem.Length > 80) stem = stem[..80];
        string baseName = recordedAtUtc.ToString("yyyyMMdd-HHmmss", CultureInfo.InvariantCulture) + "-" + stem;
        const int maxAttempts = 1000;
        for (int n = 1; ; n++)
        {
            string path = Path.Combine(dir, n == 1 ? baseName + VoiceTrackConventions.FileExtension : $"{baseName}-{n}{VoiceTrackConventions.FileExtension}");
            if (File.Exists(path)) continue;
            string tmpPath = path + ".tmp";
            try
            {
                return (path, new FileStream(tmpPath, FileMode.CreateNew, FileAccess.Write, FileShare.None, 64 * 1024, FileOptions.Asynchronous));
            }
            catch (IOException) when (n < maxAttempts && File.Exists(tmpPath))
            {
                // Nom pris par un autre enregistrement : on essaie le suivant. Toute autre erreur d'E/S (disque plein, dossier disparu) remonte.
            }
        }
    }

    /// <summary>Vrai si le chemin est range sous la racine VT (comparaison de chemins complets, insensible a la casse sous Windows).</summary>
    internal bool IsUnderRoot(string? path)
    {
        if (string.IsNullOrWhiteSpace(path)) return false;
        string full;
        try { full = Path.GetFullPath(path); }
        catch (Exception ex) when (ex is ArgumentException or NotSupportedException or PathTooLongException) { return false; }
        var cmp = OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal;
        string root = _root.EndsWith(Path.DirectorySeparatorChar) ? _root : _root + Path.DirectorySeparatorChar;
        return full.StartsWith(root, cmp);
    }

    /// <summary>Segment de chemin sur : lettres, chiffres, '-', '_' et '.', sans separateur ni caractere de controle ; fallback si vide.</summary>
    internal static string SafeSegment(string? value, string fallback)
    {
        var sb = new StringBuilder();
        foreach (char ch in (value ?? "").Trim().Normalize(NormalizationForm.FormD))
        {
            if (CharUnicodeInfo.GetUnicodeCategory(ch) == UnicodeCategory.NonSpacingMark) continue;
            if (ch < 128 && (char.IsLetterOrDigit(ch) || ch is '-' or '_' or '.')) sb.Append(ch);
            else if (char.IsWhiteSpace(ch) || ch is '\'' or '/' or '\\') sb.Append('_');
        }
        string s = sb.ToString().Trim('.', '_', '-');
        return s.Length == 0 ? fallback : s;
    }

    private bool TryDelete(string path)
    {
        try
        {
            if (File.Exists(path)) File.Delete(path);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            _log.LogWarning(ex, "Voice track : suppression impossible de {Path}", path);
            return false;
        }
    }

    /// <summary>Lit le chunk « fmt » d'un WAV (RIFF) : frequence, canaux, bits. Null si l'entete n'est pas reconnue ; jamais d'exception.</summary>
    internal static (int? SampleRate, int? Channels, int? Bits) ReadWavFormat(string path)
    {
        try
        {
            using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
            Span<byte> head = stackalloc byte[12];
            if (fs.Read(head) < 12 || !head[..4].SequenceEqual("RIFF"u8) || !head[8..12].SequenceEqual("WAVE"u8)) return (null, null, null);
            Span<byte> chunk = stackalloc byte[8];
            Span<byte> fmt = stackalloc byte[16];
            while (fs.Read(chunk) == 8)
            {
                uint len = BinaryPrimitives.ReadUInt32LittleEndian(chunk[4..]);
                if (chunk[..4].SequenceEqual("fmt "u8))
                {
                    if (len < 16 || fs.Read(fmt) < 16) return (null, null, null);
                    int channels = BinaryPrimitives.ReadUInt16LittleEndian(fmt[2..]);
                    int rate = (int)BinaryPrimitives.ReadUInt32LittleEndian(fmt[4..]);
                    int bits = BinaryPrimitives.ReadUInt16LittleEndian(fmt[14..]);
                    return (rate > 0 ? rate : null, channels > 0 ? channels : null, bits > 0 ? bits : null);
                }
                long next = fs.Position + len + (len & 1);
                if (next > fs.Length) break;
                fs.Position = next;
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        return (null, null, null);
    }
}
