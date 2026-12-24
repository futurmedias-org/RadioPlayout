using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Heure deja chargee dans la playlist d'antenne : <see cref="SchedulingService.SetHourFreeAsync"/> ne la marque pas, la station qui tient la playlist s'en charge
/// (<see cref="LogLoader.SetLoadedHourFreeAsync"/>, contrat 1.31). Sans station a l'antenne dans ce processus, le refus d'avant (409).
/// </summary>
public sealed class LoadedHourFreeException(string message) : InvalidOperationException(message);

/// <summary>
/// Heure libre, suite (contrat 1.31, complement ADR-0011 du 2026-11-17) : marquer une heure deja chargee, savoir si une heure libre est a
/// l'antenne (evenements a heure fixe), et la meme regle sur la playlist du flux de secours. Fichier a part : le chargement et « Régénérer la suite » n'y sont pas.
/// </summary>
public sealed partial class LogLoader
{
    /// <summary>Issue du marquage d'une heure chargee : refus (phrase d'operateur) ou nombre de lignes de la playlist dont l'heure imposee a ete retiree.</summary>
    public sealed record LoadedHourFree(bool Ok, string? Refusal = null, int Retimed = 0);

    /// <summary>
    /// Marque (ou demarque) heure libre une heure principale deja chargee dans la playlist d'antenne, tant qu'elle n'a pas commence (contrat 1.31).
    /// Refus avec la raison : heure passee ou deja commencee (une de ses lignes partie, sautee, engagee par le moteur ou qui part dans moins de
    /// <see cref="FreeHourOnAirRules.ImminentGuard"/>), plus aucune de ses lignes a venir, heure suivante deja chargee (comme pour une heure planifiee). Marquer
    /// applique la regle de l'heure libre a ses lignes en attente : heures fixes et souples retirees, sauf celle de sa premiere ligne du log (son top) ; demarquer
    /// ne remet rien (comme pour une heure planifiee). La base d'abord (marque, heures du log, duree et conflits, version, auteur), la playlist ensuite, en une
    /// fois, si elle n'a pas bouge depuis la lecture (sinon la base est remise comme avant). La garde de recalage connait aussitot la marque : l'heure suivante,
    /// chargee plus tard (H:45), reprend calee sur sa fin.
    /// </summary>
    public async Task<LoadedHourFree> SetLoadedHourFreeAsync(int stationId, PlaylistStore store, DateTime hourStartUtc, bool isFree, Func<DateTime> utcNow,
        Func<PlaylistEditContext>? editContext = null, string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        var h = FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        await _gate.WaitAsync(ct);
        try
        {
            var now = utcNow();
            using var db = _db();
            var row = await db.LogHours.Include(x => x.Entries)
                .FirstOrDefaultAsync(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h, ct);
            if (row is null) return new(false, "cette heure n'est pas encore générée : générez la programmation d'abord.");
            var station = await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct);
            var tz = GridResolver.FindTimeZone(station);
            string label = LocalText(h, tz, "HH") + " h";
            string verb = isFree ? "marquée" : "démarquée";
            if (row.State != 1) return new(false, $"l'heure de {label} n'est plus chargée dans la playlist d'antenne : réessayez.");
            if (row.IsFree == isFree)
            {
                // Deja dans l'etat demande en base : rien a ecrire. Une heure libre dont la playlist n'a pas suivi (redemarrage entre la base et l'ecriture differee
                // de la playlist, remise en etat de la base en echec) est reparee ici : retrait des heures imposees sur ses lignes en attente, idempotent.
                _freeKnown[(stationId, h)] = isFree;
                return new(true, null, isFree ? RepairFreeHourTimes(store, h, TopEntryId(row.Entries), now, editContext?.Invoke()) : 0);
            }
            if (h.AddHours(1) <= now) return new(false, $"l'heure de {label} est passée : elle ne peut plus être {verb} heure libre.");
            if (await db.LogHours.AsNoTracking().AnyAsync(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h.AddHours(1) && x.State == 1, ct))
                return new(false, $"l'heure qui suit celle de {label} est déjà chargée dans la playlist d'antenne : {label} ne peut plus être {verb} heure libre. "
                    + "Retirez d'abord l'heure suivante de la playlist (elle reviendra à son heure), puis réessayez.");

            var snap = store.Playlist.With(list => list.Select(e => e.Clone()).ToList());
            var mine = snap.Where(e => e.LogHourUtc == h).ToList();
            if (mine.Any(e => !e.IsPending)) return new(false, $"l'heure de {label} a déjà commencé à l'antenne : elle ne peut plus être {verb} heure libre.");
            if (mine.Count == 0) return new(false, $"plus aucune ligne de l'heure de {label} n'est à venir dans la playlist d'antenne : rien à {(isFree ? "marquer" : "démarquer")}.");
            var ctx = editContext?.Invoke();
            if (StartsSoon(snap, mine, h, now, ctx) is { } why) return new(false, $"l'heure de {label} {why} : elle ne peut plus être {verb} heure libre.");

            // Lignes de la playlist dont l'heure imposee est retiree : toutes celles de l'heure, sauf la premiere ligne du log (son top).
            var byEntry = row.Entries.Where(r => r.PlaylistEntryId is not null).GroupBy(r => r.PlaylistEntryId!.Value).ToDictionary(g => g.Key, g => g.First());
            var strip = isFree
                ? mine.Where(e => e.Timing != EntryTiming.Normal && !(byEntry.TryGetValue(e.Id, out var r) && r.Position == 0)).Select(e => e.Id).ToHashSet()
                : new HashSet<long>();

            // 1) La base d'abord : marque, heures du log, duree et conflits, audit de l'heure.
            var before = (row.IsFree, row.Version, row.EditedBy, row.EditedFrom, row.EditedAtUtc, row.IsManuallyEdited, row.ConflictsJson, row.PlannedMs, row.DeltaMs);
            var rowTimes = row.Entries.ToDictionary(r => r, r => (r.Timing, r.FixedTimeUtc));
            row.IsFree = isFree;
            if (isFree)
                foreach (var r in row.Entries.Where(r => r.Position >= 1 && r.Timing != (int)EntryTiming.Normal)) { r.Timing = (int)EntryTiming.Normal; r.FixedTimeUtc = null; }
            row.IsManuallyEdited = true;
            row.Version++;
            row.EditedBy = editedBy ?? "opérateur";
            row.EditedFrom = editedFrom;
            row.EditedAtUtc = now;
            var after = snap.Select(e =>
            {
                if (!strip.Contains(e.Id)) return e;
                var c = e.Clone();
                c.Timing = EntryTiming.Normal; c.FixedTimeUtc = null;
                return c;
            }).ToList();
            IReadOnlyList<ScreenBreak> screens = _scheduling is null ? Array.Empty<ScreenBreak>() : await _scheduling.ScreensToComeAsync(stationId, h, now, ct);
            var (plannedMs, deltaMs, _) = ProjectHour(after, h, now, screens);
            row.PlannedMs = plannedMs;
            row.DeltaMs = deltaMs;
            var conflicts = SchedulingMapping.ConflictsFromJson(row.ConflictsJson).Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun)).ToList();
            if (isFree) SchedulingService.FreeHourDuration(h, plannedMs, conflicts, tz);
            else if (await OrdinaryOverrunAsync(db, stationId, h, deltaMs, ct) is { } overrun) conflicts.Add(overrun);
            string by = $"{row.EditedBy}{(editedFrom is null ? "" : $" ({editedFrom})")}";
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, h, null,
                $"{(isFree ? "Passée en heure libre" : "Rendue ordinaire")} une fois chargée, le {LocalText(now, tz, "dd/MM")} à {LocalText(now, tz, "HH:mm")} par {by} · v{row.Version}"
                    + (strip.Count == 0 ? "" : $" : {strip.Count} heure(s) fixe(s) ou souple(s) retirée(s) dans la playlist d'antenne"),
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info),
                $"v{row.Version} · {row.EditedBy}{(editedFrom is null ? "" : " @ " + editedFrom)} · {now:u}"));
            row.ConflictsJson = SchedulingMapping.ConflictsToJson(conflicts);
            try { await db.SaveChangesAsync(ct); }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                _log.LogWarning("Heure {Hour:HH:mm} UTC : marque heure libre non enregistree, playlist inchangee : {Error}", h, ex.Message);
                return new(false, $"le log de l'heure de {label} n'a pas pu être enregistré : rien n'a changé, réessayez.");
            }

            // 2) Puis la playlist, en une fois, si l'heure n'a pas bouge depuis la lecture (aucune ligne partie, meme ordre, rien d'engage).
            bool applied = store.Playlist.With(list =>
            {
                var live = list.Where(e => e.LogHourUtc == h).ToList();
                if (live.Any(e => !e.IsPending) || !live.Select(e => e.Id).SequenceEqual(mine.Select(e => e.Id))) return false;
                if (editContext?.Invoke() is { IsCommitted: { } committed } && live.Any(e => committed(e.Id))) return false;
                foreach (var e in live.Where(e => strip.Contains(e.Id))) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; }
                return true;
            });
            if (!applied)
            {
                (row.IsFree, row.Version, row.EditedBy, row.EditedFrom, row.EditedAtUtc, row.IsManuallyEdited, row.ConflictsJson, row.PlannedMs, row.DeltaMs) = before;
                foreach (var (r, t) in rowTimes) (r.Timing, r.FixedTimeUtc) = t;
                try { await db.SaveChangesAsync(CancellationToken.None); }
                catch (Exception ex) { _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : marque heure libre non remise apres un refus", h); }
                return new(false, $"l'antenne a avancé pendant le geste (une ligne de {label} est partie ou a bougé) : rien n'a changé, réessayez.");
            }
            _freeKnown[(stationId, h)] = isFree; // la garde de recalage le sait sans relire la base
            if (strip.Count > 0) store.Playlist.Mutate(_ => { });
            _log.LogInformation("Heure {Hour:HH:mm} UTC deja chargee {What} par {By} : {N} heure(s) imposee(s) retiree(s) dans la playlist", h,
                isFree ? "passee en heure libre" : "rendue ordinaire", row.EditedBy, strip.Count);
            return new(true, null, strip.Count);
        }
        finally { _gate.Release(); }
    }

    /// <summary>
    /// Ligne de playlist du top d'une heure libre, comme au chargement et au marquage : la ligne de position 0 du log, quelle que soit son heure (souple, fixe a
    /// :00:05) et sa place dans la playlist (une ligne deplacee devant elle n'y change rien). Un emplacement voice track vide en tete, retire au chargement, passe
    /// son heure a la ligne suivante : c'est elle alors. Null si la premiere ligne du log n'est pas dans la playlist (sautee, retiree) : plus de top a garder.
    /// </summary>
    internal static long? TopEntryId(IEnumerable<LogEntryRow> rows)
    {
        foreach (var r in rows.OrderBy(r => r.Position))
        {
            if (r.PlaylistEntryId is { } id) return id;
            if (!r.IsEmptyVoiceSlot()) return null;
        }
        return null;
    }

    /// <summary>
    /// Reparation d'une heure libre chargee dont la playlist a garde des heures imposees (marquage a moitie applique : redemarrage entre la base et l'ecriture
    /// differee de la playlist, remise en etat de la base en echec). Sur ses lignes en attente, toute heure fixe ou souple est retiree, sauf celle de son top
    /// (<paramref name="topId"/>, <see cref="TopEntryId"/> : la meme regle que le chargement et le marquage) ; jamais une ligne deja prechargee, engagee par le
    /// moteur (<paramref name="ctx"/>) ou dont l'heure fixe tombe dans moins de <see cref="LoadedHourTail.HardGuard"/>. Idempotent : sans heure imposee a retirer,
    /// rien ne change (le cas d'une heure marquee au planning). Rend le nombre de lignes retouchees.
    /// </summary>
    internal int RepairFreeHourTimes(PlaylistStore store, DateTime f, long? topId, DateTime nowUtc, PlaylistEditContext? ctx = null)
    {
        int n = store.Playlist.With(list =>
        {
            int count = 0;
            foreach (var e in list.Where(e => e.LogHourUtc == f))
            {
                if (!e.IsPending || e.Timing == EntryTiming.Normal || e.Id == topId) continue;
                if (e.Status == EntryStatus.Loaded || ctx?.IsCommitted?.Invoke(e.Id) == true) continue;
                var at = e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc;
                if (at is { } t && t - nowUtc < LoadedHourTail.HardGuard) continue;
                e.Timing = EntryTiming.Normal;
                e.FixedTimeUtc = null;
                count++;
            }
            return count;
        });
        if (n == 0) return 0;
        store.Playlist.Mutate(_ => { });
        _log.LogWarning("Heure libre {Hour:HH:mm} UTC : {N} heure(s) imposee(s) restee(s) dans la playlist (marquage a moitie applique), retiree(s)", f, n);
        return n;
    }

    /// <summary>
    /// Garde : reparation des heures libres actives (<see cref="RepairFreeHourTimes"/>), le top relu dans le log de chaque heure (une lecture par heure libre
    /// active, seulement quand il y en a une).
    /// </summary>
    private async Task<int> RepairActiveFreeHoursAsync(RadioDbContext db, int stationId, PlaylistStore store, IEnumerable<DateTime> active, DateTime nowUtc, CancellationToken ct)
    {
        int changed = 0;
        foreach (var f in active)
        {
            var rows = await db.LogEntries.AsNoTracking().Where(e => e.StationId == stationId && e.LogHour!.LogListId == LogListDto.MainId && e.LogHour.HourStartUtc == f && e.LogHour.State == 1)
                .ToListAsync(ct);
            if (rows.Count == 0) continue; // heure pas chargee (ou supprimee) : rien a reparer
            changed += RepairFreeHourTimes(store, f, TopEntryId(rows), nowUtc);
        }
        return changed;
    }

    /// <summary>
    /// Au demarrage de la station : la marque des heures deja dans la playlist (rechargee de la base) entre dans la memoire de la garde, en une lecture. Une heure
    /// libre chargee avant un redemarrage est ainsi connue tout de suite, en ASSIST aussi, sans lecture au moment d'un evenement. Ne recule jamais une valeur posee.
    /// </summary>
    public async Task WarmFreeHoursAsync(int stationId, PlaylistStore store, CancellationToken ct = default)
    {
        var hours = store.Playlist.With(list => list.Where(e => e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().ToList());
        if (hours.Count > 0) await KnownFreeAsync(stationId, hours, ct);
    }

    /// <summary>
    /// L'heure a-t-elle deja commence pour un geste ? Une de ses lignes est engagee par le moteur, ou sa premiere ligne part dans moins de
    /// <see cref="FreeHourOnAirRules.ImminentGuard"/> (projection de ce qui passe avant elle, son heure imposee comprise). Rend la raison, null sinon.
    /// </summary>
    private static string? StartsSoon(IReadOnlyList<PlaylistEntry> snap, IReadOnlyList<PlaylistEntry> mine, DateTime h, DateTime now, PlaylistEditContext? ctx)
    {
        if (ctx?.IsCommitted is { } committed && mine.Any(e => committed(e.Id))) return "part déjà à l'antenne";
        var (_, _, beforeEnd) = ProjectBeforeHour(snap, h, new HashSet<DateTime>(), now);
        var first = mine[0];
        var start = AirTime.NextStartAt(beforeEnd, TimeSpan.Zero, first.Timing, first.Timing == EntryTiming.Hard ? first.HardStartUtc : first.FixedTimeUtc);
        if (start < now) start = now;
        return start - now < FreeHourOnAirRules.ImminentGuard ? $"part dans moins de {(int)FreeHourOnAirRules.ImminentGuard.TotalSeconds} secondes" : null;
    }

    /// <summary>Heure rendue ordinaire : son conflit de duree redevient celui d'une heure ordinaire (au-dela de la tolerance de la station).</summary>
    private static async Task<ScheduleConflictDto?> OrdinaryOverrunAsync(RadioDbContext db, int stationId, DateTime h, int deltaMs, CancellationToken ct)
    {
        var tolSec = await db.RotationRules.AsNoTracking().Where(r => r.StationId == stationId).Select(r => (int?)r.HourToleranceSec).FirstOrDefaultAsync(ct) ?? 0;
        if (deltaMs <= Math.Max(0, tolSec) * 1000) return null;
        var severity = deltaMs > 180_000 ? ConflictSeverity.Warning : ConflictSeverity.Info;
        return new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, severity, h, null,
            $"L'heure dépasse 60:00 de {HourTiming.Fmt(TimeSpan.FromMilliseconds(deltaMs))} dans la playlist d'antenne : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
            ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourOverrun, severity), $"rendue ordinaire une fois chargée · tolérance {tolSec} s");
    }

    // ------------------------------------------------------------------ evenements a heure fixe (complement ADR-0011 du 2026-11-17)

    /// <summary>
    /// Heure libre a l'antenne, pour les evenements a heure fixe : la ligne qui joue est d'une heure libre, ou hors log a la suite d'une heure libre (ecran
    /// insere, ajout a la main) sans qu'aucune ligne d'une heure suivante soit partie. Un bouche-trou a l'antenne n'en est pas : l'heure libre a fini, il comble le
    /// trou devant une heure fixe. Rend le debut de cette heure libre, null sinon (rien a l'antenne, heure ordinaire, bouche-trou). Decision en memoire : une
    /// lecture de la base seulement pour une heure encore inconnue de la garde (une fois).
    /// </summary>
    public async Task<DateTime?> FreeHourOnAirAsync(int stationId, PlaylistStore store, CancellationToken ct = default)
    {
        var hour = store.Playlist.With(list =>
        {
            int p = list.FindLastIndex(e => e.Status == EntryStatus.Playing);
            if (p >= 0 && list[p].Origin == EntryOrigin.Filler) return null;
            for (int i = p; i >= 0; i--) if (list[i].LogHourUtc is { } lh) return (DateTime?)lh;
            return null;
        });
        if (hour is not { } f) return null;
        var free = await KnownFreeAsync(stationId, new[] { f }, ct);
        return free.Contains(f) ? f : null;
    }

    // ------------------------------------------------------------------ flux de secours (complement ADR-0011 du 2026-11-17)

    /// <summary>Heures fixes et souples internes d'une heure libre retirees (position 1 et plus), comme au chargement : pour une heure que le secours charge.</summary>
    internal static void StripFreeHourTimesOffline(IReadOnlyList<LogEntryRow> rows, IReadOnlyList<PlaylistEntry> entries) => StripFreeHourTimes(rows, entries);

    /// <summary>
    /// La regle de l'heure libre sur une playlist sans base (flux de secours, sous le verrou de sa playlist) : chaque heure <c>y</c> en attente, pas encore
    /// partie, qui suit une heure libre (<paramref name="freeHours"/>) encore a l'antenne ou en attente, et que cette heure libre deborde (meme projection
    /// <see cref="ProjectBeforeHour"/> et meme regle que le chargement, sans les ecrans que leur evenement inserera : le secours n'execute pas d'action) :
    /// <list type="bullet">
    /// <item>ordinaire : les lignes prevues avant la reprise sortent de la playlist (<see cref="FreeHourRules.ResumeIndex"/>, jamais au milieu d'un ecran) ; toute
    /// heure imposee deja passee a la reprise est retiree (son top compris) ; un repere souple atteint en avance perd son heure ; une ligne hors log a heure
    /// imposee avant la reprise passe a la reprise ;</item>
    /// <item>libre elle aussi : elle suit, sans heure imposee.</item>
    /// </list>
    /// Une heure que l'heure libre ne deborde pas (ou qui a deja ete calee par le serveur) ne change pas. <paramref name="only"/> : heures a traiter (null =
    /// toutes). Rend les heures entierement couvertes (plus aucune ligne) et le nombre de lignes retirees ou retouchees ; rien sans heure libre.
    /// </summary>
    internal static (List<DateTime> Covered, int Changed) ApplyFreeHoursOffline(List<PlaylistEntry> list, IReadOnlySet<DateTime> freeHours, DateTime nowUtc,
        IReadOnlySet<DateTime>? only = null)
    {
        var covered = new List<DateTime>();
        if (freeHours.Count == 0) return (covered, 0);
        int changed = 0;
        var hours = list.Where(e => e.IsPending && e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().OrderBy(x => x).ToList();
        foreach (var y in hours)
        {
            if (only is not null && !only.Contains(y)) continue;
            if (list.Any(e => e.LogHourUtc == y && !e.IsPending)) continue; // deja partie : rien n'y est recale sur le secours
            if (!list.Any(e => (e.IsPending || e.Status == EntryStatus.Playing) && e.LogHourUtc is { } f && f < y && freeHours.Contains(f))) continue;
            var (freeEnd, _, resumeAt) = ProjectBeforeHour(list, y, freeHours, nowUtc);
            if (freeEnd is not { } end || end <= y || resumeAt <= y) continue;
            var mine = list.Where(e => e.IsPending && e.LogHourUtc == y).ToList();
            bool yFree = freeHours.Contains(y);
            int n = 0;
            if (!yFree)
            {
                var screenKeys = new Dictionary<string, int>(StringComparer.Ordinal);
                int? Key(string? screen) => screen is null ? null : screenKeys.TryGetValue(screen, out int k) ? k : screenKeys[screen] = screenKeys.Count + 1;
                n = FreeHourRules.ResumeIndex(mine.Select(e => (e.ScheduledAtUtc ?? e.FixedTimeUtc ?? y, (int)e.AirLength.TotalMilliseconds, Key(e.Screen))).ToList(), resumeAt);
            }
            var removed = mine.Take(n).Select(e => e.Id).ToHashSet();
            list.RemoveAll(e => removed.Contains(e.Id));
            changed += removed.Count;
            var kept = mine.Skip(n).ToList();
            foreach (var e in kept)
            {
                var t = e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc;
                if (e.Timing != EntryTiming.Normal && (yFree || t is null || t <= resumeAt)) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; changed++; }
            }
            changed += FreeIntruders(list, y, resumeAt);
            if (kept.Count == 0) { covered.Add(y); continue; }
            int firstIdx = list.FindIndex(e => e.Id == kept[0].Id);
            changed += SoftNeverWaits(list.Skip(firstIdx).Where(e => e.IsPending).TakeWhile(e => e.LogHourUtc is null || e.LogHourUtc == y).ToList(), resumeAt);
        }
        return (covered, changed);
    }
}
