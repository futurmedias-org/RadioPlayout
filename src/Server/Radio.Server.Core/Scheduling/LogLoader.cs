using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Charge les heures de log planifiees dans la playlist de l'antenne, dans l'ordre, jusqu'a un horizon.
/// La base est marquee avant l'ajout en playlist : si elle est injoignable, rien n'est charge (pas de doublon
/// possible au prochain passage) et l'antenne continue sur ce qu'elle a deja.
/// Seule la liste principale est chargee ici : les ecrans (listes separees, ADR-0020) sont inseres par leur evenement InsertList, sauf ceux
/// qu'un creneau Ecran a recopies dans l'heure (complement ADR-0011 du 2026-09-30) : leurs lignes arrivent avec l'heure et leur heure d'ecran
/// passe chargee.
/// Demarrage a froid en cours d'heure (playlist vide, heure deja entamee) : les lignes dont l'heure planifiee est passee sont
/// sautees (etat 3) pour rejoindre l'horaire, au lieu de rejouer l'heure depuis son debut et de decaler toute la journee.
/// Complement ADR-0011 du 2026-09-27 : l'heure est inseree a sa place (<see cref="Playlist.InsertHour"/> : apres ce qui la precede,
/// avant ce qui est prevu plus tard), jamais deux fois (etat en base, heure deja presente en playlist, appels serialises : chargement
/// periodique et bouton « Charger l'heure suivante » passent par la meme porte), 15 min a l'avance par defaut pour que l'heure fixe
/// du debut d'heure soit prechargee a temps.
/// Une heure principale vide, jamais retouchee, est regeneree d'apres la grille juste avant son chargement (station creee avant ses horloges).
/// </summary>
public sealed partial class LogLoader
{
    /// <summary>Horizon par defaut du chargement automatique (--horizon) : l'heure suivante arrive vers H:45.</summary>
    public static readonly TimeSpan DefaultHorizon = TimeSpan.FromMinutes(15);

    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;
    private readonly Action<IncidentDto>? _incident;
    private readonly SchedulingService? _scheduling;
    private readonly SemaphoreSlim _gate = new(1, 1);
    private readonly HashSet<(int Station, DateTime Hour)> _refillTried = new();

    /// <param name="raiseIncident">Incidents du chargement (voice track non enregistree retiree de l'heure) ; null = journal seulement.</param>
    /// <param name="scheduling">Regeneration d'une heure principale vide juste avant son chargement ; null = chargee telle quelle.</param>
    public LogLoader(Func<RadioDbContext> db, ILogger? log = null, Action<IncidentDto>? raiseIncident = null, SchedulingService? scheduling = null)
    {
        _db = db;
        _log = log ?? NullLogger.Instance;
        _incident = raiseIncident;
        _scheduling = scheduling;
    }

    /// <summary>Resultat d'un chargement a la demande : lignes ajoutees et heure chargee (null = plus rien de planifie).</summary>
    public sealed record NextHourLoad(int Added, DateTime? HourStartUtc);

    /// <summary>
    /// Charge des maintenant la prochaine heure planifiee de la liste principale (bouton « Charger l'heure suivante » de la playlist), sans
    /// attendre l'horizon automatique. Les heures dues avant elle partent avec (meme regle et meme insertion que le chargement automatique).
    /// </summary>
    public async Task<NextHourLoad> LoadNextHourAsync(int stationId, PlaylistStore store, DateTime nowUtc, CancellationToken ct = default)
    {
        DateTime? next;
        using (var db = _db())
        {
            var lo = nowUtc.AddHours(-1);
            // Jamais plus loin que l'heure d'apres : pendant un trou de programmation, le bouton chargeait la premiere heure planifiee
            // des jours plus tard, qui etait ensuite marquee chargee et sautee le moment venu (silence a minuit le 01/10).
            var limit = new DateTime(nowUtc.Year, nowUtc.Month, nowUtc.Day, nowUtc.Hour, 0, 0, DateTimeKind.Utc).AddHours(2);
            next = await db.LogHours.Where(h => h.StationId == stationId && h.LogListId == 0 && h.State == 0 && h.HourStartUtc >= lo && h.HourStartUtc <= limit)
                .OrderBy(h => h.HourStartUtc).Select(h => (DateTime?)h.HourStartUtc).FirstOrDefaultAsync(ct);
        }
        if (next is null) return new NextHourLoad(0, null);
        var horizon = next.Value - nowUtc + TimeSpan.FromMinutes(1);
        if (horizon < TimeSpan.FromMinutes(1)) horizon = TimeSpan.FromMinutes(1);
        int added = await LoadDueHoursAsync(stationId, store, nowUtc, horizon, ct);
        return new NextHourLoad(added, next);
    }

    /// <summary>Issue de « Charger une heure » : lignes a jouer ajoutees, lignes arrivees expirees, lignes a venir remplacees, ou la raison du refus.</summary>
    public sealed record HourLoad(bool Ok, int Added, int Expired, int Replaced = 0, string? Refusal = null);

    /// <summary>
    /// « Charger une heure » du poste (complement ADR-0011 du 2026-11-04) : l'heure principale <paramref name="hourStartUtc"/>, chargee ou non.
    /// <list type="bullet">
    /// <item>L'heure en cours <b>remplace tout ce qui reste a venir</b> (l'element a l'antenne va au bout) ; les heures a venir ainsi retirees
    /// reviennent a leur heure (H:45). Calee sur l'heure (<paramref name="atCurrentTime"/>), la reference est l'instant ou l'element a
    /// l'antenne laissera la place : les lignes dont la suivante aura deja du commencer arrivent « expirées » (sautees, jamais jouees) et
    /// l'heure reprend a la ligne prevue a cet instant, les heures fixes plus loin dans l'heure gardees.</item>
    /// <item>Une autre heure part en suivant, devant ce qui reste a venir, et remplace seulement ses propres lignes encore a venir.</item>
    /// </list>
    /// En entier, l'heure perd ses heures fixes (hors de sa place, un top ferait attendre ou sauter). Une heure vide est d'abord regeneree
    /// d'apres la grille. Rien n'est retire de la playlist tant que l'heure demandee n'est pas jouable.
    /// </summary>
    public async Task<HourLoad> LoadHourAsync(int stationId, PlaylistStore store, DateTime hourStartUtc, DateTime nowUtc, bool atCurrentTime, CancellationToken ct = default)
    {
        var hour = FloorHour(hourStartUtc);
        bool replaceAll = hour == FloorHour(nowUtc);
        await _gate.WaitAsync(ct);
        try
        {
            if (_scheduling is not null) await RefillEmptyHoursAsync(stationId, hour, hour.AddHours(1), ct);
            using var db = _db();
            var row = await db.LogHours.Include(h => h.Entries)
                .FirstOrDefaultAsync(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.HourStartUtc == hour, ct);
            if (row is null) return new HourLoad(false, 0, 0, Refusal: "heure pas encore générée : générez la programmation d'abord");
            var allRows = row.Entries.OrderBy(e => e.Position).ToList();
            if (allRows.Count == 0) return new HourLoad(false, 0, 0, Refusal: "heure vide : la grille ne lui donne aucune horloge");

            // Calee sur l'heure : meme regle que la reprise en cours d'heure (une ligne expire quand la suivante aurait deja du commencer), a
            // l'instant ou l'heure partira vraiment (fin de l'element a l'antenne quand elle remplace la suite).
            var startsAt = atCurrentTime && replaceAll ? HandoverUtc(store.Playlist, nowUtc) : nowUtc;
            int expired = 0;
            if (atCurrentTime)
                while (expired < allRows.Count)
                {
                    var r = allRows[expired];
                    var end = expired + 1 < allRows.Count ? allRows[expired + 1].ScheduledAtUtc : r.ScheduledAtUtc.AddMilliseconds(r.AirLengthMs > 0 ? r.AirLengthMs : r.DurationMs);
                    if (end > startsAt) break;
                    expired++;
                }
            if (expired == allRows.Count) return new HourLoad(false, 0, 0, Refusal: "toutes les lignes de cette heure sont passées : chargez-la en entier");

            var codes = await ScreenCodesAsync(db, stationId, allRows, ct);
            var rows = allRows;
            var entries = rows.Select(r => ToEntry(r, hour, codes)).ToList();
            var incidents = new List<IncidentDto>();
            if (rows.Any(r => r.IsEmptyVoiceSlot()))
            {
                var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
                (rows, entries) = DropEmptyVoiceSlots(allRows, rows, entries, tz, nowUtc, incidents);
            }
            var expiredRows = allRows.Take(expired).ToHashSet();
            for (int i = 0; i < rows.Count; i++)
            {
                if (!expiredRows.Contains(rows[i])) continue;
                entries[i].Status = EntryStatus.Skipped;
                entries[i].Note = string.IsNullOrEmpty(entries[i].Note) ? "expiré" : entries[i].Note + " · expiré";
            }
            int firstPlay = entries.FindIndex(e => e.Status != EntryStatus.Skipped);
            if (firstPlay < 0) return new HourLoad(false, 0, 0, Refusal: "toutes les lignes de cette heure sont passées : chargez-la en entier");
            for (int i = 0; i < entries.Count; i++)
            {
                // Hors de sa place, une heure fixe ferait attendre ou sauter : l'heure entiere part a la suite. Calee, la ligne due au depart part
                // tout de suite (son heure est passee) ; les heures fixes plus loin dans l'heure restent.
                var e = entries[i];
                bool due = i == firstPlay && (e.FixedTimeUtc ?? e.ScheduledAtUtc ?? DateTime.MinValue) <= startsAt;
                if (!atCurrentTime || due || e.Status == EntryStatus.Skipped) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; }
            }
            int skippedCount = entries.Count(e => e.Status == EntryStatus.Skipped);

            // 1) base d'abord, comme le chargement automatique, d'un seul tenant et seulement si l'heure est telle qu'elle a ete lue (relecture de)
            // . Rien n'est retire de la playlist avant : modifiee entre-temps, ou ecriture en echec, la playlist reste telle quelle.
            row.State = 1;
            row.LoadedVersion = row.Version; row.DroppedEntryIds = null; // la playlist joue cette version du log
            for (int i = 0; i < rows.Count; i++) rows[i].State = entries[i].Status == EntryStatus.Skipped ? 3 : 1;
            if (!await SaveTakenHourAsync(db, row, ct))
                return new HourLoad(false, 0, 0, Refusal: "l'heure vient d'être modifiée ou chargée ailleurs : relisez-la, puis recommencez");

            // L'heure est jouable et ecrite : ce qu'elle remplace part maintenant (tout ce qui reste a venir pour l'heure en cours, sinon ses propres lignes).
            var removedHours = store.Playlist.With(list => list.Where(e => e.IsPending && e.LogHourUtc is not null && (replaceAll || e.LogHourUtc == hour))
                .Select(e => e.LogHourUtc!.Value).Distinct().ToList());
            int replaced = replaceAll ? store.Playlist.ClearPending() : store.Playlist.RemovePending(e => e.LogHourUtc == hour);
            RaiseIncidents(incidents);
            // 2) puis playlist, en un seul ajout groupe
            var inserted = store.Playlist.InsertHourNext(hour, entries);
            if (inserted.Count == 0) return new HourLoad(false, 0, 0, replaced, "des lignes de cette heure viennent d'arriver dans la playlist");
            for (int i = 0; i < rows.Count; i++) rows[i].PlaylistEntryId = inserted[i].Id;
            try
            {
                var screenIds = allRows.Where(r => r.ScreenListId is not null).Select(r => r.ScreenListId!.Value).Distinct().ToList();
                if (screenIds.Count > 0) await MarkScreensLoadedAsync(db, stationId, hour, allRows, screenIds, ct);
                await db.SaveChangesAsync(ct);
            }
            catch (Exception ex) { _log.LogWarning(ex, "Identifiants de playlist non enregistres pour l'heure {Hour}", hour); }
            // Les heures a venir remplacees reviennent a leur heure (H:45).
            await ReleaseCoreAsync(stationId, store, removedHours.Where(h => h != hour), nowUtc, ct);
            _log.LogInformation("Heure {Hour:HH:mm} UTC chargee a la demande{Mode} : {N} element(s) a jouer, {Expired} expire(s), {Replaced} remplace(s) ({Clock})", hour,
                atCurrentTime ? " (calee sur l'heure)" : " (entiere)", inserted.Count - skippedCount, skippedCount, replaced, row.ClockName);
            return new HourLoad(true, inserted.Count - skippedCount, skippedCount, replaced);
        }
        finally { _gate.Release(); }
    }

    /// <summary>
    /// « Régénérer la suite » d'une heure principale chargee dans la playlist d'antenne (contrat 1.26, complement ADR-0011 du 2026-11-08).
    /// <paramref name="confirmed"/> faux : apercu, rien n'est ecrit ni retire (avec l'empreinte de la lecture, <see cref="LoadedHourTail.Token"/>). Sinon la
    /// suite de l'heure (<see cref="LoadedHourTail"/> : les lignes a venir de l'heure, du log, non retouchees, jusqu'a la premiere ligne a venir qui les suit
    /// quand l'heure continue apres elles) est tiree a nouveau avec la grille, les horloges et les regles actuelles
    /// (<see cref="SchedulingService.PlanLoadedTailAsync"/>), puis remplace en une seule modification ; le log de l'heure suit (lignes remplacees retirees,
    /// nouvelles lignes chargees, version, auteur, duree projetee de la playlist, conflits). L'antenne d'abord : des qu'un cas sort du chemin simple et sur,
    /// rien n'est remplace et le refus dit quoi faire.
    /// <list type="bullet">
    /// <item>refus : heure qui joue avant son heure (chargee « en suivant »), suite qui ne tombe pas juste avant la ligne gardee qui l'arrete, spot, info
    /// ou ecran de la suite que le tirage ne replace pas, studio qui tient l'antenne (verifie avant le tirage et au remplacement) ;</item>
    /// <item>lecture puis remplacement sous le verrou du chargeur, l'horloge (<paramref name="utcNow"/>) relue une fois le verrou pris ; le tirage se fait hors
    /// de ce verrou (le chargement et la securite d'antenne continuent), sous le verrou de generation (5 s d'attente, <see cref="GenerationBusyException"/>) ;</item>
    /// <item>rien n'est retire si la playlist ou le log de l'heure ont bouge depuis la lecture (<see cref="LoadedHourTail.Splice"/>), ni si l'apercu confirme
    /// (<paramref name="previewToken"/>) ne correspond plus (lignes, horloge, sequence) ;</item>
    /// <item>une fois la playlist remplacee, plus d'annulation : le log s'ecrit quoi qu'il arrive ; un log qui ne peut pas etre ecrit est signale sans rien
    /// defaire a l'antenne.</item>
    /// </list>
    /// <paramref name="airHeldBy"/> : nom du studio local qui tient l'antenne maintenant, null sinon (relu au remplacement).
    /// </summary>
    public async Task<LoadedHourRegenerationDto> RegenerateLoadedHourAsync(int stationId, PlaylistStore store, DateTime hourStartUtc, Func<DateTime> utcNow, bool confirmed,
        string? previewToken = null, string? requestedBy = null, string? requestedFrom = null, int? seed = null, Func<CancellationToken, Task<string?>>? airHeldBy = null,
        CancellationToken ct = default)
    {
        var hour = FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        if (_scheduling is null) return LoadedHourRegenerationDto.Refused(hour, "régénération indisponible sur ce serveur (chargeur sans programmation)");
        var (clockName, sequenceName, gridStamp) = await _scheduling.GridForHourAsync(stationId, hour, ct);

        // 1) Lecture, sous le verrou du chargeur : l'heure, son log, la playlist ; « maintenant » se lit une fois le verrou pris.
        Reading read;
        await _gate.WaitAsync(ct);
        try
        {
            var (r, why) = await ReadHourAsync(stationId, store, hour, utcNow(), ct);
            if (why is not null) return LoadedHourRegenerationDto.Refused(hour, why);
            read = r!;
        }
        finally { _gate.Release(); }

        var tz = read.Tz;
        string Local(DateTime utc, string format) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz).ToString(format, CultureInfo.InvariantCulture);
        // Heure libre : elle passe telle quelle, en entier, et l'heure qui la suit reprend a sa fin, calee sur l'heure. Regenerer l'une ou
        // l'autre ramenerait des heures fixes (le top de l'heure suivante) qui couperaient l'heure libre : jamais.
        if (read.Row.IsFree)
            return LoadedHourRegenerationDto.Refused(hour, $"l'heure de {Local(hour, "HH")} h est une heure libre : elle passe en entier telle qu'elle est, « Régénérer la suite » ne s'y applique pas. "
                + "Retouchez-la dans la playlist d'antenne si besoin.");
        if (await FreeHourStillOnAirAsync(stationId, read.Snapshot, hour, ct) is { } freeBefore)
            return LoadedHourRegenerationDto.Refused(hour, $"l'heure libre de {Local(freeBefore, "HH")} h est encore à l'antenne : l'heure de {Local(hour, "HH")} h reprendra à sa fin, sur ce qui est "
                + $"prévu à cet instant. La régénérer maintenant la ramènerait à son top, qui couperait l'heure libre : rien n'a été remplacé. Régénérez-la une fois l'heure libre terminée.");
        // LOG modifie depuis le chargement : la suite tiree ecraserait ces retouches (une ligne ajoutee revient en tete, une ligne retiree reste).
        if (read.Row.LoadedVersion is { } played && read.Row.Version > played)
            return LoadedHourRegenerationDto.Refused(hour, LoadedHourReload.RegenerateAfterEdit);
        var tail = LoadedHourTail.Classify(read.Snapshot, hour, read.Rows, read.NowUtc, LoadedHourRegeneration.ImminentGuard, read.Row.Version, gridStamp);
        LoadedHourLineDto Line(PlaylistEntry e, string? reason = null) => new(e.Id, e.Kind, e.Title, e.Artist,
            tail.Starts.TryGetValue(e.Id, out var at) ? at : e.StartedAtUtc ?? e.ScheduledAtUtc, (int)e.AirLength.TotalMilliseconds, reason);
        string Label(PlaylistEntry e) => MediaDeleteRules.Label(e.Artist, e.Title);
        var kept = tail.Kept.Select(k => Line(k.Entry, k.Reason)).ToList();
        LoadedHourRegenerationDto Refusal(string why, IReadOnlyList<ScheduleConflictDto>? conflicts = null) => new(hour, false, why, null, clockName, sequenceName, tail.Done,
            Array.Empty<LoadedHourLineDto>(), kept, Array.Empty<LoadedHourLineDto>(), conflicts ?? Array.Empty<ScheduleConflictDto>());
        if (!tail.HasReplaceable)
            return Refusal(read.Snapshot.Any(e => e.IsPending && e.LogHourUtc == hour)
                ? "rien à régénérer : ce qui reste à venir de cette heure est gardé tel quel (déjà préchargé, ajouté, déplacé ou retouché à la main, voix enregistrée, écran pub commencé, ou départ dans quelques secondes)"
                : "rien à régénérer : plus aucune ligne de cette heure n'est à venir dans la playlist (« Charger une heure » la remet)");
        if (clockName is null) return Refusal("la grille n'a pas d'horloge pour cette heure : rien à tirer (affectez une horloge dans l'onglet GRILLE)");
        // Heure qui joue (ou jouera) avant son heure : chargee « en suivant », sans ses heures fixes. La regenerer la ramenerait a son top et a ses reperes :
        // l'antenne attendrait l'heure prevue. Jamais.
        if (tail.ResumeUtc < hour)
            return Refusal($"l'heure de {Local(hour, "HH:mm")} passe avant son heure (chargée « en suivant », sans ses heures fixes) : la régénérer la ramènerait à "
                + $"ses heures fixes et l'antenne attendrait {Local(hour, "HH:mm")} : rien n'a été remplacé. Laissez-la jouer telle quelle, ou retirez ses lignes à venir "
                + "et rechargez-la à son heure (« Charger une heure »)");
        if (tail.HourStarted && tail.ResumeUtc >= hour.AddHours(1))
            return Refusal($"la suite de cette heure ne partirait qu'à {Local(tail.ResumeUtc, "HH:mm:ss")}, après la fin de l'heure : plus rien à régénérer");
        if (tail.UntilUtc is { } stopAt && stopAt - tail.ResumeUtc < TimeSpan.FromSeconds(1))
            return Refusal($"rien à régénérer : la ligne gardée qui suit part dès {Local(tail.ResumeUtc, "HH:mm:ss")}");

        string from = Local(tail.ResumeUtc, "HH:mm:ss");
        string? until = tail.UntilUtc is { } u ? Local(u, "HH:mm:ss") : null;
        LoadedHourLineDto? stopLine = tail.StopEntry is { } s ? kept.FirstOrDefault(k => k.PlaylistEntryId == s.Id) : null;
        string stopText = tail.StopEntry is { } se ? $"« {Label(se)} » ({until})" : "la fin de l'heure";
        if (!confirmed)
            return new LoadedHourRegenerationDto(hour, false, null, tail.ResumeUtc, clockName, sequenceName, tail.Done, tail.Replaceable.Select(e => Line(e)).ToList(), kept,
                Array.Empty<LoadedHourLineDto>(), Array.Empty<ScheduleConflictDto>(), null,
                LoadedHourRegeneration.Question(Local(hour, "HH:mm")), LoadedHourRegeneration.Detail(from, tail.Replaceable.Count, clockName, tail.Done, kept, until, stopLine, tail.Untouched),
                tail.UntilUtc, tail.Untouched, tail.Token);
        if (previewToken is not null && !tail.MatchesPreview(previewToken, read.Snapshot)) return Refusal(LoadedHourRegeneration.PreviewChanged);
        if (airHeldBy is not null && await airHeldBy(ct) is { } studio) return Refusal(StudioHoldsTheAir(studio));

        // 2) La suite, tiree sans rien ecrire, hors du verrou du chargeur et sous le verrou de generation (jamais avec la generation de la nuit ou un autre
        //    poste). Un spot ou une info reserves de la suite que le premier tirage ne replace pas avant l'arret : second tirage qui leur garde leur temps.
        //    L'instant present y entre : les ecrans que leur evenement inserera encore (meme pendant les lignes gardees devant la suite) gardent leur temps.
        int atMs = AtMs(tail, hour);
        int? stopMs = tail.UntilUtc is { } stop ? (int)Math.Clamp((stop - hour).TotalMilliseconds, 0, HourTiming.HourMs) : null;
        int nowMs = (int)Math.Clamp((read.NowUtc - hour).TotalMilliseconds, -24.0 * HourTiming.HourMs, HourTiming.HourMs);
        SchedulingService.TailPlan planned;
        string holder = "régénération de la suite de l'heure" + (requestedBy is null ? "" : $" ({requestedBy})");
        await using (await GenerationLock.AcquireAsync(_db, stationId, holder, TimeSpan.FromSeconds(5), ct))
        {
            SchedulingService.TailRequest Request(int reserveMs) => new(atMs, stopMs, tail.Aired, tail.RegionIds, tail.PreviousMediaId, tail.PreviousMusicMediaId,
                tail.IntegrableScreens, tail.Obligations.Keys.ToHashSet(), tail.Elsewhere, reserveMs, seed, nowMs);
            planned = await _scheduling.PlanLoadedTailAsync(stationId, hour, Request(0), ct);
            if (planned.MissingObligations.Count > 0 && stopMs is not null)
            {
                int reserve = planned.MissingObligations.Sum(o => (int)tail.Obligations[o].AirLength.TotalMilliseconds);
                planned = await _scheduling.PlanLoadedTailAsync(stationId, hour, Request(reserve), ct);
            }
        }
        var plan = planned.Plan;
        // Spot, info ou ecran pub de la suite que le nouveau tirage ne replace pas : jamais retires sans le dire. Le conseil depend de la cause : la
        // nouvelle horloge ne les prevoit plus (ou ne recopie plus l'ecran), ou ils ne trouvent pas leur place avant la ligne gardee qui arrete la suite.
        string ScreenName(int id) => $"l'écran « {read.Rows.FirstOrDefault(r => r.ScreenListId == id)?.ScreenName ?? $"liste {id}"} »";
        bool noStop = tail.StopEntry is null;
        var gone = planned.DroppedObligations.Concat(noStop ? planned.MissingObligations : Array.Empty<(long, int)>()).Select(o => $"« {Label(tail.Obligations[o])} »")
            .Concat(planned.DroppedScreens.Concat(noStop ? planned.MissingScreens : Array.Empty<int>()).Select(ScreenName)).ToList();
        if (gone.Count > 0)
        {
            bool many = gone.Count > 1;
            return Refusal($"{string.Join(", ", gone.Take(3))} de la suite n'{(many ? "ont" : "a")} plus de place dans ce qui reste de l'heure (la nouvelle horloge ne "
                + $"{(many ? "les" : "le")} prévoit plus) : rien n'a été remplacé ; retirez de la playlist d'antenne ce qui ne doit plus passer, ou vérifiez l'horloge",
                plan.Conflicts);
        }
        var late = planned.MissingObligations.Select(o => $"« {Label(tail.Obligations[o])} »").Concat(planned.MissingScreens.Select(ScreenName)).ToList();
        if (late.Count > 0 && tail.StopEntry is { } stopLineEntry)
            return Refusal($"{string.Join(", ", late.Take(3))} de la suite ne retrouve{(late.Count > 1 ? "nt" : "")} pas sa place avant « {Label(stopLineEntry)} » ({until}), la "
                + "ligne gardée qui arrête la suite : rien n'a été remplacé. Retirez ou déplacez cette ligne gardée, ou régénérez une fois qu'elle sera passée", plan.Conflicts);
        if (plan.Entries.Count == 0)
            return Refusal(until is null ? $"rien n'a été remplacé : la grille ne donne rien pour la suite de cette heure après {from} (voir les conflits)"
                : $"rien n'a été remplacé : la grille ne donne rien entre {from} et {until} (voir les conflits)", plan.Conflicts);

        // 3) Lignes de log de la suite (pas encore en base), puis lignes de playlist avec leur identifiant. Seule une heure fixe deja passee quand la suite
        //    reprend (spot ou ecran qui la rouvre) perd son heure ; le top d'une heure a venir et une heure fixe a venir gardent la leur.
        var newRows = plan.Entries.Select((e, i) => SchedulingMapping.ToRow(e, stationId, read.Row.Id, read.Rows.Count + i)).ToList();
        Dictionary<int, string> codes;
        using (var db = _db()) codes = await ScreenCodesAsync(db, stationId, newRows, ct);
        var playRows = newRows;
        var entries = newRows.Select(r => ToEntry(r, hour, codes, store.Playlist.NewId())).ToList();
        var incidents = new List<IncidentDto>();
        if (newRows.Any(r => r.IsEmptyVoiceSlot())) (playRows, entries) = DropEmptyVoiceSlots(newRows, newRows, entries, tz, read.NowUtc, incidents);
        var resumeClock = hour.AddMilliseconds(atMs);
        foreach (var e in entries)
            if (tail.HourStarted && e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f < resumeClock) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; }
        // Heure pas encore commencee : sa premiere ligne part a son top, en heure fixe, comme au chargement (la regle « premiere ligne de l'heure » de
        // SchedulingMapping.ToPlaylistEntry ne la voit pas : les lignes tirees sont numerotees apres celles du log). Horloges sans repere a :00 (mAirList).
        if (!tail.HourStarted && entries.Count > 0 && entries[0].Timing == EntryTiming.Normal) { entries[0].Timing = EntryTiming.Hard; entries[0].FixedTimeUtc = hour; }

        // La suite tiree doit tomber juste avant la ligne gardee qui l'arrete : sinon elle la pousserait (ou la ferait partir en avance, ou couperait une
        // heure fixe). Projection de la playlist une fois la suite en place, sur la copie lue.
        if (tail.StopShift(read.Snapshot, entries, read.NowUtc) is { } shift && (shift > LoadedHourTail.StopLate || shift < -LoadedHourTail.StopEarly))
            return Refusal($"la suite tirée ne tombe pas juste avant {stopText} : elle {(shift > TimeSpan.Zero ? "la décalerait de +" : "finirait ")}"
                + $"{HourTiming.Fmt(shift.Duration())}{(shift > TimeSpan.Zero ? "" : " avant elle")} : rien n'a été remplacé. Retirez ou déplacez cette ligne gardée, "
                + "ou régénérez une fois qu'elle sera passée");

        // 4) Remplacement, sous le verrou du chargeur, « maintenant » relu : rien ne bouge si le log de l'heure ou la playlist ont change depuis la lecture,
        //    ni si un studio a pris l'antenne pendant le tirage.
        await _gate.WaitAsync(ct);
        try
        {
            var now = utcNow();
            using (var db = _db())
            {
                var current = await db.LogHours.AsNoTracking().Where(h => h.Id == read.Row.Id).Select(h => new { h.State, h.Version }).FirstOrDefaultAsync(ct);
                if (current is null || current.State != 1 || current.Version != read.Row.Version)
                    return Refusal("le log de l'heure a changé pendant la régénération : rien n'a été remplacé, réessayez");
            }
            if (airHeldBy is not null && await airHeldBy(ct) is { } holderNow) return Refusal(StudioHoldsTheAir(holderNow));
            var placed = store.Playlist.With(list => tail.Splice(list, entries, now));
            if (placed is null)
                return Refusal("l'antenne a avancé pendant la régénération (une ligne est partie, a été retouchée ou ajoutée) : rien n'a été remplacé, réessayez");

            // 5) La playlist a change : plus d'annulation. Le log suit, quoi qu'il arrive au poste qui a demande (ou a un abonne de la playlist).
            string? message = null;
            var conflicts = plan.Conflicts.Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun)).ToList();
            // Ecriture differee de la playlist, etat pousse aux postes : un abonne qui leve ne doit empecher ni le log, ni la reponse.
            try { store.Playlist.Mutate(_ => { }); }
            catch (Exception ex) { _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : suite régénérée, un abonné de la playlist a levé une exception", hour); }
            try
            {
                // Ecrans encore a venir a l'instant du remplacement : un ecran tire depuis la lecture est deja dans la playlist, il ne compte pas deux fois.
                var screensToCome = planned.ScreensToCome.Where(s => hour.AddMilliseconds(s.OffsetMs) >= now).ToList();
                var (plannedMs, deltaMs, endUtc) = store.Playlist.With(list => ProjectHour(list, hour, now, screensToCome));
                using var db = _db();
                var hourRow = await db.LogHours.Include(h => h.Entries).FirstAsync(h => h.Id == read.Row.Id, CancellationToken.None);
                // Conflits deja ecrits (notes des regenerations precedentes, regles assouplies de la partie jouee ou gardee) : gardes, sauf la duree de
                // l'heure (recalculee) et ceux des lignes remplacees ; leur ligne garde sa reference apres la nouvelle numerotation.
                var byOldPosition = new Dictionary<int, LogEntryRow>();
                foreach (var r in hourRow.Entries) byOldPosition.TryAdd(r.Position, r);
                var previous = SchedulingMapping.ConflictsFromJson(hourRow.ConflictsJson);
                var replacedIds = tail.RegionIds.ToHashSet();
                foreach (var old in hourRow.Entries.Where(r => r.PlaylistEntryId is { } pid && replacedIds.Contains(pid)).ToList()) { hourRow.Entries.Remove(old); db.LogEntries.Remove(old); }
                for (int i = 0; i < playRows.Count; i++) { playRows[i].State = 1; playRows[i].PlaylistEntryId = entries[i].Id; }
                foreach (var r in newRows) { r.LogHourId = hourRow.Id; hourRow.Entries.Add(r); }
                var ordered = LogOrder(store.Playlist, hourRow.Entries, newRows);
                for (int i = 0; i < ordered.Count; i++) ordered[i].Position = i;
                conflicts = conflicts.Select(c => c with { Position = c.Position is { } p && p >= 0 && p < newRows.Count ? newRows[p].Position : null }).ToList();
                var kept0 = new List<ScheduleConflictDto>();
                foreach (var c in previous.Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun)))
                {
                    // Sans ligne : seules les notes (geste a la main, regenerations precedentes) restent ; un diagnostic d'heure (campagne non placee,
                    // ecran non insere, source vide…) peut porter sur la suite remplacee : le nouveau tirage le recalcule pour ce qui reste de l'heure.
                    if (c.Position is not { } p) { if (c.Kind == ScheduleConflictKind.ManualEdit) kept0.Add(c); continue; }
                    if (byOldPosition.TryGetValue(p, out var row) && !(row.PlaylistEntryId is { } pid && replacedIds.Contains(pid))) kept0.Add(c with { Position = row.Position });
                }
                // La playlist suivait le log : elle suit la nouvelle version. Sinon (log modifie depuis le chargement) le rechargement reste a faire.
                bool synced = hourRow.LoadedVersion is null || hourRow.LoadedVersion == hourRow.Version;
                hourRow.Version++;
                if (synced) hourRow.LoadedVersion = hourRow.Version;
                hourRow.EditedBy = requestedBy ?? "opérateur";
                hourRow.EditedFrom = requestedFrom;
                hourRow.EditedAtUtc = now;
                hourRow.ClockId = planned.ClockId; hourRow.ClockName = planned.ClockName;
                hourRow.MusicTemplateId = planned.SequenceId; hourRow.MusicTemplateName = planned.SequenceName;
                hourRow.PlannedMs = plannedMs; hourRow.DeltaMs = deltaMs; hourRow.ScreensMs = plan.ScreensMs;
                if (DurationConflict(hour, deltaMs, endUtc, planned.Tolerance, tz) is { } duration) conflicts.Add(duration);
                conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour, null,
                    $"Suite de l'heure régénérée le {Local(now, "dd/MM")} à {Local(now, "HH:mm")} par {hourRow.EditedBy}{(requestedFrom is null ? "" : $" ({requestedFrom})")} · v{hourRow.Version} : "
                    + $"{tail.Replaceable.Count} élément(s) remplacé(s) de {from} à {until ?? "la fin de l'heure"}",
                    ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info),
                    $"v{hourRow.Version} · {hourRow.EditedBy}{(requestedFrom is null ? "" : " @ " + requestedFrom)} · reprise à +{HourTiming.Fmt(TimeSpan.FromMilliseconds(atMs))} · {placed.Count} tirée(s), {kept.Count} gardée(s)"));
                // Au log : les conflits gardes, puis ceux de cette regeneration (la reponse ne rend que les nouveaux).
                hourRow.ConflictsJson = SchedulingMapping.ConflictsToJson(kept0.Where(c => !conflicts.Any(n => n.Kind == c.Kind && n.Message == c.Message && n.Position == c.Position)).Concat(conflicts));
                var copied = plan.Integrated.Select(i => i.ListId).ToList();
                if (copied.Count > 0) await MarkScreensLoadedAsync(db, stationId, hour, ordered, copied, CancellationToken.None);
                await db.SaveChangesAsync(CancellationToken.None);
            }
            catch (Exception ex)
            {
                _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : suite régénérée dans la playlist, log non enregistré", hour);
                message = "la playlist d'antenne a sa nouvelle suite, mais le log de l'heure n'a pas pu être enregistré : " + ex.Message;
                // Les lignes tirees restent « inconnues du LOG de l'heure » : « Recharger l'heure » les garde ; l'exploitation doit le savoir.
                incidents.Add(new IncidentDto(now, "programmation", $"Heure de {Local(hour, "HH")} h : suite régénérée dans la playlist d'antenne, mais son LOG n'a pas pu être enregistré ({placed.Count} ligne(s) "
                    + "inconnue(s) du LOG, gardée(s) au rechargement). Le LOG de l'heure ne dit plus ce qui passe : vérifiez la playlist d'antenne.", null, "server"));
            }
            RaiseIncidents(incidents);
            _log.LogInformation("Heure {Hour:HH:mm} UTC : suite régénérée de {From} à {Until} ({Clock}) par {By} : {Added} élément(s) tiré(s), {Replaced} remplacé(s), {Kept} gardé(s)",
                hour, from, until ?? "la fin de l'heure", planned.ClockName, requestedBy ?? "opérateur", placed.Count, tail.Replaceable.Count, kept.Count);
            var added = placed.Select(e => new LoadedHourLineDto(e.Id, e.Kind, e.Title, e.Artist, e.ScheduledAtUtc, (int)e.AirLength.TotalMilliseconds)).ToList();
            return new LoadedHourRegenerationDto(hour, true, null, tail.ResumeUtc, planned.ClockName, planned.SequenceName, tail.Done, tail.Replaceable.Select(e => Line(e)).ToList(), kept, added,
                conflicts, message ?? $"suite de l'heure {Local(hour, "HH")}h régénérée de {from} à {until ?? "la fin de l'heure"} : {added.Count} élément(s) tiré(s), {tail.Replaceable.Count} remplacé(s)"
                    + (kept.Count == 0 ? "" : $", {kept.Count} gardé(s)"), UntilUtc: tail.UntilUtc, Untouched: tail.Untouched);
        }
        finally { _gate.Release(); }
    }

    /// <summary>Refus quand un studio local tient l'antenne : sa playlist est sur son poste (copie prise a la prise d'antenne), le serveur n'y touche pas.</summary>
    public static string StudioHoldsTheAir(string studio)
        => $"l'antenne est tenue par le studio « {studio} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la régénérer. Rendez l'antenne au serveur, puis régénérez.";

    /// <summary>
    /// « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17) : la playlist d'antenne d'une heure principale chargee est
    /// rapprochee de son log, modifie depuis le chargement (<see cref="LoadedHourReconciliation"/> : rien ne bouge avant ce qui joue, est precharge ou part
    /// bientot ; lignes inchangees reutilisees ; ajouts a la main gardes avec <paramref name="keepManual"/> ; lignes retirees a la main jamais remises).
    /// <paramref name="confirmed"/> faux : apercu, rien n'est ecrit (jeton <see cref="LoadedHourReconciliation.Token"/>). Tout se fait sous le verrou du
    /// chargeur, « maintenant » relu une fois le verrou pris ; aucun tirage. Refus : heure inconnue, pas chargee, passee, libre, qui suit une heure libre encore
    /// a l'antenne, qui joue avant son heure ; studio local qui tient l'antenne (<paramref name="airHeldBy"/>, relu avant le rapprochement) ; apercu confirme
    /// qui ne decrit plus les memes changements ; antenne qui a bouge entre la lecture et le rapprochement. La playlist d'abord, en une fois ; le log ensuite
    /// (lignes entrees liees, lignes trop tardives a l'etat 3 avec une note, version jouee) s'il n'a pas change entre-temps : sinon la playlist reste
    /// rapprochee et le rechargement suivant adopte ses lignes (aucun doublon).
    /// </summary>
    /// <summary>Delai d'attente de l'ecriture de la playlist en base apres un rechargement (tests : plus court).</summary>
    internal TimeSpan PersistTimeout { get; set; } = TimeSpan.FromSeconds(5);

    /// <summary>Point d'injection des tests : appele apres la relecture du log, juste avant d'ecrire les liens en attente.</summary>
    internal Func<Task>? BeforeLinksForTests { get; set; }

    /// <summary>Refus quand le log change entre la relecture et l'ecriture des liens en attente : rien n'a bouge.</summary>
    public const string ReloadLogChanged = "le LOG a changé : rechargez de nouveau";

    public async Task<LoadedHourReloadDto> ReloadLoadedHourAsync(int stationId, PlaylistStore store, DateTime hourStartUtc, Func<DateTime> utcNow, bool confirmed,
        string? previewToken = null, bool keepManual = true, string? requestedBy = null, string? requestedFrom = null, Func<CancellationToken, Task<string?>>? airHeldBy = null,
        CancellationToken ct = default)
    {
        var hour = FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        await _gate.WaitAsync(ct);
        try
        {
            LogHourRow? row;
            TimeZoneInfo tz;
            Dictionary<int, string> codes;
            using (var db = _db())
            {
                row = await db.LogHours.AsNoTracking().Include(h => h.Entries)
                    .FirstOrDefaultAsync(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.HourStartUtc == hour, ct);
                tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
                codes = row is null ? new Dictionary<int, string>() : await ScreenCodesAsync(db, stationId, row.Entries, ct);
            }
            string Local(DateTime utc, string format) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz).ToString(format, CultureInfo.InvariantCulture);
            var now = utcNow();
            if (row is null) return LoadedHourReloadDto.Refused(hour, "heure pas encore générée : générez la programmation d'abord");
            if (row.State != 1) return LoadedHourReloadDto.Refused(hour, "heure pas chargée dans la playlist d'antenne : elle y entrera avec son LOG à jour (« Charger une heure » pour la charger maintenant)");
            if (hour.AddHours(1) <= now) return LoadedHourReloadDto.Refused(hour, "heure passée : plus rien à recharger");
            if (row.IsFree)
                return LoadedHourReloadDto.Refused(hour, $"l'heure de {Local(hour, "HH")} h est une heure libre : elle passe en entier telle qu'elle est. Retouchez-la dans la playlist d'antenne si besoin.");
            var snapshot = store.Playlist.With(list => list.Select(e => e.Clone()).ToList());
            if (await FreeHourStillOnAirAsync(stationId, snapshot, hour, ct) is { } freeBefore)
                return LoadedHourReloadDto.Refused(hour, $"l'heure libre de {Local(freeBefore, "HH")} h est encore à l'antenne : l'heure de {Local(hour, "HH")} h reprendra à sa fin, calée sur l'heure. "
                    + "Rechargez-la une fois l'heure libre terminée.");

            var rows = row.Entries.OrderBy(e => e.Position).ToList();
            // Lignes ajoutees au log dont l'element n'est plus jouable (supprime de la mediatheque, fichier manquant, hors diffusion) : elles n'entreront pas.
            var wantedMedia = rows.Where(r => r.State == 0 && r.MediaItemId is not null).Select(r => r.MediaItemId!.Value).Distinct().ToList();
            var playable = new HashSet<long>();
            if (wantedMedia.Count > 0)
                using (var db = _db())
                    playable = (await db.MediaItems.AsNoTracking().Where(m => m.StationId == stationId && wantedMedia.Contains(m.Id) && !m.IsMissing && m.IsEnabled).Select(m => m.Id).ToListAsync(ct)).ToHashSet();
            var unavailable = rows.Where(r => r.State == 0 && r.MediaItemId is { } m && !playable.Contains(m)).Select(r => r.Id).ToHashSet();
            var plan = LoadedHourReconciliation.Plan(snapshot, hour, rows, DroppedIds.Read(row.DroppedEntryIds), now, r => ToEntry(r, hour, codes), row.Version, keepManual,
                t => Local(t, "HH:mm:ss"), unavailable);
            if (plan.Refusal is not null) return LoadedHourReloadDto.Refused(hour, plan.Refusal);

            var titles = rows.ToDictionary(r => r.Id);
            LoadedHourLineDto Line(PlaylistEntry e, string? reason = null) => new(e.Id, e.Kind, e.Title, e.Artist,
                plan.Starts.TryGetValue(e.Id, out var at) ? at : e.StartedAtUtc ?? e.ScheduledAtUtc, (int)e.AirLength.TotalMilliseconds, reason);
            LoadedHourLineDto RowLine(LogEntryRow r, long? entryId = null) => new(entryId, r.Kind, r.Title, r.Artist,
                plan.Starts.TryGetValue(entryId ?? -r.Id, out var at) ? at : r.ScheduledAtUtc, r.AirLengthMs > 0 ? r.AirLengthMs : r.DurationMs);
            var added = plan.Added.Select(r => RowLine(r)).ToList();
            var removed = plan.Removed.Select(e => Line(e)).ToList();
            var moved = plan.Moved.Select(e => Line(e)).ToList();
            var retimed = plan.Retimed.Select(x => Line(x.Entry)).ToList();
            var kept = plan.Kept.Select(k => Line(k.Entry, k.Reason)).ToList();
            var tooLate = plan.TooLate.Select(r => RowLine(r)).Concat(plan.Missing.Select(r => RowLine(r) with { Reason = LoadedHourReload.MissingReason })).ToList();
            bool synced = row.LoadedVersion == row.Version;
            LoadedHourReloadDto Result(bool applied, string? refusal, string? message = null, string? question = null, string? detail = null, string? token = null)
                => new(hour, applied, refusal, plan.FromUtc, plan.Frozen, added, removed, moved, retimed, kept, tooLate, plan.Warnings, message, question, detail, token);
            if (!plan.ChangesPlaylist && !plan.ChangesLog && synced)
                return Result(false, "rien à recharger : la playlist d'antenne suit déjà le LOG de cette heure");
            string? from = plan.FromUtc is { } f ? Local(f, "HH:mm:ss") : null;
            if (!confirmed)
                return Result(false, null, question: LoadedHourReload.Question(Local(hour, "HH:mm")),
                    detail: (plan.ChangesPlaylist || tooLate.Count > 0
                        ? LoadedHourReload.Detail(from, plan.Frozen, added, removed, moved, retimed, kept, tooLate)
                        : "Rien ne change dans la playlist d'antenne : les modifications du LOG portent sur ce qui ne bouge plus. Le LOG est marqué à jour.")
                        + (plan.Warnings.Count == 0 ? "" : " " + string.Join(" ", plan.Warnings)),
                    token: plan.Token);
            if (previewToken is not null && !string.Equals(previewToken, plan.Token, StringComparison.Ordinal)) return Result(false, LoadedHourReload.PreviewChanged);
            if (airHeldBy is not null && await airHeldBy(ct) is { } studio)
                return Result(false, $"l'antenne est tenue par le studio « {studio} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la recharger. Rendez l'antenne au serveur, puis rechargez.");

            // Le log relu juste avant la playlist : une edition arrivee depuis la lecture (les routes du log ne prennent pas ce verrou) arrete tout.
            using (var db = _db())
                if (await db.LogHours.AsNoTracking().Where(h => h.Id == row.Id).Select(h => (int?)h.Version).FirstOrDefaultAsync(ct) != row.Version)
                    return Result(false, "le LOG de l'heure a changé pendant le rechargement : rien n'a été rechargé, relisez l'aperçu");

            // 1) La playlist, en une fois : lignes entrantes avec leur identifiant deja pris.
            var fresh = new Dictionary<long, PlaylistEntry>();
            foreach (var r in plan.Added) fresh[r.Id] = ToEntry(r, hour, codes, store.Playlist.NewId());
            // Lien en attente, ecrit avant la playlist : chaque ligne qui entre porte deja l'identifiant de sa ligne de playlist (etat 0 garde). Une coupure
            // ensuite ne fait jamais de doublon (adoption par cet identifiant), et retirer cette ligne du log fait sortir celle-la seule. Base injoignable : rien.
            if (plan.Added.Count > 0)
            {
                if (BeforeLinksForTests is { } hook) await hook();
                bool linked;
                try
                {
                    // D'un seul tenant, et seulement si le log est encore celui de l'apercu : chaque ligne qui entre doit etre encore la, non chargee, et la
                    // version inchangee. Sinon (edition passee entre la relecture et ici : ligne retiree, deplacee…), rien n'est lie, la playlist ne bouge pas.
                    using var db = _db();
                    linked = await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
                    {
                        await using var tx = await db.Database.BeginTransactionAsync(ct);
                        foreach (var r in plan.Added)
                        {
                            long pid = fresh[r.Id].Id;
                            if (await db.LogEntries.Where(e => e.Id == r.Id && e.State == 0).ExecuteUpdateAsync(u => u.SetProperty(e => e.PlaylistEntryId, pid), ct) != 1)
                            { await tx.RollbackAsync(ct); return false; }
                        }
                        if (await db.LogHours.Where(h => h.Id == row.Id).Select(h => (int?)h.Version).FirstOrDefaultAsync(ct) != row.Version)
                        { await tx.RollbackAsync(ct); return false; }
                        await tx.CommitAsync(ct);
                        return true;
                    });
                }
                catch (Exception ex) when (ex is not OperationCanceledException)
                {
                    return Result(false, "le LOG de l'heure n'a pas pu être préparé (base injoignable) : rien n'a été rechargé, réessayez");
                }
                if (!linked) return Result(false, ReloadLogChanged);
            }
            if (plan.ChangesPlaylist)
            {
                bool done = store.Playlist.With(list => plan.Apply(list, fresh, utcNow()));
                if (!done) return Result(false, "l'antenne a avancé pendant le rechargement (une ligne est partie, a été préchargée, retouchée ou ajoutée) : rien n'a été rechargé, réessayez");
                try { store.Playlist.Mutate(_ => { }); }
                catch (Exception ex) { _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : rechargée, un abonné de la playlist a levé une exception", hour); }
            }
            // Ce que le log a retire ne s'oublie qu'une fois la playlist ecrite en base : un redemarrage entre les deux la relirait d'avant le rechargement.
            bool persisted = !plan.ChangesPlaylist || await store.FlushAsync(PersistTimeout);
            string? droppedAfter = persisted ? null : row.DroppedEntryIds;
            string? message = persisted ? null : "la playlist d'antenne est rechargée, mais pas encore écrite en base : l'heure reste « LOG modifié », rechargez de nouveau dans un instant";

            // 2) Le log, s'il n'a pas change depuis la lecture : version jouee, lignes entrees liees, lignes trop tardives notees, adoptions.
            var at = utcNow();
            try
            {
                using var db = _db();
                int claimed = await db.LogHours.Where(h => h.Id == row.Id && h.Version == row.Version && h.State == 1)
                    .ExecuteUpdateAsync(u => u.SetProperty(h => h.LoadedVersion, persisted ? row.Version : row.LoadedVersion).SetProperty(h => h.DroppedEntryIds, droppedAfter), CancellationToken.None);
                if (claimed == 0)
                    message = "la playlist d'antenne est rechargée, mais le LOG de l'heure a changé pendant le rechargement : il n'a pas été mis à jour. Rechargez de nouveau pour le rattraper.";
                else
                {
                    var hourRow = await db.LogHours.Include(h => h.Entries).FirstAsync(h => h.Id == row.Id, CancellationToken.None);
                    var byId = hourRow.Entries.ToDictionary(e => e.Id);
                    // Lignes entrees liees seulement une fois la playlist ecrite en base ; sinon leur lien reste en attente (etat 0) : apres un redemarrage qui
                    // relirait la playlist d'avant, elles entreraient de nouveau ; sans redemarrage, le rechargement suivant les adopte.
                    if (persisted) foreach (var r in plan.Added) if (byId.TryGetValue(r.Id, out var x)) { x.State = 1; x.PlaylistEntryId = fresh[r.Id].Id; }
                    foreach (var (r, entryId) in plan.Adopted) if (byId.TryGetValue(r.Id, out var x)) { x.State = 1; x.PlaylistEntryId = entryId; }
                    foreach (var r in plan.TooLate)
                        if (byId.TryGetValue(r.Id, out var x))
                        {
                            x.State = 3;
                            string text = string.IsNullOrEmpty(x.Note) ? LoadedHourReload.TooLateNote : $"{LoadedHourReload.TooLateNote} · {x.Note}";
                            x.Note = text.Length > 256 ? text[..256] : text;
                        }
                    foreach (var r in plan.Missing)
                        if (byId.TryGetValue(r.Id, out var x))
                        {
                            x.State = 3;
                            string text = string.IsNullOrEmpty(x.Note) ? LoadedHourReload.MissingNote : $"{LoadedHourReload.MissingNote} · {x.Note}";
                            x.Note = text.Length > 256 ? text[..256] : text;
                        }
                    string by = requestedBy ?? "opérateur";
                    var conflicts = SchedulingMapping.ConflictsFromJson(hourRow.ConflictsJson)
                        .Where(c => !(c.Kind == ScheduleConflictKind.ManualEdit && c.Message == LoadedHourReload.EditedWhileLoaded)).ToList();
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour, null,
                        $"Heure rechargée dans la playlist d'antenne le {Local(at, "dd/MM")} à {Local(at, "HH:mm")} par {by}{(requestedFrom is null ? "" : $" ({requestedFrom})")} · v{row.Version} : "
                        + $"{added.Count} entré(s), {removed.Count} sorti(s), {moved.Count} déplacé(s), {tooLate.Count} trop tardif(s)",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info),
                        $"v{row.Version} · {by}{(requestedFrom is null ? "" : " @ " + requestedFrom)} · {retimed.Count} heure(s) imposée(s) changée(s), {kept.Count} gardé(s), {plan.Frozen} figé(s)"));
                    hourRow.ConflictsJson = SchedulingMapping.ConflictsToJson(conflicts);
                    await db.SaveChangesAsync(CancellationToken.None);
                }
            }
            catch (Exception ex)
            {
                _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : rechargée dans la playlist, log non enregistré", hour);
                message = "la playlist d'antenne est rechargée, mais le LOG de l'heure n'a pas pu être enregistré : rechargez de nouveau pour le rattraper (" + ex.Message + ")";
            }
            _log.LogInformation("Heure {Hour:HH:mm} UTC rechargée par {By} : {Added} entrée(s), {Removed} sortie(s), {Moved} déplacée(s), {Retimed} heure(s) changée(s), {Late} trop tardive(s), {Frozen} figée(s)",
                hour, requestedBy ?? "opérateur", added.Count, removed.Count, moved.Count, retimed.Count, tooLate.Count, plan.Frozen);
            // Lignes entrees : leur identifiant de playlist.
            added = plan.Added.Select(r => RowLine(r) with { PlaylistEntryId = fresh[r.Id].Id }).ToList();
            return Result(true, null, message ?? (plan.ChangesPlaylist
                ? $"heure {Local(hour, "HH")}h rechargée : {added.Count} entré(s), {removed.Count} sorti(s), {moved.Count} déplacé(s)" + (tooLate.Count == 0 ? "" : $", {tooLate.Count} trop tardif(s)")
                : $"heure {Local(hour, "HH")}h : la playlist d'antenne suivait déjà le LOG" + (tooLate.Count == 0 ? "" : $" ; {tooLate.Count} ligne(s) trop tardive(s) notée(s)")));
        }
        finally { _gate.Release(); }
    }

    /// <summary>Ce que lit « Régénérer la suite » sous le verrou du chargeur : l'heure, son fuseau, ses lignes de log, une copie de la playlist, l'instant.</summary>
    private sealed record Reading(LogHourRow Row, TimeZoneInfo Tz, List<LogEntryRow> Rows, List<PlaylistEntry> Snapshot, DateTime NowUtc);

    private async Task<(Reading? Read, string? Refusal)> ReadHourAsync(int stationId, PlaylistStore store, DateTime hour, DateTime nowUtc, CancellationToken ct)
    {
        LogHourRow? row;
        TimeZoneInfo tz;
        using (var db = _db())
        {
            row = await db.LogHours.AsNoTracking().Include(h => h.Entries)
                .FirstOrDefaultAsync(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.HourStartUtc == hour, ct);
            tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        }
        if (row is null) return (null, "heure pas encore générée : générez la programmation d'abord");
        if (row.State != 1) return (null, "heure pas chargée dans la playlist d'antenne : « Régénérer l'heure » la tire à nouveau en entier");
        if (hour.AddHours(1) <= nowUtc) return (null, "heure passée : plus rien à venir");
        var snapshot = store.Playlist.With(list => list.Select(e => e.Clone()).ToList());
        return (new Reading(row, tz, row.Entries.OrderBy(e => e.Position).ToList(), snapshot, nowUtc), null);
    }

    /// <summary>
    /// Heure libre placee avant l'heure <paramref name="hour"/> dont une ligne est encore a l'antenne ou en attente dans la playlist (la plus recente), null sinon.
    /// Pas de requete quand aucune ligne d'une heure precedente n'est a venir.
    /// </summary>
    private async Task<DateTime?> FreeHourStillOnAirAsync(int stationId, IReadOnlyList<PlaylistEntry> snapshot, DateTime hour, CancellationToken ct)
    {
        var before = snapshot.Where(e => (e.IsPending || e.Status == EntryStatus.Playing) && e.LogHourUtc is { } h && h < hour).Select(e => e.LogHourUtc!.Value).Distinct().ToList();
        if (before.Count == 0) return null;
        using var db = _db();
        var free = await db.LogHours.AsNoTracking()
            .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.IsFree && before.Contains(h.HourStartUtc))
            .Select(h => h.HourStartUtc).ToListAsync(ct);
        return free.Count == 0 ? null : free.Max();
    }

    /// <summary>Depart de la suite depuis le debut de l'heure : la ou l'antenne en sera si l'heure a commence, son top sinon.</summary>
    private static int AtMs(LoadedHourTail tail, DateTime hour)
        => tail.HourStarted ? (int)Math.Clamp((tail.ResumeUtc - hour).TotalMilliseconds, 0, HourTiming.HourMs) : 0;

    /// <summary>
    /// Fin prevue de l'heure telle que l'antenne la jouera : la playlist (lignes gardees comprises) et les ecrans que leur evenement inserera encore
    /// (<paramref name="screensToCome"/>, pas encore dans la playlist), chacun a son instant de tir, comme InsertList les place : il passe a la premiere
    /// fin de ligne apres son tir et pousse ce qui suit ; un repere souple absorbe ce qui passe avant lui (il ne part jamais avant son heure), une heure
    /// fixe ne bouge pas. Un ecran tire pendant la derniere ligne de l'heure (ou apres) passe apres elle. Duree depuis le top, ecart a 60:00, instant.
    /// Approximation assumee : le placement de l'ecran (<see cref="ScreenBreak.Placement"/>) n'est pas distingue. AfterNext (passe en realite apres la
    /// ligne suivante, deja prechargee) et AtTime (part a son heure, ce qui joue est coupe) sont projetes comme AfterCurrent, a la premiere fin de ligne
    /// apres le tir : l'ordre des lignes peut differer d'une ligne, la duree totale de l'heure non.
    /// </summary>
    internal static (int PlannedMs, int DeltaMs, DateTime EndUtc) ProjectHour(IReadOnlyList<PlaylistEntry> list, DateTime hour, DateTime nowUtc, IReadOnlyList<ScreenBreak>? screensToCome = null)
    {
        var last = list.LastOrDefault(e => e.LogHourUtc == hour);
        if (last is null) return (0, -HourTiming.HourMs, hour);
        var screens = new Queue<(DateTime At, TimeSpan Length)>((screensToCome ?? Array.Empty<ScreenBreak>()).OrderBy(s => s.OffsetMs)
            .Select(s => (hour.AddMilliseconds(s.OffsetMs), TimeSpan.FromMilliseconds(s.LengthMs))));
        DateTime end;
        if (!last.IsPending) end = last.EndedAtUtc ?? (last.StartedAtUtc ?? hour) + last.AirLength;
        else
        {
            var cursor = HandoverUtc(list, nowUtc);
            end = cursor;
            DateTime StartAt(PlaylistEntry e)
            {
                var at = AirTime.NextStartAt(cursor, TimeSpan.Zero, e.Timing, e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc);
                return at < nowUtc ? nowUtc : at;
            }
            foreach (var e in list)
            {
                if (!e.IsPending) continue;
                var at = StartAt(e);
                while (screens.Count > 0 && screens.Peek().At <= at)
                {
                    var (fire, length) = screens.Dequeue();
                    cursor = (fire > cursor ? fire : cursor) + length;
                    at = StartAt(e);
                }
                cursor = at + e.AirLength;
                if (e.Id == last.Id) { end = cursor; break; }
            }
        }
        while (screens.Count > 0 && screens.Peek().At < hour.AddHours(1))
        {
            var (fire, length) = screens.Dequeue();
            end = (fire > end ? fire : end) + length;
        }
        long ms = (long)(end - hour).TotalMilliseconds;
        return ((int)Math.Clamp(ms, 0, int.MaxValue), (int)Math.Clamp(ms - HourTiming.HourMs, int.MinValue, int.MaxValue), end);
    }

    /// <summary>Ecart a 60:00 de l'heure telle que la playlist la jouera, suite regeneree et lignes gardees comprises, au-dela de la tolerance de la station.</summary>
    private static ScheduleConflictDto? DurationConflict(DateTime hour, int deltaMs, DateTime endUtc, TimeSpan tolerance, TimeZoneInfo tz)
    {
        long tol = (long)tolerance.TotalMilliseconds;
        string end = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(endUtc, DateTimeKind.Utc), tz).ToString("HH:mm:ss", CultureInfo.InvariantCulture);
        string detail = $"fin prévue de l'heure dans la playlist à {end} · écart {(deltaMs >= 0 ? "+" : "−")}{HourTiming.Fmt(TimeSpan.FromMilliseconds(Math.Abs(deltaMs)))} · tolérance {tolerance.TotalSeconds:0} s";
        if (deltaMs > tol)
        {
            var severity = deltaMs > 180_000 ? ConflictSeverity.Warning : ConflictSeverity.Info;
            return new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, severity, hour, null,
                $"L'heure, suite régénérée comprise, dépasse 60:00 de {HourTiming.Fmt(TimeSpan.FromMilliseconds(deltaMs))} : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourOverrun, severity), detail);
        }
        if (deltaMs < -tol)
            return new ScheduleConflictDto(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error, hour, null,
                $"Il manque {HourTiming.Fmt(TimeSpan.FromMilliseconds(-deltaMs))} pour arriver à 60:00, suite régénérée comprise : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourUnderrun, ConflictSeverity.Error), detail);
        return null;
    }

    /// <summary>
    /// Ordre du log d'une heure apres « Régénérer la suite » : d'abord ce qui n'est plus a venir (passe, a l'antenne, saute, hors de la playlist), dans
    /// l'ordre d'avant ; puis ce qui est a venir, dans l'ordre de la playlist. Un emplacement voice track vide retire de la suite (jamais diffuse) reste
    /// juste avant la ligne tiree qui le suivait.
    /// </summary>
    private static List<LogEntryRow> LogOrder(Playlist playlist, IEnumerable<LogEntryRow> all, IReadOnlyList<LogEntryRow> newRows)
    {
        var index = playlist.With(list =>
        {
            var d = new Dictionary<long, int>();
            for (int i = 0; i < list.Count; i++) if (list[i].IsPending) d[list[i].Id] = i;
            return d;
        });
        var keys = new Dictionary<LogEntryRow, double>(ReferenceEqualityComparer.Instance);
        double next = double.MaxValue;
        for (int i = newRows.Count - 1; i >= 0; i--)
        {
            var r = newRows[i];
            if (r.PlaylistEntryId is { } pid && index.TryGetValue(pid, out int at)) next = at;
            else keys[r] = next == double.MaxValue ? next : next - 0.5;
        }
        double Key(LogEntryRow r) => r.PlaylistEntryId is { } p && index.TryGetValue(p, out int i) ? i : keys.TryGetValue(r, out var k) ? k : -1;
        return all.Select(r => (Row: r, Key: Key(r))).OrderBy(x => x.Key >= 0 ? 1 : 0).ThenBy(x => x.Key >= 0 ? x.Key : x.Row.Position).Select(x => x.Row).ToList();
    }

    /// <summary>Instant ou la ligne a l'antenne laissera la place (depart du suivant) ; maintenant sans ligne a l'antenne.</summary>
    internal static DateTime HandoverUtc(Playlist playlist, DateTime nowUtc) => playlist.With(list => HandoverUtc((IReadOnlyList<PlaylistEntry>)list, nowUtc));

    /// <summary>Meme instant, sur une copie de la playlist (ou sous son verrou).</summary>
    internal static DateTime HandoverUtc(IReadOnlyList<PlaylistEntry> list, DateTime nowUtc)
    {
        var playing = list.LastOrDefault(e => e.Status == EntryStatus.Playing);
        var anchor = playing?.AirAnchorUtc ?? playing?.StartedAtUtc;
        if (playing is null || anchor is null) return nowUtc;
        var at = anchor.Value + playing.AirLength;
        return at > nowUtc ? at : nowUtc;
    }

    private static DateTime FloorHour(DateTime utc) => new(utc.Year, utc.Month, utc.Day, utc.Hour, 0, 0, DateTimeKind.Utc);

    /// <summary>
    /// Heures a venir que « Vider la playlist » vient de retirer (plus aucune de leurs lignes dans la playlist) : rendues au chargement
    /// automatique (etat « a charger »), elles reviennent a leur heure (H:45) au lieu d'etre perdues. L'heure en cours et les heures passees
    /// restent chargees : on les recharge avec « Charger une heure ». Retourne le nombre d'heures rendues.
    /// </summary>
    public async Task<int> ReleaseRemovedHoursAsync(int stationId, PlaylistStore store, IEnumerable<DateTime> hourStartsUtc, DateTime nowUtc, CancellationToken ct = default)
    {
        await _gate.WaitAsync(ct);
        try { return await ReleaseCoreAsync(stationId, store, hourStartsUtc, nowUtc, ct); }
        finally { _gate.Release(); }
    }

    private async Task<int> ReleaseCoreAsync(int stationId, PlaylistStore store, IEnumerable<DateTime> hourStartsUtc, DateTime nowUtc, CancellationToken ct)
    {
        var current = FloorHour(nowUtc);
        var hours = hourStartsUtc.Where(h => h > current).Distinct().Where(h => !store.Playlist.With(list => list.Any(e => e.LogHourUtc == h))).ToList();
        if (hours.Count == 0) return 0;
        using var db = _db();
        var rows = await db.LogHours.Include(h => h.Entries)
            .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.State == 1 && hours.Contains(h.HourStartUtc)).ToListAsync(ct);
        foreach (var h in rows)
        {
            h.State = 0;
            h.LoadedVersion = null; h.DroppedEntryIds = null; // rendue : plus rien de charge a suivre
            foreach (var e in h.Entries.Where(e => e.State == 1)) { e.State = 0; e.PlaylistEntryId = null; }
            // Lignes sautees a cause d'une heure libre : rendues aussi, sans leur note ; l'heure revient par le chemin qui s'appliquera a ce moment-la.
            foreach (var e in h.Entries.Where(e => e.State == 3 && HasFreeHourNote(e))) { e.State = 0; e.Note = WithoutFreeHourNote(e.Note); }
            _freeKnown.TryRemove((stationId, h.HourStartUtc), out _);
        }
        await db.SaveChangesAsync(ct);
        if (rows.Count > 0) _log.LogInformation("Playlist : {N} heure(s) a venir retiree(s), rendue(s) au chargement automatique ({Hours})", rows.Count,
            string.Join(", ", rows.Select(h => h.HourStartUtc.ToString("HH:mm", System.Globalization.CultureInfo.InvariantCulture) + " UTC")));
        return rows.Count;
    }

    private static async Task<Dictionary<int, string>> ScreenCodesAsync(RadioDbContext db, int stationId, IReadOnlyList<LogEntryRow> rows, CancellationToken ct)
    {
        var ids = rows.Where(r => r.ScreenListId is not null).Select(r => r.ScreenListId!.Value).Distinct().ToList();
        return ids.Count == 0 ? new Dictionary<int, string>()
            : await db.LogLists.AsNoTracking().Where(l => l.StationId == stationId && ids.Contains(l.Id)).ToDictionaryAsync(l => l.Id, l => l.Code, ct);
    }

    /// <summary>Ligne de log vers ligne de playlist ; un ecran recopie dans l'heure porte le code de sa liste en note (comme l'action InsertList).</summary>
    private static PlaylistEntry ToEntry(LogEntryRow r, DateTime hourStartUtc, IReadOnlyDictionary<int, string> screenCodes, long id = 0)
    {
        var e = SchedulingMapping.ToPlaylistEntry(r, hourStartUtc, id);
        if (r.ScreenListId is { } sl && screenCodes.TryGetValue(sl, out var code)) e.Note = code;
        return e;
    }

    /// <summary>Charge les heures planifiees dont le debut est avant nowUtc + horizon et qui ne sont pas terminees. Retourne le nombre de lignes ajoutees.</summary>
    public async Task<int> LoadDueHoursAsync(int stationId, PlaylistStore store, DateTime nowUtc, TimeSpan horizon, CancellationToken ct = default)
    {
        // Une seule insertion a la fois : le chargement periodique et le bouton de la playlist lisent l'etat en base puis ecrivent.
        await _gate.WaitAsync(ct);
        try { return await LoadCoreAsync(stationId, store, nowUtc, horizon, ct); }
        finally { _gate.Release(); }
    }

    private async Task<int> LoadCoreAsync(int stationId, PlaylistStore store, DateTime nowUtc, TimeSpan horizon, CancellationToken ct)
    {
        var lo = nowUtc.AddHours(-1);
        var hi = nowUtc + horizon;
        if (_scheduling is not null) await RefillEmptyHoursAsync(stationId, lo, hi, ct);
        using var db = _db();
        var hours = await db.LogHours.Include(h => h.Entries)
            .Where(h => h.StationId == stationId && h.LogListId == 0 && h.State == 0 && h.HourStartUtc < hi && h.HourStartUtc >= lo)
            .OrderBy(h => h.HourStartUtc).ToListAsync(ct);
        if (hours.Count == 0) return 0;

        int added = 0;
        bool cold = !store.Playlist.With(list => list.Any(e => e.IsPending || e.Status == EntryStatus.Playing));
        TimeZoneInfo? tz = null;
        var incidents = new List<IncidentDto>();
        // Heures libres a l'antenne, en attente ou chargees dans cette passe : sans elles (cas courant), rien de nouveau ne s'execute.
        var freeHours = await FreeHoursAsync(db, stationId, store, hours, ct);
        foreach (var hour in hours)
        {
            _freeKnown[(stationId, hour.HourStartUtc)] = hour.IsFree; // la garde le sait sans lecture (marquee ensuite : SetLoadedHourFreeAsync tient la memoire a jour)
            if (freeHours.Count > 0)
            {
                tz ??= GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
                var free = await LoadAfterFreeHourAsync(db, stationId, store, hour, freeHours, nowUtc, tz, incidents, ct);
                if (free is { } n) { added += n; continue; }
            }
            var rows = hour.Entries.OrderBy(e => e.Position).ToList();
            var allRows = rows;
            hour.State = 1;
            hour.LoadedVersion = hour.Version; hour.DroppedEntryIds = null; // la playlist joue cette version du log
            if (cold && hour.HourStartUtc < nowUtc)
            {
                // Reprise en cours d'heure : on saute les lignes dont la suivante aurait deja du commencer (la derniere : dont la fin est passee).
                int skip = 0;
                while (skip < rows.Count)
                {
                    var end = skip + 1 < rows.Count ? rows[skip + 1].ScheduledAtUtc : rows[skip].ScheduledAtUtc.AddMilliseconds(rows[skip].AirLengthMs > 0 ? rows[skip].AirLengthMs : rows[skip].DurationMs);
                    if (end > nowUtc) break;
                    rows[skip].State = 3;
                    skip++;
                }
                if (skip > 0)
                {
                    _log.LogInformation("Heure {Hour:HH:mm} UTC entamee au demarrage : {N} ligne(s) passee(s) sautee(s), reprise a {At:HH:mm:ss} UTC",
                        hour.HourStartUtc, skip, skip < rows.Count ? rows[skip].ScheduledAtUtc : nowUtc);
                    rows = rows.Skip(skip).ToList();
                }
                cold = false;
            }
            // Ecrans integres par un creneau Ecran (complement ADR-0011 du 2026-09-30) : leurs lignes arrivent avec l'heure, groupees sous le nom de
            // l'ecran (Screen), note = code de la liste comme l'action InsertList (l'as-run remonte a l'ecran d'origine).
            var screenIds = allRows.Where(r => r.ScreenListId is not null).Select(r => r.ScreenListId!.Value).Distinct().ToList();
            var codes = await ScreenCodesAsync(db, stationId, allRows, ct);
            var entries = rows.Select(r => ToEntry(r, hour.HourStartUtc, codes)).ToList();
            if (hour.IsFree) StripFreeHourTimes(rows, entries); // heure libre a son heure : elle part a son top, rien ne la coupe ensuite
            // Emplacements voice track encore vides (complement ADR-0014 du 2026-11-02) : jamais diffuses. Retires ici, avant la playlist : le moteur
            // ne voit que des lignes jouables, l'heure enchaine sans trou ; chacun est ecrit en incident.
            if (rows.Any(r => r.IsEmptyVoiceSlot()))
            {
                tz ??= GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
                (rows, entries) = DropEmptyVoiceSlots(allRows, rows, entries, tz, nowUtc, incidents);
            }
            // 1) base d'abord (les emplacements vides retires gardent leur etat 3 « sautée ») ; l'heure n'est chargee que telle qu'elle a ete lue : une edition
            // passee entre la lecture et ici (ecran deplace, ligne deplacee) la fait relire au tour suivant, rien n'entre dans la playlist.
            foreach (var r in rows) r.State = 1;
            if (!await SaveTakenHourAsync(db, hour, ct))
            {
                incidents.Clear();
                _log.LogInformation("Heure {Hour:HH:mm} UTC modifiee pendant son chargement : relue au prochain tour", hour.HourStartUtc);
                continue;
            }
            RaiseIncidents(incidents);
            // 2) puis playlist (memoire + ecriture differee), en un seul ajout groupe, a sa place : un evenement, une ecriture.
            var inserted = store.Playlist.InsertHour(hour.HourStartUtc, entries);
            if (inserted.Count == 0)
            {
                if (entries.Count > 0) _log.LogWarning("Heure {Hour:HH:mm} UTC deja presente dans la playlist : pas de seconde insertion", hour.HourStartUtc);
                continue;
            }
            for (int i = 0; i < rows.Count; i++) rows[i].PlaylistEntryId = inserted[i].Id;
            try
            {
                if (screenIds.Count > 0) await MarkScreensLoadedAsync(db, stationId, hour.HourStartUtc, allRows, screenIds, ct);
                await db.SaveChangesAsync(ct);
            }
            catch (Exception ex) { _log.LogWarning(ex, "Identifiants de playlist non enregistres pour l'heure {Hour}", hour.HourStartUtc); }
            added += rows.Count;
            int softTops = rows.Where((r, i) => r.Timing == (int)EntryTiming.Soft && entries[i].Timing == EntryTiming.Hard).Count();
            _log.LogInformation("Heure {Hour:HH:mm} UTC chargee dans la playlist : {N} element(s) ({Clock}){Soft}", hour.HourStartUtc, rows.Count, hour.ClockName,
                softTops > 0 ? " ; repere souple du debut d'heure joue comme heure fixe" : "");
        }
        return added;
    }

    // ------------------------------------------------------------------ heure libre (complement ADR-0011 du 2026-11-11)

    /// <summary>Note d'une ligne de l'heure suivante qui ne passe pas : « non diffusé : heure libre de 20 h jusqu'à 21:03:20 ».</summary>
    internal static string FreeHourNote(string freeHourLocal, string resumeLocal) => $"{FreeHourNotePrefix}{freeHourLocal} jusqu'à {resumeLocal}";

    private const string FreeHourNotePrefix = "non diffusé : heure libre de ";

    /// <summary>La ligne porte la note d'une heure libre (elle a ete sautee a cause d'elle).</summary>
    private static bool HasFreeHourNote(LogEntryRow r) => r.Note?.StartsWith(FreeHourNotePrefix, StringComparison.Ordinal) == true;

    /// <summary>Note d'une ligne sans la note « non diffusé : heure libre… » d'un chargement precedent (« Vider » puis retour de l'heure) ; null si rien ne reste.</summary>
    private static string? WithoutFreeHourNote(string? note)
    {
        if (note is null || !note.StartsWith(FreeHourNotePrefix, StringComparison.Ordinal)) return note;
        int sep = note.IndexOf(" · ", StringComparison.Ordinal);
        return sep < 0 ? null : note[(sep + 3)..];
    }

    /// <summary>Ligne de log sautee a cause de l'heure libre : etat 3, note devant la note d'origine (gardee derriere : « … · remplacé à la main »).</summary>
    private static void MarkNotAired(LogEntryRow r, string note)
    {
        string? own = WithoutFreeHourNote(r.Note);
        string text = string.IsNullOrEmpty(own) ? note : $"{note} · {own}";
        r.State = 3;
        r.Note = text.Length > 256 ? text[..256] : text;
        r.PlaylistEntryId = null;
    }

    /// <summary>Instant affiche a la seconde la plus proche : la fin projetee tombe a quelques millisecondes pres (depart reel, blocs audio).</summary>
    private static DateTime RoundSecond(DateTime utc) => new((utc.Ticks + TimeSpan.TicksPerSecond / 2) / TimeSpan.TicksPerSecond * TimeSpan.TicksPerSecond, DateTimeKind.Utc);

    private static string LocalText(DateTime utc, TimeZoneInfo tz, string format)
        => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz).ToString(format, CultureInfo.InvariantCulture);

    /// <summary>
    /// Heures libres qui comptent pour le chargement : celles des lignes a l'antenne ou en attente dans la playlist, et celles chargees dans la meme
    /// passe. Une requete, seulement quand il y a une heure a charger ; vide dans le cas courant (aucune heure libre).
    /// </summary>
    private static async Task<HashSet<DateTime>> FreeHoursAsync(RadioDbContext db, int stationId, PlaylistStore store, IReadOnlyList<LogHourRow> loading, CancellationToken ct)
    {
        var free = loading.Where(h => h.IsFree).Select(h => h.HourStartUtc).ToHashSet();
        var onAir = store.Playlist.With(list => list.Where(e => (e.IsPending || e.Status == EntryStatus.Playing) && e.LogHourUtc is not null)
            .Select(e => e.LogHourUtc!.Value).Distinct().ToList());
        if (onAir.Count == 0) return free;
        var hours = await db.LogHours.AsNoTracking()
            .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.IsFree && onAir.Contains(h.HourStartUtc))
            .Select(h => h.HourStartUtc).ToListAsync(ct);
        foreach (var h in hours) free.Add(h);
        return free;
    }

    /// <summary>Ecran pub que son evenement inserera encore dans une heure libre : instant de tir, duree, place (apres la ligne suivante, ou apres celle qui joue).</summary>
    internal readonly record struct FreeScreen(DateTime At, TimeSpan Length, bool AfterNext = false);

    /// <summary>
    /// Ecrans pub que leur evenement inserera encore dans les heures libres donnees (pas encore dans la playlist), a leur instant de tir, avec leur duree et
    /// leur place : la fin projetee d'une heure libre les compte, comme la duree de l'heure (<see cref="ProjectHour"/>) et le bandeau du poste. Vide sans
    /// programmation.
    /// </summary>
    private async Task<List<FreeScreen>> FreeScreensToComeAsync(int stationId, IEnumerable<DateTime> freeHours, DateTime nowUtc, CancellationToken ct)
    {
        var all = new List<FreeScreen>();
        if (_scheduling is null) return all;
        foreach (var h in freeHours.Distinct())
            foreach (var s in await _scheduling.ScreensToComeAsync(stationId, h, nowUtc, ct))
                all.Add(new FreeScreen(h.AddMilliseconds(s.OffsetMs), TimeSpan.FromMilliseconds(s.LengthMs), s.Placement == ScreenPlacement.AfterNext));
        return all.OrderBy(s => s.At).ToList();
    }

    /// <summary>
    /// Projection de ce qui passera avant l'heure <paramref name="hour"/> (sur une copie de la playlist ou sous son verrou) : depuis l'instant ou la
    /// ligne a l'antenne laissera la place, les lignes en attente enchainees avec <see cref="AirTime.NextStartAt"/>, jusqu'a la premiere ligne de l'heure
    /// (ou d'une heure posterieure, ou hors log a une heure imposee a partir de la fin de l'heure : la ou <see cref="Playlist.InsertHour"/> la placerait).
    /// Une ligne hors log a heure imposee dans l'heure n'y compte pas ; une commande ne prend pas l'antenne. Les ecrans que leur evenement inserera encore
    /// dans l'heure libre (<paramref name="screens"/>) prennent leur place comme l'action InsertList les insere (meme regle que <see cref="HourTiming.Apply"/>) :
    /// apres la ligne qui joue a leur tir, ou apres la suivante (position par defaut) ; un ecran qui part pendant la derniere ligne de l'heure libre en position
    /// par defaut passe apres la premiere ligne de l'heure suivante : il ne prolonge pas l'heure libre. Rend la fin prevue de la derniere ligne (ou du dernier
    /// ecran) d'une heure libre (<paramref name="freeHours"/>) et l'heure de cette ligne (null : aucune), et la fin prevue de tout ce qui passe avant l'heure.
    /// Une pause ou une ligne retouchee pendant qu'elle joue ne se voient qu'apres coup : la garde de recalage (<see cref="RealignAfterFreeHoursAsync"/>) relance
    /// la projection a chaque changement.
    /// </summary>
    internal static (DateTime? FreeEndUtc, DateTime? FreeHourUtc, DateTime EndUtc) ProjectBeforeHour(IReadOnlyList<PlaylistEntry> list, DateTime hour, IReadOnlySet<DateTime> freeHours,
        DateTime nowUtc, IReadOnlyList<FreeScreen>? screens = null)
    {
        var hourEnd = hour.AddHours(1);
        var cursor = HandoverUtc(list, nowUtc);
        var pendingScreens = (screens ?? Array.Empty<FreeScreen>()).OrderBy(s => s.At).ToList();
        DateTime? freeEnd = null, freeHour = null;
        var playing = list.LastOrDefault(e => e.Status == EntryStatus.Playing);
        var prevStart = playing?.AirAnchorUtc ?? playing?.StartedAtUtc ?? nowUtc; // depart de la ligne precedente (position par defaut des ecrans)
        // Dans l'heure libre : sa derniere ligne de log vue est libre ; une ligne hors log qui la suit (ajout a la main, ecran insere) la prolonge.
        bool inFree = playing is { LogHourUtc: { } ph } && freeHours.Contains(ph);
        if (playing is { LogHourUtc: { } playingHour } && freeHours.Contains(playingHour))
        {
            freeEnd = cursor;
            freeHour = playingHour;
        }
        // Ecrans dus avant la ligne qui part a « at » : apres la ligne qui joue a leur tir (tir avant « at »), ou apres la suivante (tir avant le depart de
        // la ligne precedente).
        void PlaceScreens(DateTime at, bool atEnd)
        {
            for (int k = 0; k < pendingScreens.Count;)
            {
                var s = pendingScreens[k];
                bool due = s.AfterNext ? s.At < prevStart : atEnd ? s.At < at : s.At <= at;
                if (!due) { k++; continue; }
                pendingScreens.RemoveAt(k);
                cursor = (s.At > cursor ? s.At : cursor) + s.Length;
                if (inFree) freeEnd = cursor;
            }
        }
        foreach (var e in list)
        {
            if (!e.IsPending) continue;
            // Meme predicat que Playlist.InsertHour : ligne de cette heure ou d'une heure de log posterieure, ou hors log a une heure imposee a partir de
            // la fin de l'heure.
            if (e.LogHourUtc is { } h ? h >= hour : e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f >= hourEnd) break;
            if (e.LogHourUtc is null && e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } inside && inside >= hour && inside < hourEnd) continue;
            if (e.IsCommand) continue;
            DateTime StartAt() { var t = AirTime.NextStartAt(cursor, TimeSpan.Zero, e.Timing, e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc); return t < nowUtc ? nowUtc : t; }
            var at = StartAt();
            int before = pendingScreens.Count;
            PlaceScreens(at, atEnd: false);
            if (pendingScreens.Count != before) at = StartAt();
            cursor = at + e.AirLength;
            prevStart = at;
            if (e.LogHourUtc is { } lh) inFree = freeHours.Contains(lh);
            if (inFree)
            {
                freeEnd = cursor;
                if (e.LogHourUtc is { } fh) freeHour = fh;
            }
        }
        // Ecrans qui partent pendant la fin de l'heure libre : apres elle, avant l'heure suivante (position par defaut : seulement s'ils sont partis avant le
        // depart de sa derniere ligne).
        if (inFree) PlaceScreens(cursor, atEnd: true);
        return (freeEnd, freeHour, cursor);
    }

    /// <summary>
    /// Heure libre : ses heures fixes et souples internes (lignes de position 1 et plus) sont retirees, pour que rien ne la coupe ; sa premiere ligne
    /// garde son top. Deja fait au marquage (<see cref="SchedulingService.SetHourFreeAsync"/>), refait ici par securite (import, ecran recopie).
    /// </summary>
    private static void StripFreeHourTimes(IReadOnlyList<LogEntryRow> rows, IReadOnlyList<PlaylistEntry> entries)
    {
        for (int i = 0; i < rows.Count; i++)
            if (rows[i].Position >= 1 && entries[i].Timing != EntryTiming.Normal) { entries[i].Timing = EntryTiming.Normal; entries[i].FixedTimeUtc = null; }
    }

    /// <summary>
    /// Filet contre le silence apres une heure libre : en enchainant les lignes depuis <paramref name="startUtc"/>, un repere souple qui ferait attendre
    /// l'antenne (rien a jouer avant son heure, et un repere souple n'a pas de bouche-trou) perd son heure et part a la suite. Les heures fixes restent
    /// (le bouche-trou comble le trou devant elles). Rend le nombre de reperes retires.
    /// </summary>
    private static int SoftNeverWaits(IEnumerable<PlaylistEntry> pending, DateTime startUtc)
    {
        int n = 0;
        var cursor = startUtc;
        foreach (var e in pending)
        {
            if (e.IsCommand) continue;
            if (e.Timing == EntryTiming.Soft && e.FixedTimeUtc is { } soft && soft > cursor + TimeSpan.FromSeconds(1)) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; n++; }
            var at = AirTime.NextStartAt(cursor, TimeSpan.Zero, e.Timing, e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc);
            cursor = (at > cursor || e.Timing == EntryTiming.Hard ? at : cursor) + e.AirLength;
        }
        return n;
    }

    /// <summary>Ce que l'heure qui suit une heure libre doit etre : lignes de log qui passent (dans l'ordre, avec leur ligne de playlist), lignes sautees.</summary>
    private sealed record NextHourPlan(List<LogEntryRow> Kept, List<PlaylistEntry> Entries, List<LogEntryRow> NotAired);

    /// <summary>
    /// L'heure <paramref name="y"/> qui suit une heure libre, d'apres son log (<paramref name="allRows"/>, dans l'ordre) : <paramref name="resumeAt"/> null,
    /// l'heure ordinaire (l'heure libre finit a temps : son top a l'heure) ; sinon calee sur la reprise :
    /// <list type="bullet">
    /// <item>heure ordinaire : les lignes dont la suivante aurait deja commence ne passent pas (<see cref="FreeHourRules.ResumeIndex"/> : jamais au milieu
    /// d'un ecran pub, qui repasse alors en entier) ; toute heure imposee deja passee a la reprise est retiree (top implicite de la position 0, heure reportee
    /// d'un emplacement voice track vide compris), les heures fixes et souples plus loin restent ; un repere souple que l'antenne atteindrait en avance perd
    /// son heure (<see cref="SoftNeverWaits"/>) ;</item>
    /// <item>heure libre elle aussi : en entier, sans heure imposee, rien ne saute.</item>
    /// </list>
    /// <paramref name="idOf"/> : identifiant de playlist de la ligne (0 = attribue a l'insertion). Emplacements voice track vides retires (incidents dans
    /// <paramref name="incidents"/>). Pur pour la playlist ; les lignes retirees comme emplacements vides passent a l'etat 3.
    /// </summary>
    private static NextHourPlan PlanNextHour(IReadOnlyList<LogEntryRow> allRows, DateTime y, bool yFree, DateTime? resumeAt, IReadOnlyDictionary<int, string> codes,
        TimeZoneInfo tz, DateTime nowUtc, ICollection<IncidentDto> incidents, Func<LogEntryRow, long>? idOf = null)
    {
        var rows = allRows.ToList();
        var notAired = new List<LogEntryRow>();
        if (resumeAt is { } r && !yFree)
        {
            int n = FreeHourRules.ResumeIndex(rows.Select(x => (x.ScheduledAtUtc, x.AirLengthMs > 0 ? x.AirLengthMs : x.DurationMs, x.ScreenListId)).ToList(), r);
            notAired = rows.Take(n).ToList();
            rows = rows.Skip(n).ToList();
        }
        var entries = rows.Select(x => ToEntry(x, y, codes, idOf?.Invoke(x) ?? 0)).ToList();
        if (yFree) StripFreeHourTimes(rows, entries);
        if (rows.Any(x => x.IsEmptyVoiceSlot())) (rows, entries) = DropEmptyVoiceSlots(allRows, rows, entries, tz, nowUtc, incidents);
        if (resumeAt is { } at)
        {
            foreach (var e in entries)
            {
                // Heure libre a la suite : sa premiere ligne part sans attendre son top. Heure ordinaire : une heure imposee deja passee a la reprise ferait
                // couper ou sauter ; les heures plus loin restent.
                var t = e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc;
                if (e.Timing != EntryTiming.Normal && (yFree || t is null || t <= at)) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; }
            }
            SoftNeverWaits(entries, at);
        }
        return new NextHourPlan(rows, entries, notAired);
    }

    /// <summary>Ligne hors log a heure imposee entre le debut de l'heure suivante et la reprise : elle couperait l'heure libre, elle passe a la reprise.</summary>
    private static int FreeIntruders(List<PlaylistEntry> list, DateTime y, DateTime resumeAt)
    {
        int n = 0;
        foreach (var e in list)
            if (e.IsPending && e.LogHourUtc is null && e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f >= y && f <= resumeAt) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; n++; }
        return n;
    }

    /// <summary>Incidents deja ecrits par station et heure (« Vider » puis retour de l'heure, passages de la garde) : jamais deux fois le meme.</summary>
    private readonly HashSet<(int Station, DateTime Hour, string Message)> _freeIncidents = new();

    private void FreeIncident(List<IncidentDto> incidents, int stationId, DateTime y, DateTime nowUtc, string message)
    {
        _freeIncidents.RemoveWhere(k => k.Hour < nowUtc.AddHours(-4));
        if (_freeIncidents.Add((stationId, y, message))) incidents.Add(new IncidentDto(nowUtc, "programmation", message, null, "server"));
    }

    private static string NamesOf(IReadOnlyList<LogEntryRow> rows)
    {
        static string Name(LogEntryRow r) => (r.Kind == ItemKind.Ad ? "spot " : "") + $"« {MediaDeleteRules.Label(r.Artist, r.Title)} »";
        const int Shown = 12;
        return string.Join(", ", rows.Take(Shown).Select(Name)) + (rows.Count > Shown ? $" et {rows.Count - Shown} autre(s)" : "");
    }

    /// <summary>
    /// Chargement de l'heure <paramref name="hour"/> quand une heure libre placee avant elle doit encore passer apres son debut
    /// (complement ADR-0011 du 2026-11-11). Null : la regle ne s'applique pas (heure libre absente, ou finie a temps), rien n'est touche et le chemin
    /// ordinaire charge l'heure. Sinon <c>resumeAt</c> = fin prevue de tout ce qui passe avant l'heure (<see cref="ProjectBeforeHour"/>, ecrans de l'heure
    /// libre a venir compris) et l'heure suit <see cref="PlanNextHour"/> : lignes sautees a l'etat 3 avec une note, jamais inserees, un incident les nomme
    /// (spots compris) ; heure entierement couverte : rien n'est insere. Une ligne hors log a heure imposee avant la reprise perd son heure.
    /// Pas de silence : la ligne de reprise est une ligne ordinaire, la suivante dans la playlist des le chargement (H:45), prechargee et enchainee au segue ;
    /// la garde de recalage la tient ensuite a jour si la fin de l'heure libre change. Rend le nombre de lignes ajoutees a la playlist.
    /// </summary>
    private async Task<int?> LoadAfterFreeHourAsync(RadioDbContext db, int stationId, PlaylistStore store, LogHourRow hour, IReadOnlySet<DateTime> freeHours, DateTime nowUtc,
        TimeZoneInfo tz, List<IncidentDto> incidents, CancellationToken ct)
    {
        var y = hour.HourStartUtc;
        if (store.Playlist.With(list => list.Any(e => e.LogHourUtc == y))) return null;
        var freeOnAir = store.Playlist.With(list => list.Where(e => (e.IsPending || e.Status == EntryStatus.Playing) && e.LogHourUtc is { } h && h < y && freeHours.Contains(h))
            .Select(e => e.LogHourUtc!.Value).Distinct().ToList());
        if (freeOnAir.Count == 0) return null;
        var screens = await FreeScreensToComeAsync(stationId, freeOnAir, nowUtc, ct);
        var projection = store.Playlist.With(list => ProjectBeforeHour(list, y, freeHours, nowUtc, screens));
        if (projection is not ({ } freeEnd, { } freeHour, var resumeAt) || freeEnd <= y || resumeAt <= y) return null;

        string resumeLocal = LocalText(RoundSecond(resumeAt), tz, "HH:mm:ss");
        string freeLabel = LocalText(freeHour, tz, "HH") + " h";
        string hourLabel = LocalText(y, tz, "HH") + " h";
        hour.State = 1;
        hour.LoadedVersion = hour.Version; hour.DroppedEntryIds = null;
        var allRows = hour.Entries.OrderBy(e => e.Position).ToList();
        var screenIds = allRows.Where(r => r.ScreenListId is not null).Select(r => r.ScreenListId!.Value).Distinct().ToList();
        var codes = await ScreenCodesAsync(db, stationId, allRows, ct);
        var plan = PlanNextHour(allRows, y, hour.IsFree, resumeAt, codes, tz, nowUtc, incidents);
        string note = FreeHourNote(freeLabel, resumeLocal);
        foreach (var r in plan.NotAired) MarkNotAired(r, note);
        foreach (var r in plan.Kept) { r.State = 1; r.Note = WithoutFreeHourNote(r.Note); }
        if (plan.NotAired.Count > 0)
        {
            string resume = plan.Entries.Count > 0 ? $"l'heure de {hourLabel} reprend à {resumeLocal} sur « {MediaDeleteRules.Label(plan.Entries[0].Artist, plan.Entries[0].Title)} »"
                : $"elle couvre toute l'heure de {hourLabel}";
            FreeIncident(incidents, stationId, y, nowUtc,
                $"Heure libre de {freeLabel} jusqu'à {resumeLocal} : {resume} ; {(plan.NotAired.Count == 1 ? "ne passe pas" : $"ne passent pas ({plan.NotAired.Count})")} : {NamesOf(plan.NotAired)}");
        }

        // 1) base d'abord (lignes non diffusees a l'etat 3), 2) puis playlist, a sa place, en un seul ajout groupe. Heure modifiee depuis sa lecture : rien.
        if (!await SaveTakenHourAsync(db, hour, ct)) { incidents.Clear(); return 0; }
        RaiseIncidents(incidents);
        var inserted = plan.Entries.Count == 0 ? Array.Empty<PlaylistEntry>() : store.Playlist.InsertHour(y, plan.Entries);
        if (inserted.Count == 0 && plan.Entries.Count > 0) _log.LogWarning("Heure {Hour:HH:mm} UTC deja presente dans la playlist : pas de seconde insertion", y);
        for (int i = 0; i < inserted.Count && i < plan.Kept.Count; i++) plan.Kept[i].PlaylistEntryId = inserted[i].Id;
        if (store.Playlist.With(list => FreeIntruders(list, y, resumeAt)) > 0) store.Playlist.Mutate(_ => { });
        try
        {
            if (screenIds.Count > 0) await MarkScreensLoadedAsync(db, stationId, y, allRows, screenIds, ct);
            await db.SaveChangesAsync(ct);
        }
        catch (Exception ex) { _log.LogWarning(ex, "Identifiants de playlist non enregistres pour l'heure {Hour}", y); }
        if (hour.IsFree)
            _log.LogInformation("Heure libre {Hour:HH:mm} UTC chargee a la suite de l'heure libre de {Free:HH:mm} UTC (fin prevue {At:HH:mm:ss} UTC) : {N} element(s), sans heure imposee",
                y, freeHour, resumeAt, inserted.Count);
        else
            _log.LogInformation("Heure {Hour:HH:mm} UTC calee apres l'heure libre de {Free:HH:mm} UTC : reprise a {At:HH:mm:ss} UTC, {N} element(s), {Expired} non diffuse(s) ({Clock})",
                y, freeHour, resumeAt, inserted.Count, plan.NotAired.Count, hour.ClockName);
        return inserted.Count;
    }

    // ------------------------------------------------------------------ garde de recalage (relecture du 2026-11-11)

    /// <summary>Delai sous lequel la garde ne touche plus a l'heure suivante : sa ligne de reprise est prechargee et armee pour l'enchainement.</summary>
    public static readonly TimeSpan RealignGuard = TimeSpan.FromSeconds(20);

    /// <summary>Apres un echec d'ecriture du log, la garde laisse l'heure en paix ce temps-la (jamais de nouvel essai a chaque changement de la playlist).</summary>
    public static readonly TimeSpan RealignRetry = TimeSpan.FromSeconds(30);

    /// <summary>Rendu par la garde quand le verrou du chargeur est tenu : rien n'a ete fait, elle repassera.</summary>
    public const int RealignBusy = -1;

    /// <summary>
    /// Marque heure libre des heures chargees vues dans la playlist, par station : une heure chargee ne se marque plus que par SetLoadedHourFreeAsync, qui la tient a jour. Rempli par
    /// le chargement (et une seule lecture pour une heure arrivee autrement : redemarrage, « Charger une heure ») ; retire quand l'heure est rendue (« Vider »)
    /// ou ancienne. Lu sans verrou : la garde decide en memoire s'il y a une heure libre.
    /// </summary>
    private readonly System.Collections.Concurrent.ConcurrentDictionary<(int Station, DateTime Hour), bool> _freeKnown = new();

    /// <summary>Heure suivante dont l'ecriture du log a echoue : pas de nouvel essai avant cet instant.</summary>
    private readonly System.Collections.Concurrent.ConcurrentDictionary<(int Station, DateTime Hour), DateTime> _realignRetryAt = new();

    /// <summary>Marque des heures donnees ; une lecture de la base seulement pour une heure encore inconnue (une fois : elle est ensuite en memoire).</summary>
    private async Task<HashSet<DateTime>> KnownFreeAsync(int stationId, IReadOnlyCollection<DateTime> hours, CancellationToken ct)
    {
        var unknown = hours.Where(h => !_freeKnown.ContainsKey((stationId, h))).ToList();
        if (unknown.Count > 0)
        {
            using var db = _db();
            var rows = await db.LogHours.AsNoTracking()
                .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && unknown.Contains(h.HourStartUtc))
                .Select(h => new { h.HourStartUtc, h.IsFree, h.State }).ToListAsync(ct);
            // Une heure presente dans la playlist ne se marque plus que par SetLoadedHourFreeAsync (qui tient cette memoire a jour) ; le chargement remet la valeur a jour s'il la
            // charge. Ligne d'une heure sans heure de log (supprimee) : jamais libre.
            // TryAdd : lue hors verrou, cette valeur peut etre perimee ; elle n'ecrase jamais celle qu'un chargement ou un marquage a posee entre-temps.
            foreach (var h in unknown) _freeKnown.TryAdd((stationId, h), rows.FirstOrDefault(r => r.HourStartUtc == h)?.IsFree ?? false);
        }
        return hours.Where(h => _freeKnown.GetValueOrDefault((stationId, h))).ToHashSet();
    }

    /// <summary>
    /// Garde de recalage de l'heure libre (relecture du 2026-11-11, decisions 1 et 2) : appelee par la station a chaque passage du chargeur et peu apres
    /// chaque changement de la playlist, seulement en AUTO, hors pause, quand le serveur tient l'antenne (rien en ASSIST, en LIVE, en pause, quand un studio
    /// local tient l'antenne, ni sur le flux de secours). La presence d'une heure libre se decide en memoire avant tout verrou : sans heure libre connue dans
    /// la playlist, rien, ni attente ni requete (une seule lecture pour une heure arrivee sans passer par le chargement). Le verrou du chargeur n'est jamais
    /// attendu : pris (chargement, geste d'un poste), la garde repassera au prochain changement ou chargement.
    /// <para>Pour l'heure qui suit une heure libre, deja chargee, la garde part des lignes de l'heure PRESENTES dans la playlist, dans leur ordre (une ligne
    /// retiree par l'operateur ne revient jamais, une ligne ajoutee ou deplacee a la main garde sa place) et ne decide que de ce qui passe autour de
    /// l'instant de reprise :</para>
    /// <list type="bullet">
    /// <item>heure pas encore partie : fin plus tardive, les lignes prevues avant la nouvelle reprise sortent de la playlist (sautees, etat 3, note), l'heure
    /// imposee deja passee de la ligne de reprise est retiree ; fin plus tot, seules les lignes que la garde ou le chargement ont sautees a cause de l'heure
    /// libre (etat 3, note « non diffusé : heure libre… ») reviennent, juste avant les lignes presentes, pour reprendre a la ligne prevue a la vraie fin (le
    /// top a son heure si l'heure libre finit avant). Jamais dans les <see cref="RealignGuard"/> qui precedent la reprise ;</item>
    /// <item>heure deja partie plus tot que prevu (PLAY NEXT pendant l'emission) : les lignes sautees prevues a partir de la vraie fin reviennent juste apres
    /// la ligne qui joue ;</item>
    /// <item>filet : un repere souple de l'heure que l'antenne atteindrait en avance perd son heure (jamais d'attente en silence).</item>
    /// </list>
    /// La base d'abord, la playlist ensuite : une ecriture du log qui echoue ne touche pas a la playlist, et l'heure n'est pas reessayee avant
    /// <see cref="RealignRetry"/>. Rend le nombre de lignes de playlist ajoutees, retirees ou retouchees ; <see cref="RealignBusy"/> si le verrou est tenu.
    /// </summary>
    public async Task<int> RealignAfterFreeHoursAsync(int stationId, PlaylistStore store, DateTime nowUtc, CancellationToken ct = default)
    {
        foreach (var k in _freeKnown.Keys.Where(k => k.Station == stationId && k.Hour < nowUtc.AddHours(-6)).ToList()) _freeKnown.TryRemove(k, out _);
        foreach (var k in _realignRetryAt.Where(kv => kv.Key.Station == stationId && kv.Value < nowUtc.AddHours(-1)).Select(kv => kv.Key).ToList()) _realignRetryAt.TryRemove(k, out _);
        var recent = store.Playlist.With(list => list.Where(e => e.LogHourUtc is { } h && h >= nowUtc.AddHours(-4)).Select(e => e.LogHourUtc!.Value).Distinct().ToList());
        if (recent.Count == 0) return 0;
        var free = await KnownFreeAsync(stationId, recent, ct);
        if (free.Count == 0) return 0;
        // Heures libres dont quelque chose est encore a venir ou a l'antenne, a partir d'elles : sinon, plus rien a recaler.
        var active = free.Where(f => store.Playlist.With(list => list.Any(e => e.LogHourUtc is { } h && h >= f && (e.IsPending || e.Status == EntryStatus.Playing)))).OrderBy(f => f).ToList();
        if (active.Count == 0) return 0;
        if (!await _gate.WaitAsync(0, ct)) return RealignBusy; // verrou tenu (chargement, geste d'un poste) : au prochain tour de la station
        try
        {
            int changed = 0;
            using var db = _db();
            var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
            // Heure libre dont la playlist a garde des heures imposees (marquage a moitie applique) : reparee d'abord, idempotent (complement du 2026-11-17).
            changed += await RepairActiveFreeHoursAsync(db, stationId, store, active, nowUtc, ct);
            foreach (var f in active)
            {
                var y = f.AddHours(1);
                // Heure entierement couverte : la suivante est recalee a son tour (trois heures au plus).
                for (int k = 0; k < 3; k++, y = y.AddHours(1))
                {
                    if (_realignRetryAt.TryGetValue((stationId, y), out var retry) && retry > nowUtc)
                    {
                        // Ecriture du log en echec il y a moins de RealignRetry : rien qui l'exige ; le filet contre le silence (playlist seule) reste.
                        if (store.Playlist.With(list => list.Any(e => e.LogHourUtc == y && !e.IsPending))) changed += SoftGuard(store, y, nowUtc);
                        break;
                    }
                    var (n, covered) = await RealignHourAsync(stationId, store, y, free, nowUtc, tz, ct);
                    changed += n;
                    if (!covered) break;
                }
            }
            return changed;
        }
        finally { _gate.Release(); }
    }

    /// <summary>Ligne de playlist de l'heure et sa ligne de log.</summary>
    private sealed record Present(PlaylistEntry Entry, LogEntryRow Row);

    /// <summary>
    /// Heure imposee voulue d'une ligne de l'heure qui suit une heure libre : celle du log (top implicite de la position 0 compris), aucune sur une heure
    /// libre a la suite ; une heure posee a la main sur la ligne (<paramref name="current"/>, ni celle du log ni retiree) reste la sienne. Toute heure deja
    /// passee a la reprise (<paramref name="resumeAt"/>) est retiree : elle couperait l'heure libre ou ferait sauter.
    /// </summary>
    private static (EntryTiming Timing, DateTime? At) WantedTiming(LogEntryRow r, PlaylistEntry? current, DateTime y, bool yFree, DateTime? resumeAt)
    {
        var e = SchedulingMapping.ToPlaylistEntry(r, y);
        bool byHand = current is { Timing: not EntryTiming.Normal } && (current.Timing, current.FixedTimeUtc) != (e.Timing, e.FixedTimeUtc);
        if (byHand) e = current!.Clone();
        else if (yFree && (resumeAt is not null || r.Position >= 1)) return (EntryTiming.Normal, null);
        var t = e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc;
        if (resumeAt is { } at && e.Timing != EntryTiming.Normal && (t is null || t <= at)) return (EntryTiming.Normal, null);
        return (e.Timing, e.FixedTimeUtc);
    }

    /// <summary>Une heure <paramref name="y"/> qui suit une heure libre : voir <see cref="RealignAfterFreeHoursAsync"/>. Rend les lignes touchees et si l'heure est entierement couverte.</summary>
    private async Task<(int Changed, bool Covered)> RealignHourAsync(int stationId, PlaylistStore store, DateTime y, IReadOnlySet<DateTime> free, DateTime nowUtc,
        TimeZoneInfo tz, CancellationToken ct)
    {
        using var db = _db();
        var row = await db.LogHours.Include(h => h.Entries).FirstOrDefaultAsync(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.HourStartUtc == y, ct);
        if (row is null || row.State != 1) return (0, false); // pas encore chargee : le chargement (H:45) appliquera la regle
        var snap = store.Playlist.With(list => list.Select(e => e.Clone()).ToList());
        var allRows = row.Entries.OrderBy(e => e.Position).ToList();
        var codes = await ScreenCodesAsync(db, stationId, allRows, ct);
        // Une ligne de l'heure deja partie, passee ou sautee par l'antenne : l'heure est commencee, seules des lignes sautees a cause de l'heure libre reviennent.
        if (snap.Any(e => e.LogHourUtc == y && !e.IsPending)) return (await AfterEarlyStartAsync(db, stationId, store, row, allRows, codes, snap, nowUtc, tz, ct), false);

        var freeBefore = snap.Where(e => (e.IsPending || e.Status == EntryStatus.Playing) && e.LogHourUtc is { } h && h < y && free.Contains(h)).Select(e => e.LogHourUtc!.Value).Distinct().ToList();
        var screens = await FreeScreensToComeAsync(stationId, freeBefore, nowUtc, ct);
        var (freeEnd, freeHour, resumeAt) = ProjectBeforeHour(snap, y, free, nowUtc, screens);
        // L'heure libre n'est plus a l'antenne (ce qui joue avant l'heure n'est pas d'elle) : l'heure suivante reste comme elle a ete calee.
        if (freeEnd is null) return (0, false);
        var byEntry = allRows.Where(r => r.PlaylistEntryId is not null).GroupBy(r => r.PlaylistEntryId!.Value).ToDictionary(g => g.Key, g => g.First());
        // Les lignes de l'heure presentes dans la playlist, dans leur ordre : la verite (retraits, deplacements, ajouts de l'operateur compris).
        var present = snap.Where(e => e.IsPending && e.LogHourUtc == y && e.Origin == EntryOrigin.Log && byEntry.ContainsKey(e.Id)).Select(e => new Present(e, byEntry[e.Id])).ToList();
        var first = present.FirstOrDefault()?.Entry;
        var current = first is not null
            ? AirTime.NextStartAt(resumeAt, TimeSpan.Zero, first.Timing, first.Timing == EntryTiming.Hard ? first.HardStartUtc : first.FixedTimeUtc) : resumeAt;
        if (current - nowUtc < RealignGuard || resumeAt - nowUtc < RealignGuard) return (0, false);
        bool aligned = freeEnd > y && resumeAt > y;
        // Revenir a l'heure ordinaire remettrait son top : jamais s'il est deja passe ou trop proche.
        if (!aligned && y - nowUtc < RealignGuard) return (0, false);
        bool yFree = row.IsFree;
        DateTime? at = aligned ? resumeAt : null;

        // Seules les lignes sautees a cause de l'heure libre peuvent revenir (jamais une ligne retiree par l'operateur) ; elles se placent devant les presentes.
        // Ce qui passe se decide sur les heures prevues du log (lignes presentes et lignes remettables, dans l'ordre du log) : une ligne deplacee a la main
        // garde sa place dans la playlist, elle ne passe pas si elle etait prevue avant la reprise.
        var presentRows = present.Select(p => p.Row).ToHashSet();
        var back = allRows.Where(r => r.State == 3 && HasFreeHourNote(r) && !r.IsEmptyVoiceSlot() && !presentRows.Contains(r)).ToList();
        var sequence = allRows.Where(r => presentRows.Contains(r) || back.Contains(r)).ToList();
        int n = at is { } r0 && !yFree
            ? FreeHourRules.ResumeIndex(sequence.Select(x => (x.ScheduledAtUtc, x.AirLengthMs > 0 ? x.AirLengthMs : x.DurationMs, x.ScreenListId)).ToList(), r0) : 0;
        var notAired = sequence.Take(n).ToHashSet();
        var restored = back.Where(r => !notAired.Contains(r)).ToList();
        var removed = present.Where(p => notAired.Contains(p.Row)).ToList();
        var kept = present.Where(p => !notAired.Contains(p.Row)).ToList();

        // Heures imposees voulues, puis le filet (repere souple atteint en avance) sur l'ordre final : lignes remises, puis le bloc present tel qu'il est.
        var restoredEntries = restored.Select(r => ToEntry(r, y, codes, store.Playlist.NewId())).ToList();
        foreach (var (e, r) in restoredEntries.Zip(restored)) { (e.Timing, e.FixedTimeUtc) = WantedTiming(r, null, y, yFree, at); e.LogHourUtc = y; e.Origin = EntryOrigin.Log; }
        var wanted = kept.ToDictionary(p => p.Entry.Id, p => WantedTiming(p.Row, p.Entry, y, yFree, at));
        var keptIds = kept.Select(p => p.Entry.Id).ToHashSet();
        var removedIds = removed.Select(p => p.Entry.Id).ToHashSet();
        if (at is { } startAt)
        {
            int firstIdx = snap.FindIndex(e => e.LogHourUtc == y && e.IsPending);
            var after = firstIdx < 0 ? Enumerable.Empty<PlaylistEntry>() : snap.Skip(firstIdx);
            var order = restoredEntries.Select(e => e.Clone()).Concat(after.Where(e => e.IsPending && !removedIds.Contains(e.Id))
                .TakeWhile(e => e.LogHourUtc is null || e.LogHourUtc == y).Select(e =>
                {
                    var c = e.Clone();
                    if (wanted.TryGetValue(e.Id, out var w)) (c.Timing, c.FixedTimeUtc) = w;
                    return c;
                })).ToList();
            SoftNeverWaits(order, startAt);
            foreach (var c in order)
                if (wanted.ContainsKey(c.Id)) wanted[c.Id] = (c.Timing, c.FixedTimeUtc);
                else if (restoredEntries.FirstOrDefault(x => x.Id == c.Id) is { } re) (re.Timing, re.FixedTimeUtc) = (c.Timing, c.FixedTimeUtc);
        }
        bool timingChanged = kept.Any(p => wanted[p.Entry.Id] != (p.Entry.Timing, p.Entry.FixedTimeUtc));
        int intruders = aligned ? store.Playlist.With(list => list.Count(e => e.IsPending && e.LogHourUtc is null && e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f >= y && f <= resumeAt)) : 0;
        bool covered = aligned && kept.Count == 0 && restored.Count == 0;
        if (removed.Count == 0 && restored.Count == 0 && !timingChanged && intruders == 0) return (0, covered);

        // 1) La base d'abord : un echec ne touche pas a la playlist, et l'heure n'est pas reessayee avant RealignRetry.
        string resumeLocal = LocalText(RoundSecond(resumeAt), tz, "HH:mm:ss");
        string freeLabel = LocalText(freeHour ?? y.AddHours(-1), tz, "HH") + " h";
        string hourLabel = LocalText(y, tz, "HH") + " h";
        var states = allRows.ToDictionary(r => r, r => (r.State, r.Note, r.PlaylistEntryId));
        foreach (var p in removed) MarkNotAired(p.Row, FreeHourNote(freeLabel, resumeLocal));
        foreach (var (r, e) in restored.Zip(restoredEntries)) { r.State = 1; r.Note = WithoutFreeHourNote(r.Note); r.PlaylistEntryId = e.Id; }
        var screenIds = allRows.Where(r => r.ScreenListId is not null).Select(r => r.ScreenListId!.Value).Distinct().ToList();
        try
        {
            if (screenIds.Count > 0) await MarkScreensLoadedAsync(db, stationId, y, allRows, screenIds, ct);
            await db.SaveChangesAsync(CancellationToken.None);
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            _realignRetryAt[(stationId, y)] = nowUtc + RealignRetry;
            _log.LogWarning("Heure {Hour:HH:mm} UTC : recalage apres l'heure libre non ecrit dans le log, playlist inchangee, nouvel essai dans {Retry} s : {Error}",
                y, (int)RealignRetry.TotalSeconds, ex.Message);
            return (0, false);
        }

        // 2) Puis la playlist, en une fois, si elle n'a pas bouge depuis la lecture ; sinon le log est remis comme avant et la garde repassera.
        bool applied = store.Playlist.With(list =>
        {
            var live = list.Where(e => e.IsPending && e.LogHourUtc == y && e.Origin == EntryOrigin.Log && byEntry.ContainsKey(e.Id)).Select(e => e.Id).ToList();
            if (!live.SequenceEqual(present.Select(p => p.Entry.Id)) || list.Any(e => e.LogHourUtc == y && !e.IsPending)) return false;
            foreach (var e in list.Where(e => keptIds.Contains(e.Id))) (e.Timing, e.FixedTimeUtc) = wanted[e.Id];
            // Les lignes remises precedent dans le log celles qui restent : devant la premiere ligne de l'heure presente, sinon a la place de l'heure.
            int insertAt = present.Count > 0 ? list.FindIndex(e => e.Id == present[0].Entry.Id) : InsertIndex(list, y);
            list.InsertRange(insertAt, restoredEntries);
            list.RemoveAll(e => removedIds.Contains(e.Id));
            if (aligned) FreeIntruders(list, y, resumeAt);
            return true;
        });
        if (!applied)
        {
            foreach (var (r, s) in states) (r.State, r.Note, r.PlaylistEntryId) = s;
            try { await db.SaveChangesAsync(CancellationToken.None); }
            catch (Exception ex) { _realignRetryAt[(stationId, y)] = nowUtc + RealignRetry; _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : log du recalage non remis", y); }
            return (0, false);
        }
        store.Playlist.Mutate(_ => { });

        var incidents = new List<IncidentDto>();
        string resume = kept.Count + restored.Count == 0 ? $"elle couvre toute l'heure de {hourLabel}"
            : aligned ? $"l'heure de {hourLabel} reprendra à {resumeLocal}" : $"l'heure de {hourLabel} partira à son heure";
        if (removed.Count > 0)
            FreeIncident(incidents, stationId, y, nowUtc, $"Heure libre de {freeLabel} : elle finit maintenant à {resumeLocal} ; {resume} ; "
                + $"{(removed.Count == 1 ? "ne passe plus" : $"ne passent plus ({removed.Count})")} : {NamesOf(removed.Select(p => p.Row).ToList())}");
        if (restored.Count > 0)
            FreeIncident(incidents, stationId, y, nowUtc, $"Heure libre de {freeLabel} : elle finit plus tôt, {(aligned ? $"à {resumeLocal}" : "avant l'heure")} ; {resume} ; "
                + $"{(restored.Count == 1 ? "passe de nouveau" : $"passent de nouveau ({restored.Count})")} : {NamesOf(restored)}");
        RaiseIncidents(incidents);
        _log.LogInformation("Heure {Hour:HH:mm} UTC recalee apres l'heure libre : {Mode}, {Out} non diffuse(s), {Back} remis, heures imposees {Timing}", y,
            aligned ? $"reprise a {resumeAt:HH:mm:ss} UTC" : "a son heure", removed.Count, restored.Count, timingChanged ? "retouchees" : "inchangees");
        return (removed.Count + restored.Count + (timingChanged ? 1 : 0) + intruders, covered);
    }

    /// <summary>Ou <see cref="Playlist.InsertHour"/> placerait l'heure <paramref name="y"/> : avant la premiere ligne en attente prevue plus tard, sinon a la fin.</summary>
    private static int InsertIndex(List<PlaylistEntry> list, DateTime y)
    {
        int first = list.FindIndex(e => e.IsPending);
        if (first < 0) return list.Count;
        for (int i = first; i < list.Count; i++)
            if (list[i].IsPending && (list[i].LogHourUtc is { } h ? h > y : list[i].Timing != EntryTiming.Normal && list[i].FixedTimeUtc is { } f && f >= y.AddHours(1))) return i;
        return list.Count;
    }

    /// <summary>
    /// L'heure qui suit une heure libre est deja partie : si elle est partie plus tot que prevu (l'heure libre a fini avant sa fin projetee, PLAY NEXT pendant
    /// l'emission par exemple), les lignes sautees a cause de l'heure libre et prevues a partir de la vraie fin reviennent juste apres la ligne qui joue (le top
    /// a son heure si la vraie fin precede l'heure : le bouche-trou comble le trou devant lui), jamais dans les <see cref="RealignGuard"/> qui precedent la fin
    /// de la ligne qui joue. La ligne partie en avance ne repasse pas. La base d'abord, la playlist ensuite. Puis le filet : un repere souple de l'heure que
    /// l'antenne atteindrait en avance perd son heure.
    /// </summary>
    private async Task<int> AfterEarlyStartAsync(RadioDbContext db, int stationId, PlaylistStore store, LogHourRow row, List<LogEntryRow> allRows, IReadOnlyDictionary<int, string> codes,
        List<PlaylistEntry> snap, DateTime nowUtc, TimeZoneInfo tz, CancellationToken ct)
    {
        var y = row.HourStartUtc;
        int changed = 0;
        var startedY = snap.Where(e => e.LogHourUtc == y && e.StartedAtUtc is not null && e.Status is EntryStatus.Playing or EntryStatus.Played).OrderBy(e => e.StartedAtUtc).ToList();
        if (startedY.Count == 0) return SoftGuard(store, y, nowUtc);
        var firstStarted = startedY[0];
        var realEnd = firstStarted.StartedAtUtc!.Value;
        int k = allRows.FindIndex(r => r.PlaylistEntryId == firstStarted.Id);
        var playing = snap.LastOrDefault(e => e.Status == EntryStatus.Playing);
        if (k > 0 && !row.IsFree && playing?.LogHourUtc == y && HandoverUtc(snap, nowUtc) - nowUtc >= RealignGuard)
        {
            int j = FreeHourRules.ResumeIndex(allRows.Select(x => (x.ScheduledAtUtc, x.AirLengthMs > 0 ? x.AirLengthMs : x.DurationMs, x.ScreenListId)).ToList(), realEnd);
            var back = allRows.Skip(j).Take(Math.Max(0, k - j)).Where(r => r.State == 3 && HasFreeHourNote(r) && !r.IsEmptyVoiceSlot()).ToList();
            if (back.Count > 0)
            {
                var entries = back.Select(r => ToEntry(r, y, codes, store.Playlist.NewId())).ToList();
                foreach (var e in entries)
                {
                    // Le top revient a son heure s'il est encore a venir ; une heure imposee deja passee (ou trop proche) partirait en retard ou couperait.
                    var t = e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc;
                    if (e.Timing != EntryTiming.Normal && (t is null || t - nowUtc < RealignGuard)) { e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null; }
                    e.LogHourUtc = y; e.Origin = EntryOrigin.Log;
                }
                // 1) La base d'abord.
                var states = back.ToDictionary(r => r, r => (r.State, r.Note, r.PlaylistEntryId));
                for (int i = 0; i < back.Count; i++) { back[i].State = 1; back[i].Note = WithoutFreeHourNote(back[i].Note); back[i].PlaylistEntryId = entries[i].Id; }
                var screenIds = allRows.Where(r => r.ScreenListId is not null).Select(r => r.ScreenListId!.Value).Distinct().ToList();
                try
                {
                    if (screenIds.Count > 0) await MarkScreensLoadedAsync(db, stationId, y, allRows, screenIds, ct);
                    await db.SaveChangesAsync(CancellationToken.None);
                }
                catch (Exception ex) when (ex is not OperationCanceledException)
                {
                    _realignRetryAt[(stationId, y)] = nowUtc + RealignRetry;
                    _log.LogWarning("Heure {Hour:HH:mm} UTC : lignes a remettre non ecrites dans le log, playlist inchangee, nouvel essai dans {Retry} s : {Error}",
                        y, (int)RealignRetry.TotalSeconds, ex.Message);
                    return SoftGuard(store, y, nowUtc);
                }
                // 2) Puis la playlist, si la ligne a l'antenne est toujours la meme ; sinon le log est remis comme avant.
                bool done = store.Playlist.With(list =>
                {
                    if (list.LastOrDefault(e => e.Status == EntryStatus.Playing)?.Id != playing.Id) return false;
                    int at = list.FindIndex(e => e.IsPending);
                    list.InsertRange(at < 0 ? list.Count : at, entries);
                    return true;
                });
                if (!done)
                {
                    foreach (var (r, s) in states) (r.State, r.Note, r.PlaylistEntryId) = s;
                    try { await db.SaveChangesAsync(CancellationToken.None); }
                    catch (Exception ex) { _realignRetryAt[(stationId, y)] = nowUtc + RealignRetry; _log.LogWarning(ex, "Heure {Hour:HH:mm} UTC : log des lignes remises non retabli", y); }
                }
                else
                {
                    store.Playlist.Mutate(_ => { });
                    var incidents = new List<IncidentDto>();
                    string when = LocalText(RoundSecond(realEnd), tz, "HH:mm:ss");
                    FreeIncident(incidents, stationId, y, nowUtc, $"Heure libre finie plus tôt, à {when} : l'heure de {LocalText(y, tz, "HH")} h a repris sur « "
                        + $"{MediaDeleteRules.Label(firstStarted.Artist, firstStarted.Title)} » ; {(back.Count == 1 ? "passe de nouveau, juste après" : $"passent de nouveau, juste après ({back.Count})")} : {NamesOf(back)}");
                    RaiseIncidents(incidents);
                    _log.LogInformation("Heure {Hour:HH:mm} UTC partie plus tot apres l'heure libre ({At:HH:mm:ss} UTC) : {N} ligne(s) remise(s) apres la ligne a l'antenne", y, realEnd, back.Count);
                    changed += back.Count;
                }
            }
        }
        return changed + SoftGuard(store, y, nowUtc);
    }

    /// <summary>
    /// Filet contre le silence (decision 2 de la relecture) : en enchainant ce qui reste a venir de l'heure <paramref name="y"/> depuis la fin de la ligne a
    /// l'antenne, un repere souple que l'antenne atteindrait en avance perd son heure : jamais d'attente en silence apres une heure libre (un repere souple
    /// n'a pas de bouche-trou, une heure fixe si). Rend le nombre de reperes retires.
    /// </summary>
    private int SoftGuard(PlaylistStore store, DateTime y, DateTime nowUtc)
    {
        int soft = store.Playlist.With(list => SoftNeverWaits(list.Where(e => e.IsPending).TakeWhile(e => e.LogHourUtc is null || e.LogHourUtc == y).ToList(), HandoverUtc(list, nowUtc)));
        if (soft == 0) return 0;
        store.Playlist.Mutate(_ => { });
        _log.LogInformation("Heure {Hour:HH:mm} UTC : {N} repere(s) souple(s) atteint(s) en avance apres l'heure libre, sans attente (jamais de silence)", y, soft);
        return soft;
    }


    /// <summary>
    /// Heures principales vides a charger (generees avant que la grille ait des horloges, generation de la nuit manquee) : regenerees d'apres la
    /// grille juste avant leur chargement, plutot que de laisser l'antenne a la musique de secours. Un essai par heure (sans horloge ni modele,
    /// elle reste vide) ; generation deja en cours ailleurs (verrou) : nouvel essai au passage suivant.
    /// </summary>
    private async Task RefillEmptyHoursAsync(int stationId, DateTime lo, DateTime hi, CancellationToken ct)
    {
        _refillTried.RemoveWhere(k => k.Hour < lo.AddHours(-2));
        List<DateTime> empty;
        using (var db = _db())
            empty = await db.LogHours.AsNoTracking()
                .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.State == 0 && !h.IsManuallyEdited && h.HourStartUtc < hi && h.HourStartUtc >= lo
                    && !h.Entries.Any())
                .OrderBy(h => h.HourStartUtc).Select(h => h.HourStartUtc).ToListAsync(ct);
        foreach (var hour in empty)
        {
            if (!_refillTried.Add((stationId, hour))) continue;
            try
            {
                var report = await _scheduling!.GenerateAsync(stationId, hour, hour.AddHours(1),
                    new GenerationOptions(Overwrite: false, RequestedBy: "chargement (heure vide)", AllLists: true, LockWait: TimeSpan.FromSeconds(5)), ct);
                int lines = report.Lists?.FirstOrDefault(l => l.LogListId == LogListDto.MainId)?.Entries ?? report.Entries;
                if (lines > 0) _log.LogInformation("Heure {Hour:HH:mm} UTC vide : regénérée d'après la grille avant son chargement ({N} élément(s))", hour, lines);
                else _log.LogWarning("Heure {Hour:HH:mm} UTC vide : la grille ne lui donne ni horloge ni modèle, elle reste vide", hour);
            }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                if (ex is GenerationBusyException) _refillTried.Remove((stationId, hour));
                _log.LogWarning("Heure {Hour:HH:mm} UTC vide non regénérée : {Error}", hour, ex.Message);
            }
        }
    }

    /// <summary>
    /// Retire les emplacements voice track encore vides des lignes a charger (complement ADR-0014 du 2026-11-02) : ligne de log en etat 3
    /// (sautee) avec une note, heure fixe ou souple de l'emplacement (ou top implicite d'une premiere ligne) passee a la ligne suivante quand elle
    /// enchaine, departs prevus des lignes suivantes avances de la duree nominale jusqu'a la prochaine heure imposee, un incident par emplacement
    /// (« voice track non enregistrée : 07:00, après « Titre » »). Pur : ni base, ni playlist.
    /// </summary>
    internal static (List<LogEntryRow> Rows, List<PlaylistEntry> Entries) DropEmptyVoiceSlots(IReadOnlyList<LogEntryRow> allRows,
        List<LogEntryRow> rows, List<PlaylistEntry> entries, TimeZoneInfo tz, DateTime nowUtc, ICollection<IncidentDto> incidents)
    {
        var keptRows = new List<LogEntryRow>(rows.Count);
        var kept = new List<PlaylistEntry>(entries.Count);
        (EntryTiming Timing, DateTime? At)? carried = null; // heure imposee d'un emplacement retire, pour la ligne suivante
        long shiftMs = 0; // temps d'antenne retire depuis la derniere heure imposee
        for (int i = 0; i < rows.Count; i++)
        {
            var r = rows[i];
            var e = entries[i];
            if (r.IsEmptyVoiceSlot())
            {
                if (e.Timing != EntryTiming.Normal) carried = (e.Timing, e.FixedTimeUtc);
                shiftMs += r.AirLengthMs > 0 ? r.AirLengthMs : r.VoiceSlotMs ?? 0;
                r.State = 3;
                r.Note = "voice track non enregistrée : retirée au chargement de l'heure";
                incidents.Add(new IncidentDto(nowUtc, "voicetrack", MissingVoiceMessage(r, allRows, tz), null, "server"));
                continue;
            }
            if (e.Timing != EntryTiming.Normal) shiftMs = 0; // sa propre heure imposee recale la suite
            else if (carried is { } c)
            {
                // Elle part a la place et a l'heure de l'emplacement retire ; la suite reste avancee d'autant.
                e.Timing = c.Timing;
                e.FixedTimeUtc = c.At;
            }
            carried = null;
            if (shiftMs > 0 && e.ScheduledAtUtc is { } at) e.ScheduledAtUtc = at.AddMilliseconds(-shiftMs);
            keptRows.Add(r);
            kept.Add(e);
        }
        return (keptRows, kept);
    }

    /// <summary>« voice track non enregistrée : 07:12, après « Titre » (VT après le titre 2) » ; en tete d'heure : « …, avant « Titre » ».</summary>
    internal static string MissingVoiceMessage(LogEntryRow slot, IReadOnlyList<LogEntryRow> hourRows, TimeZoneInfo tz)
    {
        var at = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(slot.ScheduledAtUtc, DateTimeKind.Utc), tz);
        static bool Audible(LogEntryRow x) => !x.IsEmptyVoiceSlot() && !AirTime.IsCommand(x.Kind, x.FilePath);
        var previous = hourRows.Where(x => x.Position < slot.Position && Audible(x)).OrderByDescending(x => x.Position).FirstOrDefault();
        var next = hourRows.Where(x => x.Position > slot.Position && Audible(x)).OrderBy(x => x.Position).FirstOrDefault();
        string where = previous is not null ? $"après « {previous.Title} »" : next is not null ? $"avant « {next.Title} »" : "heure sans autre élément";
        string label = string.IsNullOrWhiteSpace(slot.SourceLabel) ? "" : $" ({slot.SourceLabel})";
        return $"voice track non enregistrée : {at:HH:mm}, {where}{label}";
    }

    private void RaiseIncidents(List<IncidentDto> incidents)
    {
        foreach (var i in incidents)
        {
            _log.LogWarning("Incident programmation : {Message}", i.Message);
            try { _incident?.Invoke(i); }
            catch (Exception ex) { _log.LogWarning("Incident non transmis : {Error}", ex.Message); } // jamais un echec du chargement
        }
        incidents.Clear();
    }

    /// <summary>
    /// Ecrit le chargement de l'heure <paramref name="hour"/> (suivie par <paramref name="db"/> : etat de l'heure et de ses lignes deja poses) d'un seul
    /// tenant, et seulement si l'heure est encore telle qu'elle a ete lue. Dans une transaction (sous la strategie de
    /// reprise) : <c>UPDATE LogHours SET State = 1 WHERE Id = @id AND State = @etatLu AND Version = @versionLue</c>, puis les lignes (SaveChanges), puis
    /// commit. Une edition du LOG passee entre la lecture et ici (chaque edition augmente la version, ClaimHourAsync) fait rendre faux : rien n'est ecrit,
    /// l'heure et ses lignes sont oubliees du contexte, rien ne doit entrer dans la playlist, l'heure sera relue au tour suivant. Si l'ecriture des
    /// lignes echoue, tout est annule (l'heure reste a son etat d'avant, rechargee au tour suivant) et l'exception remonte : l'appelant n'a encore rien
    /// change dans la playlist. Une edition qui commence apres le commit trouve l'etat 1 et est refusee. Sans edition, meme effet qu'avant.
    /// </summary>
    private async Task<bool> SaveTakenHourAsync(RadioDbContext db, LogHourRow hour, CancellationToken ct)
    {
        var entry = db.Entry(hour);
        int readState = entry.Property(h => h.State).OriginalValue, readVersion = entry.Property(h => h.Version).OriginalValue;
        long id = hour.Id;
        bool taken = await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            int n = await db.LogHours.Where(h => h.Id == id && h.State == readState && h.Version == readVersion).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1), ct);
            if (n != 1) { await tx.RollbackAsync(ct); return false; }
            await db.SaveChangesAsync(acceptAllChangesOnSuccess: false, ct);
            await tx.CommitAsync(ct);
            return true;
        });
        if (taken) { db.ChangeTracker.AcceptAllChanges(); return true; }
        foreach (var e in hour.Entries) db.Entry(e).State = EntityState.Detached;
        entry.State = EntityState.Detached;
        _log.LogInformation("Heure {Hour:HH:mm} UTC (liste {List}) modifiee depuis sa lecture : pas chargee cette fois", hour.HourStartUtc, hour.LogListId);
        return false;
    }

    /// <summary>
    /// Heures des ecrans integres dans l'heure chargee : chargees a leur tour (etat 1), chaque ligne reliee a la ligne de playlist de sa copie
    /// (meme ordre ; une copie sautee au demarrage a froid l'est aussi) — l'as-run remonte a la liste de l'ecran, comme apres InsertList.
    /// </summary>
    private static async Task MarkScreensLoadedAsync(RadioDbContext db, int stationId, DateTime hourStartUtc, IReadOnlyList<LogEntryRow> mainRows, IReadOnlyCollection<int> screenIds, CancellationToken ct)
    {
        var screens = await db.LogHours.Include(h => h.Entries)
            .Where(h => h.StationId == stationId && h.HourStartUtc == hourStartUtc && screenIds.Contains(h.LogListId)).ToListAsync(ct);
        foreach (var screen in screens)
        {
            screen.State = 1;
            var copies = mainRows.Where(r => r.ScreenListId == screen.LogListId).ToList();
            var own = screen.Entries.OrderBy(e => e.Position).ToList();
            for (int k = 0; k < own.Count && k < copies.Count; k++)
            {
                own[k].State = copies[k].State;
                own[k].PlaylistEntryId = copies[k].PlaylistEntryId;
            }
        }
    }
}
