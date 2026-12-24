using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17), sans base ni playlist vivante : le rapprochement de la playlist
/// d'antenne d'une heure chargee avec son log modifie depuis le chargement. Frere de <see cref="LoadedHourTail"/>. Un rapprochement, pas un remplacement :
/// <list type="bullet">
/// <item><b>Ancre</b> : la derniere ligne intouchable de la playlist jusqu'a la derniere ligne de l'heure (ce qui joue, ce qui est passe, une ligne prechargee,
/// un depart a moins de <see cref="LoadedHourRegeneration.ImminentGuard"/>, une heure fixe a moins de <see cref="LoadedHourTail.HardGuard"/>, des « extraits à
/// venir » montes et les titres qu'ils annoncent, tout un ecran integre dont une ligne est intouchable). Avant elle et elle comprise, rien ne bouge.</item>
/// <item><b>Apres l'ancre</b>, de la premiere a la derniere ligne a venir de l'heure : l'ordre du log. Une ligne de playlist liee a sa ligne de log est
/// <b>reutilisee</b> (meme identifiant, memes retouches, meme lien de facturation des ecrans) ; une ligne de log ajoutee (etat 0) entre ; une ligne dont la
/// ligne de log a ete retiree ou remplacee (<see cref="LogHourRow.DroppedEntryIds"/>) sort ; une ligne de log trop tardive (placee avant ce qui ne bouge
/// plus) ne passe pas (etat 3, <see cref="LoadedHourReload.TooLateNote"/>). Une ligne de log liee a une ligne retiree a la main ne revient jamais.</item>
/// <item>Les lignes etrangeres au log de l'heure (ajout a la main, bouche-trou, ecran insere par son evenement, voix posee) restent ; une ligne de l'heure venue du log que le log ne connait pas reste, sauf empreinte d'une ligne non chargee retiree (<see cref="DroppedIds"/>),
/// ancrees apres la ligne qui les precedait (sans <c>keepManual</c>, les ajouts a la main et bouche-trous sortent).</item>
/// <item>Heures imposees : celles du log, mais jamais une heure qui n'est plus dans la playlist de l'heure (retiree au chargement : heure calee, chargee
/// en entier, apres une heure libre) ni une heure deja passee ou a moins de <see cref="LoadedHourTail.HardGuard"/> ; une ligne reutilisee dont l'heure est
/// celle du log ne change pas.</item>
/// <item>Coupure entre la playlist et le log : une ligne de l'heure venue du log sans ligne de log est <b>adoptee</b> par une ligne de log non chargee de
/// meme contenu (aucun doublon au rechargement suivant).</item>
/// </list>
/// Recharger deux fois de suite ne change rien la seconde fois.
/// </summary>
public sealed class LoadedHourReconciliation
{
    /// <summary>Une place de la nouvelle suite : une ligne de playlist gardee (identifiant) ou une ligne de log qui entre, avec son heure imposee.</summary>
    public sealed record Slot(long? ReuseId, LogEntryRow? NewRow, EntryTiming Timing, DateTime? FixedTimeUtc);

    public DateTime HourStartUtc { get; init; }
    /// <summary>Pourquoi rien ne peut se faire ; null sinon.</summary>
    public string? Refusal { get; init; }
    /// <summary>Ligne apres laquelle la suite rapprochee commence (null : en tete de playlist).</summary>
    public long? AfterId { get; init; }
    /// <summary>Lignes de la suite a la lecture, dans l'ordre (toutes a venir, d'un seul tenant apres <see cref="AfterId"/>).</summary>
    public List<long> RegionIds { get; init; } = new();
    /// <summary>Lignes en attente devant la suite a la lecture : rien ne doit s'y glisser ni en partir avant le rapprochement.</summary>
    public List<long> BeforeIds { get; init; } = new();
    public long? PlayingId { get; init; }
    /// <summary>Empreinte de chaque ligne de la suite a la lecture : retouchee depuis, rien ne se fait.</summary>
    public Dictionary<long, string> Fingerprints { get; init; } = new();
    /// <summary>La nouvelle suite, dans l'ordre.</summary>
    public List<Slot> NewRegion { get; init; } = new();

    public List<LogEntryRow> Added { get; init; } = new();
    public List<PlaylistEntry> Removed { get; init; } = new();
    public List<PlaylistEntry> Moved { get; init; } = new();
    /// <summary>Lignes reutilisees dont l'heure imposee change (avec la nouvelle).</summary>
    public List<(PlaylistEntry Entry, EntryTiming Timing, DateTime? FixedTimeUtc)> Retimed { get; init; } = new();
    public List<(PlaylistEntry Entry, string Reason)> Kept { get; init; } = new();
    public List<LogEntryRow> TooLate { get; init; } = new();
    /// <summary>Lignes ajoutees au log dont l'element n'est plus dans la mediatheque (supprime, fichier manquant) : elles n'entrent pas (etat 3, note).</summary>
    public List<LogEntryRow> Missing { get; init; } = new();
    /// <summary>Lignes retirees du log qui ne bougent plus (prechargees, a l'antenne, imminentes) : elles passent quand meme.</summary>
    public List<PlaylistEntry> FrozenDropped { get; init; } = new();
    /// <summary>Lignes de log non chargees qui adoptent une ligne de playlist de meme contenu (coupure entre la playlist et le log).</summary>
    public List<(LogEntryRow Row, long EntryId)> Adopted { get; init; } = new();
    /// <summary>Lignes de l'heure qui ne bougent pas : passees, a l'antenne, prechargees, sur le point de partir.</summary>
    public int Frozen { get; init; }
    /// <summary>Depart prevu de la premiere place de la nouvelle suite.</summary>
    public DateTime? FromUtc { get; init; }
    /// <summary>Depart prevu de chaque ligne de la nouvelle suite (gardees par identifiant, entrantes par identifiant de ligne de log, negatif).</summary>
    public Dictionary<long, DateTime> Starts { get; init; } = new();
    public List<string> Warnings { get; init; } = new();
    /// <summary>Empreinte de la decision (version du log, lignes qui entrent, sortent, bougent, changent d'heure, trop tardives, adoptees) : l'apercu la donne, la confirmation la rend.</summary>
    public string Token { get; init; } = "";

    public bool ChangesPlaylist => Added.Count + Removed.Count + Moved.Count + Retimed.Count > 0;
    public bool ChangesLog => Added.Count + TooLate.Count + Missing.Count + Adopted.Count > 0;

    private static LoadedHourReconciliation Refuse(DateTime hour, string why) => new() { HourStartUtc = hour, Refusal = why };

    /// <summary>Une ligne de log et une ligne de playlist portent le meme element (meme fiche, meme fichier, meme nature).</summary>
    private static bool SameItem(LogEntryRow r, PlaylistEntry e) => r.MediaItemId == e.MediaItemId && r.FilePath == e.FilePath && r.Kind == e.Kind;

    /// <summary>
    /// L'ancre de l'heure <paramref name="hour"/> dans la playlist : indice de la derniere ligne intouchable jusqu'a la derniere ligne de l'heure (-1 : aucune).
    /// Intouchable : a l'antenne ou passee, prechargee, depart a moins de <see cref="LoadedHourRegeneration.ImminentGuard"/>, heure fixe a moins de
    /// <see cref="LoadedHourTail.HardGuard"/>, « extraits à venir » montes et titres qu'ils annoncent, tout un ecran integre dont une ligne l'est. Tout ce qui
    /// est a l'ancre ou avant ne bouge pas : ni au rechargement, ni par l'edition du log (<see cref="FrozenIds"/>).
    /// </summary>
    public static int Anchor(IReadOnlyList<PlaylistEntry> playlist, DateTime hour, IReadOnlyList<LogEntryRow> rows, DateTime nowUtc)
    {
        int lastMine = -1;
        for (int i = 0; i < playlist.Count; i++) if (playlist[i].LogHourUtc == hour) lastMine = i;
        if (lastMine < 0) return -1;
        var index = new Dictionary<long, int>();
        for (int i = 0; i < playlist.Count; i++) index.TryAdd(playlist[i].Id, i);
        var starts = LoadedHourTail.ProjectStarts(playlist, nowUtc);
        var frozen = new bool[playlist.Count];
        for (int i = 0; i <= lastMine; i++)
        {
            var e = playlist[i];
            frozen[i] = !e.IsPending || e.Status != EntryStatus.Queued || LoadedHourTail.AnnouncedTitles(e) > 0
                || (starts.TryGetValue(e.Id, out var at) && at < nowUtc + LoadedHourRegeneration.ImminentGuard)
                || (e.Timing == EntryTiming.Hard && e.HardStartUtc is { } h && h < nowUtc + LoadedHourTail.HardGuard);
        }
        // Titres annonces par des « extraits à venir » montes : ils passent tels quels.
        for (int i = 0; i <= lastMine; i++)
        {
            int announced = LoadedHourTail.AnnouncedTitles(playlist[i]);
            for (int j = i + 1; j < playlist.Count && announced > 0; j++)
            {
                var x = playlist[j];
                if (x.Kind != ItemKind.Music || x.IsHookPlaceholder || x.Cues.HookInMs is not { } hi || x.Cues.HookOutMs is not { } ho || ho <= hi + 200) continue;
                announced--;
                if (j <= lastMine) frozen[j] = true;
            }
        }
        // Ecran integre dont une ligne ne bouge plus : il reste entier.
        var screens = rows.Where(r => r.ScreenListId is not null && r.PlaylistEntryId is { } pid && index.ContainsKey(pid))
            .GroupBy(r => r.ScreenListId!.Value).Select(g => g.Select(r => index[r.PlaylistEntryId!.Value]).ToList()).ToList();
        int anchor;
        while (true)
        {
            anchor = -1;
            for (int i = 0; i <= lastMine; i++) if (frozen[i]) anchor = i;
            bool grew = false;
            foreach (var lines in screens)
                if (lines.Any(k => k <= anchor) && lines.Any(k => k > anchor && k <= lastMine && !frozen[k]))
                    foreach (int k in lines) if (k <= lastMine && !frozen[k]) { frozen[k] = true; grew = true; }
            if (!grew) break;
        }
        return anchor;
    }

    /// <summary>Lignes de la playlist qui ne bougent plus pour l'heure <paramref name="hour"/> : l'ancre et tout ce qui la precede (<see cref="Anchor"/>).</summary>
    public static HashSet<long> FrozenIds(IReadOnlyList<PlaylistEntry> playlist, DateTime hour, IReadOnlyList<LogEntryRow> rows, DateTime nowUtc)
        => playlist.Take(Anchor(playlist, hour, rows, nowUtc) + 1).Select(e => e.Id).ToHashSet();

    /// <summary>
    /// Lit la playlist (copie, dans l'ordre) pour l'heure <paramref name="hourStartUtc"/>, ses lignes de log <paramref name="rows"/> (version
    /// <paramref name="version"/>) et les lignes de playlist dont la ligne de log a disparu <paramref name="dropped"/>. <paramref name="wanted"/> : la ligne de
    /// playlist que le chargement ferait d'une ligne de log (heures imposees comprises, identifiant 0).
    /// </summary>
    public static LoadedHourReconciliation Plan(IReadOnlyList<PlaylistEntry> playlist, DateTime hourStartUtc, IReadOnlyList<LogEntryRow> rows, IReadOnlySet<long> dropped,
        DateTime nowUtc, Func<LogEntryRow, PlaylistEntry> wanted, int version, bool keepManual = true, Func<DateTime, string>? local = null, IReadOnlySet<long>? unavailable = null)
    {
        var hour = hourStartUtc;
        bool Mine(PlaylistEntry e) => e.LogHourUtc == hour;
        int lastMine = -1;
        for (int i = 0; i < playlist.Count; i++) if (Mine(playlist[i])) lastMine = i;
        if (lastMine < 0) return Refuse(hour, "plus aucune ligne de cette heure n'est dans la playlist d'antenne : « Charger une heure » la remet");

        var ordered = rows.OrderBy(r => r.Position).ToList();
        var rowOf = new Dictionary<long, LogEntryRow>();
        foreach (var r in ordered) if (r.State == 1 && r.PlaylistEntryId is { } pid) rowOf.TryAdd(pid, r);
        var index = new Dictionary<long, int>();
        for (int i = 0; i < playlist.Count; i++) index.TryAdd(playlist[i].Id, i);
        var starts = LoadedHourTail.ProjectStarts(playlist, nowUtc);

        // 1. L'ancre : la derniere ligne intouchable jusqu'a la derniere ligne de l'heure (meme regle que l'edition du log, CheckLoadedEdit).
        int anchor = Anchor(playlist, hour, ordered, nowUtc);

        // 2. La suite : de la premiere a la derniere ligne a venir de l'heure apres l'ancre (une ligne a venir avant l'ancre est intouchable par construction).
        int first = -1, last = -1;
        for (int i = anchor + 1; i <= lastMine; i++)
            if (playlist[i].IsPending && Mine(playlist[i])) { if (first < 0) first = i; last = i; }
        int regionStart = first >= 0 ? first : anchor + 1;
        var region = first >= 0 ? playlist.Skip(first).Take(last - first + 1).ToList() : new List<PlaylistEntry>();
        bool started = playlist.Take(regionStart).Any(e => Mine(e));
        int frozenCount = playlist.Take(regionStart).Count(Mine);

        // Une heure qui joue avant son heure (chargee « en suivant », sans ses heures fixes) : la recharger la ramenerait a ses reperes.
        if (!started && region.Count > 0 && starts.TryGetValue(region[0].Id, out var firstAt) && firstAt < hour - TimeSpan.FromSeconds(1))
            return Refuse(hour, "cette heure passe avant son heure (chargée « en suivant », sans ses heures fixes) : la recharger la ramènerait à ses heures fixes et "
                + "l'antenne attendrait. Laissez-la jouer telle quelle, ou retirez ses lignes à venir et rechargez-la à son heure (« Charger une heure »)");

        // Position de log la plus haute de ce qui ne bouge plus : une ligne ajoutee au log avant elle arrive trop tard.
        int anchorRowPos = -1;
        for (int i = 0; i < regionStart; i++)
            if (rowOf.TryGetValue(playlist[i].Id, out var fr) && Mine(playlist[i])) anchorRowPos = Math.Max(anchorRowPos, fr.Position);
        // Defense : une ligne retiree du log qui ne bouge plus (prechargee, a l'antenne, ...) passe quand meme ; une ligne ajoutee au log devant les lignes de la suite la
        // remplacait sans doute : elle arrive trop tard, sinon les deux passeraient. L'apercu le dit.
        var frozenDropped = playlist.Take(regionStart).Where(e => e.IsPending && Mine(e) && dropped.Contains(e.Id)).ToList();

        // 3. Les lignes de la suite : liees a leur ligne de log, sorties du log, ou etrangeres (gardees, ancrees apres la ligne qui les precede).
        var linked = new Dictionary<long, LogEntryRow>();
        var removed = new List<PlaylistEntry>();
        var orphans = new List<PlaylistEntry>();
        var foreign = new List<(PlaylistEntry Entry, string Reason)>();
        foreach (var e in region)
        {
            if (Mine(e) && e.Origin == EntryOrigin.Log)
            {
                if (rowOf.TryGetValue(e.Id, out var r)) linked[e.Id] = r;
                else if (dropped.Contains(e.Id)) removed.Add(e);
                else orphans.Add(e);
            }
        }
        // Coupure entre la playlist et le log. Rechargement : la ligne non chargee porte deja l'identifiant de sa ligne de playlist (lien en attente, pose
        // avant la playlist) : adoptee par cet identifiant, et par lui seul. Chargement dont les identifiants n'ont pas ete ecrits (ligne chargee sans
        // identifiant) : adoptee par son contenu.
        var adopted = new List<(LogEntryRow Row, long EntryId)>();
        var pendingLink = ordered.Where(r => r.State == 0 && r.PlaylistEntryId is not null).GroupBy(r => r.PlaylistEntryId!.Value).ToDictionary(g => g.Key, g => g.First());
        var candidates = ordered.Where(r => r.State == 1 && r.PlaylistEntryId is null).ToList();
        foreach (var o in orphans)
        {
            // Lien en attente : seulement vers une ligne de cette heure, venue du log, du meme element (un identifiant pre-attribue jamais ecrit peut avoir
            // ete redonne apres un redemarrage).
            var linkedRow = pendingLink.GetValueOrDefault(o.Id) is { } p && SameItem(p, o) ? p : null;
            var match = linkedRow ?? candidates.FirstOrDefault(r => r.MediaItemId == o.MediaItemId && r.FilePath == o.FilePath && r.Kind == o.Kind);
            if (match is null) continue;
            candidates.Remove(match);
            adopted.Add((match, o.Id));
            linked[o.Id] = match;
        }
        // Lien en attente dont la ligne est deja hors de la suite (prechargee, passee depuis la coupure) : adoptee aussi, sans place (jamais deux fois).
        var regionIds = region.Select(e => e.Id).ToHashSet();
        foreach (var (pid, r) in pendingLink)
            if (!regionIds.Contains(pid) && playlist.FirstOrDefault(e => e.Id == pid) is { } line && Mine(line) && line.Origin == EntryOrigin.Log && SameItem(r, line)
                && !adopted.Any(a => ReferenceEquals(a.Row, r))) adopted.Add((r, pid));
        var adoptedRows = adopted.Select(a => a.Row).ToHashSet();
        foreach (var e in region)
        {
            if (linked.ContainsKey(e.Id) || removed.Contains(e)) continue;
            // Ligne de l'heure venue du log, inconnue du log et non adoptee : gardee (la playlist a pu etre ecrite avant le log : « Régénérer la suite »,
            // redemarrage, recalage apres une heure libre). Seul le log la fait sortir, par son identifiant (DroppedEntryIds : ligne retiree du log, lien en
            // attente compris).
            if (Mine(e) && e.Origin == EntryOrigin.Log)
            {
                foreign.Add((e, LoadedHourReload.KeptUnknown));
                continue;
            }
            string reason = e.Screen is not null && e.Origin != EntryOrigin.Manual ? LoadedHourRegeneration.KeptScreenInserted
                : e.Origin switch { EntryOrigin.Manual => LoadedHourReload.KeptManual, EntryOrigin.Filler => LoadedHourReload.KeptFiller, _ => LoadedHourReload.KeptOther };
            if (!keepManual && e.Origin is EntryOrigin.Manual or EntryOrigin.Filler && (e.LogHourUtc is null || Mine(e))) removed.Add(e);
            else foreign.Add((e, reason));
        }
        // Defense : rien ne sort que le log n'ait retire (identifiant ou empreinte) ou que l'operateur n'ait demande (sans « garder les ajouts ») ; jamais
        // une fin d'heure videe en silence.
        var unexplained = removed.Where(e => !dropped.Contains(e.Id) && !(!keepManual && e.Origin is EntryOrigin.Manual or EntryOrigin.Filler)).ToList();
        if (unexplained.Count > 0)
            return Refuse(hour, $"le rechargement retirerait {unexplained.Count} ligne(s) que le LOG n'a pas retirées (« {MediaDeleteRules.Label(unexplained[0].Artist, unexplained[0].Title)} »…) : rien n'a été rechargé. Retouchez la playlist d'antenne à la main");
        int firstRegionRowPos = linked.Values.Where(r => r.State == 1).Select(r => r.Position).DefaultIfEmpty(int.MaxValue).Min();
        var foreignIds = foreign.Select(f => f.Entry.Id).ToHashSet();
        var removedIds = removed.Select(e => e.Id).ToHashSet();
        var anchorOf = new Dictionary<long, long?>();
        long? lastSurvivor = null;
        foreach (var e in region)
        {
            if (removedIds.Contains(e.Id)) continue;
            if (foreignIds.Contains(e.Id)) anchorOf[e.Id] = lastSurvivor;
            lastSurvivor = e.Id;
        }

        // 4. Heures imposees permises : celles que les lignes de l'heure portent encore dans la suite (le chargement en a peut-etre retire).
        var allowed = region.Where(e => Mine(e) && e.Origin == EntryOrigin.Log && e.Timing != EntryTiming.Normal).Select(e => (e.Timing, e.FixedTimeUtc)).ToHashSet();
        (EntryTiming, DateTime?) Allowed(PlaylistEntry w)
        {
            if (w.Timing == EntryTiming.Normal) return (EntryTiming.Normal, null);
            if (!allowed.Contains((w.Timing, w.FixedTimeUtc))) return (EntryTiming.Normal, null);
            var t = w.Timing == EntryTiming.Hard ? w.HardStartUtc : w.FixedTimeUtc;
            if (t is null || t < nowUtc + LoadedHourTail.HardGuard) return (EntryTiming.Normal, null);
            return (w.Timing, w.FixedTimeUtc);
        }

        // 5. La nouvelle suite dans l'ordre du log, chaque ligne etrangere apres celle qui la precedait.
        var slots = new List<Slot>();
        var added = new List<LogEntryRow>();
        var tooLate = new List<LogEntryRow>();
        var missing = new List<LogEntryRow>();
        var retimed = new List<(PlaylistEntry, EntryTiming, DateTime?)>();
        var regionById = region.ToDictionary(e => e.Id);
        void ForeignAfter(long? id)
        {
            foreach (var f in foreign)
                if (anchorOf[f.Entry.Id] == id)
                {
                    slots.Add(new Slot(f.Entry.Id, null, f.Entry.Timing, f.Entry.FixedTimeUtc));
                    ForeignAfter(f.Entry.Id);
                }
        }
        ForeignAfter(null);
        var entryOfRow = linked.ToDictionary(kv => kv.Value, kv => kv.Key);
        foreach (var r in ordered)
        {
            if (entryOfRow.TryGetValue(r, out long id))
            {
                var e = regionById[id];
                var w = wanted(r);
                var timing = (e.Timing == w.Timing && e.FixedTimeUtc == w.FixedTimeUtc) ? (e.Timing, e.FixedTimeUtc) : Allowed(w);
                if (timing != (e.Timing, e.FixedTimeUtc)) retimed.Add((e, timing.Item1, timing.Item2));
                slots.Add(new Slot(id, null, timing.Item1, timing.Item2));
                ForeignAfter(id);
            }
            else if (r.State == 0 && !adoptedRows.Contains(r) && !r.IsEmptyVoiceSlot())
            {
                if (r.Position < anchorRowPos || (frozenDropped.Count > 0 && r.Position < firstRegionRowPos)) { tooLate.Add(r); continue; }
                if (unavailable?.Contains(r.Id) == true) { missing.Add(r); continue; }
                var (t, f) = Allowed(wanted(r));
                slots.Add(new Slot(null, r, t, f));
                added.Add(r);
            }
        }

        // 6. Lignes gardees qui changent de place les unes par rapport aux autres.
        var reusedOld = region.Where(e => linked.ContainsKey(e.Id)).Select(e => e.Id).ToList();
        var oldRank = reusedOld.Select((id, k) => (id, k)).ToDictionary(x => x.id, x => x.k);
        var newSeq = slots.Where(s => s.ReuseId is { } id && linked.ContainsKey(id)).Select(s => s.ReuseId!.Value).ToList();
        var inOrder = LoadedHourTail.LongestIncreasing(newSeq.Select(id => oldRank[id]).ToList());
        var moved = newSeq.Where((id, k) => !inOrder.Contains(k)).Select(id => regionById[id]).ToList();

        // 7. Projection de la playlist une fois rapprochee : departs, voix dont une voisine change.
        long Key(Slot s) => s.ReuseId ?? -s.NewRow!.Id;
        var simulated = playlist.Take(regionStart).Select(e => e.Clone()).ToList();
        foreach (var s in slots)
        {
            PlaylistEntry c;
            if (s.ReuseId is { } id) c = regionById[id].Clone();
            else { var w = wanted(s.NewRow!); c = Copy(w, -s.NewRow!.Id); }
            c.Timing = s.Timing; c.FixedTimeUtc = s.FixedTimeUtc;
            simulated.Add(c);
        }
        simulated.AddRange(playlist.Skip(regionStart + region.Count).Select(e => e.Clone()));
        var newStarts = LoadedHourTail.ProjectStarts(simulated, nowUtc);
        var warnings = VoiceWarnings(playlist, simulated);
        foreach (var d in frozenDropped)
            warnings.Add($"« {MediaDeleteRules.Label(d.Artist, d.Title)} » est déjà préparé à l'antenne : il passe quand même, bien que retiré du LOG. Retirez-le dans la playlist d'antenne s'il ne doit pas passer.");
        warnings.AddRange(TimingWarnings(playlist, simulated, hour, nowUtc, local ?? (t => t.ToString("HH:mm:ss", CultureInfo.InvariantCulture) + " UTC")));

        int beforeCount = regionStart;
        string hash = Hash(string.Join("|", hour.Ticks, version, keepManual,
            "A" + string.Join(",", added.Select(r => r.Id)), "R" + string.Join(",", removed.Select(e => e.Id)), "M" + string.Join(",", moved.Select(e => e.Id)),
            "T" + string.Join(",", retimed.Select(x => $"{x.Item1.Id}:{(int)x.Item2}:{x.Item3?.Ticks}")), "L" + string.Join(",", tooLate.Select(r => r.Id)), "X" + string.Join(",", missing.Select(r => r.Id)), "F" + string.Join(",", frozenDropped.Select(e => e.Id)),
            "D" + string.Join(",", adopted.Select(a => $"{a.Row.Id}:{a.EntryId}"))));

        return new LoadedHourReconciliation
        {
            HourStartUtc = hour,
            AfterId = regionStart > 0 ? playlist[regionStart - 1].Id : null,
            RegionIds = region.Select(e => e.Id).ToList(),
            BeforeIds = playlist.Take(beforeCount).Where(e => e.IsPending).Select(e => e.Id).ToList(),
            PlayingId = playlist.LastOrDefault(e => e.Status == EntryStatus.Playing)?.Id,
            Fingerprints = region.ToDictionary(e => e.Id, LoadedHourTail.Fingerprint),
            NewRegion = slots,
            Added = added,
            Removed = removed,
            Moved = moved,
            Retimed = retimed,
            Kept = foreign,
            TooLate = tooLate,
            Missing = missing,
            FrozenDropped = frozenDropped,
            Adopted = adopted,
            Frozen = frozenCount,
            FromUtc = slots.Count > 0 && newStarts.TryGetValue(Key(slots[0]), out var from) ? from : region.Count > 0 ? starts.GetValueOrDefault(region[0].Id) : null,
            Starts = slots.Where(s => newStarts.ContainsKey(Key(s))).ToDictionary(Key, s => newStarts[Key(s)]),
            Warnings = warnings,
            Token = hash,
        };
    }

    /// <summary>
    /// Fait le rapprochement dans la playlist <paramref name="list"/> (sous son verrou), en une fois, avec les lignes entrantes <paramref name="fresh"/> (par
    /// identifiant de ligne de log, identifiant de playlist deja pris). Faux, sans rien toucher, si l'antenne a bouge depuis la lecture : autre ligne a
    /// l'antenne, ligne glissee ou partie devant la suite, suite changee, ligne de la suite prechargee, retouchee ou sur le point de partir.
    /// </summary>
    public bool Apply(List<PlaylistEntry> list, IReadOnlyDictionary<long, PlaylistEntry> fresh, DateTime nowUtc)
    {
        if (Refusal is not null) return false;
        int at = AfterId is { } after ? list.FindIndex(e => e.Id == after) + 1 : 0;
        if (AfterId is not null && at == 0) return false;
        if (at + RegionIds.Count > list.Count) return false;
        for (int k = 0; k < RegionIds.Count; k++)
        {
            var e = list[at + k];
            if (e.Id != RegionIds[k] || e.Status != EntryStatus.Queued || LoadedHourTail.Fingerprint(e) != Fingerprints[e.Id]) return false;
        }
        if (list.LastOrDefault(e => e.Status == EntryStatus.Playing)?.Id != PlayingId) return false;
        if (!list.Take(at).Where(e => e.IsPending).Select(e => e.Id).SequenceEqual(BeforeIds)) return false;
        if (RegionIds.Count > 0)
        {
            var starts = LoadedHourTail.ProjectStarts(list, nowUtc);
            if (starts.TryGetValue(RegionIds[0], out var first) && first < nowUtc + LoadedHourRegeneration.ImminentGuard) return false;
        }
        var live = list.Skip(at).Take(RegionIds.Count).ToDictionary(e => e.Id);
        var next = new List<PlaylistEntry>(NewRegion.Count);
        foreach (var s in NewRegion)
        {
            if (s.ReuseId is { } id)
            {
                var e = live[id];
                e.Timing = s.Timing; e.FixedTimeUtc = s.FixedTimeUtc;
                next.Add(e);
            }
            else
            {
                var e = fresh[s.NewRow!.Id];
                e.Timing = s.Timing; e.FixedTimeUtc = s.FixedTimeUtc;
                next.Add(e);
            }
        }
        list.RemoveRange(at, RegionIds.Count);
        list.InsertRange(at, next);
        return true;
    }

    /// <summary>
    /// Ce que le rapprochement change devant une heure imposee, sur les departs prevus (meme projection que <see cref="LoadedHourTail.ProjectStarts"/>) : un
    /// repere souple atteint plus tot qu'avant attend en silence (un repere souple n'a pas de bouche-trou) ; une heure fixe atteinte plus tard qu'avant coupe ce
    /// qui joue. Seulement ce qui s'aggrave par rapport a la playlist d'avant : l'operateur sait ce que son geste fera a l'antenne.
    /// </summary>
    private static List<string> TimingWarnings(IReadOnlyList<PlaylistEntry> before, IReadOnlyList<PlaylistEntry> after, DateTime hour, DateTime nowUtc, Func<DateTime, string> local)
    {
        static Dictionary<long, (TimeSpan Gap, TimeSpan Overrun)> Edges(IReadOnlyList<PlaylistEntry> list, DateTime now)
        {
            var starts = LoadedHourTail.ProjectStarts(list, now);
            var edges = new Dictionary<long, (TimeSpan, TimeSpan)>();
            DateTime? prevEnd = LogLoader.HandoverUtc(list, now);
            foreach (var e in list)
            {
                if (!e.IsPending || !starts.TryGetValue(e.Id, out var at)) continue;
                if (prevEnd is { } end && e.Timing != EntryTiming.Normal)
                    edges[e.Id] = (at > end ? at - end : TimeSpan.Zero, end > at ? end - at : TimeSpan.Zero);
                prevEnd = at + e.AirLength;
            }
            return edges;
        }
        var old = Edges(before, nowUtc);
        var now = Edges(after, nowUtc);
        var warnings = new List<string>();
        var tolerance = TimeSpan.FromSeconds(1);
        foreach (var e in after)
        {
            if (!now.TryGetValue(e.Id, out var edge) || e.FixedTimeUtc is not { } at) continue;
            var was = old.GetValueOrDefault(e.Id);
            string name = $"« {MediaDeleteRules.Label(e.Artist, e.Title)} »";
            if (e.Timing == EntryTiming.Soft && edge.Gap > was.Gap + tolerance)
                warnings.Add($"Silence d'environ {(int)Math.Round(edge.Gap.TotalSeconds)} s avant {name} (repère souple de {local(at)}) : ce qui passe avant lui devient plus court. "
                    + "Complétez le LOG avant lui, ou retouchez la playlist après le rechargement.");
            else if (e.Timing == EntryTiming.Hard && edge.Overrun > was.Overrun + tolerance)
                warnings.Add($"L'heure fixe de {local(at)} ({name}) coupera ce qui joue d'environ {(int)Math.Round(edge.Overrun.TotalSeconds)} s : ce qui passe avant elle devient plus long.");
            else if (e.Timing == EntryTiming.Hard && edge.Gap > was.Gap + tolerance)
                warnings.Add($"Trou d'environ {(int)Math.Round(edge.Gap.TotalSeconds)} s avant l'heure fixe de {local(at)} ({name}) : silence à l'antenne si le bouche-trou ne trouve rien pour le combler. "
                    + "Complétez le LOG avant elle, ou retouchez la playlist après le rechargement.");
        }
        // Fin de l'heure, quand rien n'est encore prevu apres elle (heure suivante pas chargee) : elle tombe plus tot qu'avant le top.
        static DateTime? EndOfHour(IReadOnlyList<PlaylistEntry> list, DateTime h, DateTime now)
        {
            var starts = LoadedHourTail.ProjectStarts(list, now);
            var pending = list.Where(e => e.IsPending && starts.ContainsKey(e.Id)).ToList();
            if (pending.Count == 0 || pending[^1].LogHourUtc != h) return null;
            return starts[pending[^1].Id] + pending[^1].AirLength;
        }
        var top = hour.AddHours(1);
        if (EndOfHour(after, hour, nowUtc) is { } endNow && endNow < top - tolerance && (EndOfHour(before, hour, nowUtc) is not { } endBefore || endBefore > endNow + tolerance))
            warnings.Add($"L'heure finit vers {local(endNow)}, {(int)Math.Round((top - endNow).TotalSeconds)} s avant le top de {local(top)} : silence jusqu'au top si rien ne s'y ajoute (heure suivante pas encore chargée). "
                + "Complétez le LOG, ou retouchez la playlist après le rechargement.");
        return warnings;
    }

    /// <summary>Voix (ligne voice track) dont la voisine d'avant ou d'apres change : la voix etait calee sur elle.</summary>
    private static List<string> VoiceWarnings(IReadOnlyList<PlaylistEntry> before, IReadOnlyList<PlaylistEntry> after)
    {
        static (long?, long?) Around(IReadOnlyList<PlaylistEntry> list, int i)
        {
            long? prev = null, next = null;
            for (int j = i - 1; j >= 0; j--) if (!list[j].IsCommand) { prev = list[j].Id; break; }
            for (int j = i + 1; j < list.Count; j++) if (!list[j].IsCommand) { next = list[j].Id; break; }
            return (prev, next);
        }
        var title = new Dictionary<long, string>();
        foreach (var e in before.Concat(after)) title[e.Id] = MediaDeleteRules.Label(e.Artist, e.Title);
        var warnings = new List<string>();
        for (int i = 0; i < after.Count; i++)
        {
            var v = after[i];
            if (v.Kind != ItemKind.Voicetrack || !(v.IsPending || v.Status == EntryStatus.Playing)) continue;
            int k = -1;
            for (int j = 0; j < before.Count; j++) if (before[j].Id == v.Id) { k = j; break; }
            if (k < 0) continue;
            var (op, on) = Around(before, k);
            var (np, nn) = Around(after, i);
            if (op == np && on == nn) continue;
            string Name(long? id) => id is { } x && title.TryGetValue(x, out var t) ? $"« {t} »" : "rien";
            warnings.Add($"La voix « {v.Title} » était calée entre {Name(op)} et {Name(on)} : elle passera entre {Name(np)} et {Name(nn)}. Réécoutez-la, ou déplacez-la dans la playlist.");
        }
        return warnings;
    }

    private static PlaylistEntry Copy(PlaylistEntry w, long id) => new()
    {
        Id = id,
        MediaItemId = w.MediaItemId,
        Kind = w.Kind,
        Title = w.Title,
        Artist = w.Artist,
        FilePath = w.FilePath,
        DurationMs = w.DurationMs,
        Cues = w.Cues,
        Timing = w.Timing,
        FixedTimeUtc = w.FixedTimeUtc,
        FadeOutMs = w.FadeOutMs,
        Origin = w.Origin,
        LogHourUtc = w.LogHourUtc,
        Screen = w.Screen,
        Note = w.Note,
        Overlay = w.Overlay,
        Duck = w.Duck,
        ScheduledAtUtc = w.ScheduledAtUtc,
    };

    private static string Hash(string text) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text)))[..24].ToLowerInvariant();
}

/// <summary>
/// Lignes de playlist que le log a retirees pendant que l'heure est chargee (<see cref="LogHourRow.DroppedEntryIds"/>), sans borne : ligne de log retiree
/// ou remplacee, et ligne non chargee (etat 0) retiree alors qu'elle portait deja l'identifiant de sa ligne de playlist (lien en attente pose par un
/// rechargement coupe avant d'ecrire le log). Seules ces lignes sortent au rechargement.
/// </summary>
internal static class DroppedIds
{
    public static HashSet<long> Read(string? text)
    {
        var ids = new HashSet<long>();
        if (string.IsNullOrWhiteSpace(text)) return ids;
        foreach (var part in text.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
            if (long.TryParse(part, NumberStyles.Integer, CultureInfo.InvariantCulture, out long id)) ids.Add(id);
        return ids;
    }

    /// <summary>Colonne a ecrire, sans borne (aucune ligne retiree n'est oubliee) ; null sans identifiant.</summary>
    public static string? Write(IEnumerable<long> ids)
    {
        var list = ids.Distinct().ToList();
        return list.Count == 0 ? null : string.Join(",", list.Select(i => i.ToString(CultureInfo.InvariantCulture)));
    }
}
