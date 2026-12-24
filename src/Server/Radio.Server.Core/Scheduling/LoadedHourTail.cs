using System.Security.Cryptography;
using System.Text;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// « Régénérer la suite » d'une heure chargee (complement ADR-0011 du 2026-11-08), sans base ni playlist vivante : ce que la playlist
/// d'antenne contient de l'heure, ligne par ligne, et ce qui peut etre remplace. Pur, donc teste sans serveur.
/// <list type="bullet">
/// <item><b>Jamais touches</b> : ce qui joue, ce qui est passe, ce qui est deja precharge dans un player, ce qui part dans moins de
/// <see cref="LoadedHourRegeneration.ImminentGuard"/>, une heure fixe a moins de <see cref="HardGuard"/>, ce que l'animateur a ajoute ou deplace,
/// une ligne aux marqueurs retouches, une voix enregistree (ligne voice track, voix posee) et ses voisines, un ecran pub commence ou incomplet, un
/// ecran insere par son evenement, des « extraits à venir » en montage et les titres qu'ils annoncent, une ligne que le log ne connait pas, les autres heures.</item>
/// <item><b>Remplacees</b> : les lignes a venir de l'heure, venues du log et non retouchees, qui se suivent a partir de la premiere. Des qu'une ligne
/// de l'heure reste a venir apres elles, la suite s'arrete a la premiere ligne a venir qui les suit, quelle que soit son heure (<see cref="StopEntry"/>,
/// depart <see cref="UntilUtc"/>) : elle et tout ce qui la suit gardent leur place et leur heure ; la suite tiree doit tomber juste avant elle
/// (<see cref="StopShift"/>), sinon rien n'est remplace.</item>
/// </list>
/// </summary>
public sealed class LoadedHourTail
{
    /// <summary>Debut de l'heure lue.</summary>
    public DateTime HourStartUtc { get; init; }
    /// <summary>Lignes a venir de l'heure remplacees : elles se suivent dans la playlist, de <see cref="ResumeUtc"/> a <see cref="UntilUtc"/>.</summary>
    public required List<PlaylistEntry> Replaceable { get; init; }
    /// <summary>Lignes a venir gardees telles quelles (de l'heure, et la ligne d'arret quand elle n'en est pas), avec leur raison, dans l'ordre.</summary>
    public required List<(PlaylistEntry Entry, string Reason)> Kept { get; init; }
    /// <summary>Lignes de l'heure deja passees (jouees, sautees) ou a l'antenne.</summary>
    public int Done { get; init; }
    /// <summary>L'heure a commence a l'antenne (une de ses lignes est passee, joue, ou reste devant la suite) : la suite reprend au point de reprise.</summary>
    public bool HourStarted { get; init; }
    /// <summary>Identifiants des lignes remplacees, dans l'ordre.</summary>
    public List<long> RegionIds => Replaceable.Select(e => e.Id).ToList();
    /// <summary>Depart prevu de la premiere ligne remplacee : la suite tiree commence la.</summary>
    public DateTime ResumeUtc { get; init; }
    /// <summary>
    /// Premiere ligne a venir apres la suite, quelle que soit son heure, quand une ligne de l'heure reste a venir apres la suite ou qu'elle est de l'heure,
    /// d'une heure precedente ou ajoutee ; null quand la suite va jusqu'a l'heure suivante.
    /// </summary>
    public PlaylistEntry? StopEntry { get; init; }
    /// <summary>Depart prevu de <see cref="StopEntry"/> : la suite tiree s'arrete la ; null = la fin de l'heure.</summary>
    public DateTime? UntilUtc { get; init; }
    /// <summary>Lignes a venir de l'heure apres l'arret : elles ne changent pas.</summary>
    public int Untouched { get; init; }
    /// <summary>Depart prevu de chaque ligne en attente (fin de ce qui joue, puis temps d'antenne, heures fixes et souples).</summary>
    public required Dictionary<long, DateTime> Starts { get; init; }
    /// <summary>Ce qui passe juste avant la suite, et le dernier titre musical avant elle (separations, flux d'energie).</summary>
    public long? PreviousMediaId { get; init; }
    public long? PreviousMusicMediaId { get; init; }
    /// <summary>Elements diffuses (joues, a l'antenne) et lignes qui restent dans la playlist, avec leur instant : dans l'historique du tirage.</summary>
    public required List<(long MediaItemId, DateTime AtUtc)> Aired { get; init; }
    /// <summary>Ecrans de l'heure entierement dans la suite : recopies a leur creneau.</summary>
    public required HashSet<int> IntegrableScreens { get; init; }
    /// <summary>
    /// Spots et infos remplaces (hors ecrans), par element et rang de cet element parmi les spots et infos du log de l'heure (le meme flash a :00 et
    /// a :30 : rangs 0 et 1), avec leur ligne : la suite doit les replacer, sinon rien n'est remplace.
    /// </summary>
    public required Dictionary<(long MediaId, int Rank), PlaylistEntry> Obligations { get; init; }
    /// <summary>Les autres spots et infos du log de l'heure (diffuses, a l'antenne, sautes, gardes, retires) : jamais tires une seconde fois.</summary>
    public required HashSet<(long MediaId, int Rank)> Elsewhere { get; init; }
    /// <summary>Ligne de log de chaque ligne de playlist de l'heure (par identifiant de playlist).</summary>
    public required Dictionary<long, LogEntryRow> Rows { get; init; }
    /// <summary>Ligne a l'antenne a la lecture (la derniere entree, pendant un enchainement) ; null sans ligne a l'antenne.</summary>
    public long? PlayingId { get; init; }
    /// <summary>Lignes en attente devant la suite a la lecture : rien ne doit s'y glisser avant le remplacement.</summary>
    public required List<long> BeforeIds { get; init; }
    /// <summary>Empreinte de chaque ligne remplacee a la lecture (marqueurs, voix, heure, origine, fichier) : retouchee depuis, elle n'est pas remplacee.</summary>
    public required Dictionary<long, string> Fingerprints { get; init; }
    /// <summary>« Extraits à venir » dont le montage avait commence a la lecture : un montage lance depuis, devant la suite, annoncerait des titres remplaces.</summary>
    public required HashSet<long> MountedHooks { get; init; }
    /// <summary>
    /// Jeton de la lecture, « premiere ligne remplacee-empreinte » : l'empreinte couvre l'heure, la version du log, l'horloge et la sequence de la grille,
    /// la fin de la suite, la ligne d'arret et les lignes gardees par un geste ou une regle apres le debut de la suite ; le seul passage du temps (ligne a
    /// l'antenne, lignes prechargees ou imminentes) ne la change pas. L'apercu le donne, la confirmation le rend (<see cref="MatchesPreview"/>).
    /// </summary>
    public required string Token { get; init; }

    public bool HasReplaceable => Replaceable.Count > 0;

    /// <summary>
    /// La confirmation correspond-elle a l'apercu dont elle rend le jeton <paramref name="previewToken"/> ? Meme empreinte (heure, log, horloge, fin de la
    /// suite, ligne d'arret, lignes gardees par un geste), et une suite relue qui ne commence pas avant la premiere ligne remplacee de l'apercu dans
    /// <paramref name="playlist"/> (seul un glissement vers l'arriere, du au temps qui passe, est accepte).
    /// </summary>
    public bool MatchesPreview(string previewToken, IReadOnlyList<PlaylistEntry> playlist)
    {
        int dash = previewToken.IndexOf('-');
        if (dash <= 0 || !long.TryParse(previewToken.AsSpan(0, dash), out long previewFirst)) return false;
        int mine = Token.IndexOf('-');
        if (!string.Equals(previewToken[(dash + 1)..], Token[(mine + 1)..], StringComparison.Ordinal) || Replaceable.Count == 0) return false;
        int was = -1, from = -1;
        for (int i = 0; i < playlist.Count; i++)
        {
            if (playlist[i].Id == previewFirst) was = i;
            if (playlist[i].Id == Replaceable[0].Id) from = i;
        }
        return was < 0 || from >= was;
    }

    /// <summary>
    /// Une heure fixe se precharge dans son player un peu avant son heure (<c>AutomationOptions.HardPreload</c>, 30 s) et ce player ne se rend a personne :
    /// une heure fixe a moins de <see cref="HardGuard"/> n'est jamais remplacee.
    /// </summary>
    public static readonly TimeSpan HardGuard = TimeSpan.FromSeconds(45);

    /// <summary>Ecart toléré entre le depart de la suite a la lecture et au remplacement, quand une ligne est a l'antenne.</summary>
    public static readonly TimeSpan MaxShift = TimeSpan.FromSeconds(2);

    /// <summary>
    /// Fin de la suite tiree par rapport au depart prevu de la ligne d'arret : au plus <see cref="StopEarly"/> avant (la ligne gardee part un peu plus
    /// tot) et <see cref="StopLate"/> apres (fenetre de fin d'un remplissage) ; au-dela, rien n'est remplace.
    /// </summary>
    public static readonly TimeSpan StopEarly = TimeSpan.FromSeconds(15);
    public static readonly TimeSpan StopLate = TimeSpan.FromMilliseconds(ResumePoint.StopLateMs);

    /// <summary>
    /// Lit la playlist (copie, dans l'ordre) pour l'heure <paramref name="hourStartUtc"/> et ses lignes de log <paramref name="rows"/> : ce qui est passe,
    /// garde, remplace, ou la suite part et ou elle s'arrete. <paramref name="guard"/> : delai sous lequel une ligne qui va partir n'est plus remplacee.
    /// <paramref name="hourVersion"/> et <paramref name="gridStamp"/> (horloge et sequence de la grille) : dans l'empreinte de la lecture.
    /// </summary>
    public static LoadedHourTail Classify(IReadOnlyList<PlaylistEntry> playlist, DateTime hourStartUtc, IReadOnlyList<LogEntryRow> rows, DateTime nowUtc, TimeSpan guard,
        int hourVersion = 0, string? gridStamp = null)
    {
        var rowOf = new Dictionary<long, LogEntryRow>();
        foreach (var r in rows) if (r.PlaylistEntryId is { } pid) rowOf.TryAdd(pid, r);
        var index = new Dictionary<long, int>();
        for (int i = 0; i < playlist.Count; i++) index.TryAdd(playlist[i].Id, i);
        var starts = ProjectStarts(playlist, nowUtc);
        bool Mine(PlaylistEntry e) => e.LogHourUtc == hourStartUtc;
        var reasons = new Dictionary<long, string>();
        // Raisons venues d'un geste ou d'une regle (ajout, deplacement, retouche, voix), independantes du prechargement : elles entrent dans le jeton.
        var gestures = new Dictionary<long, string>();
        void Gesture(long id, string why) { gestures.TryAdd(id, why); reasons.TryAdd(id, why); }

        // 1. Lignes a venir de l'heure : d'abord ce qui n'en vient pas, ce que le log ne connait pas, ce qui est deja dans un player, ce qui part bientot.
        var pending = playlist.Where(e => e.IsPending && Mine(e)).ToList();
        foreach (var e in pending)
        {
            if (e.Origin != EntryOrigin.Log) Gesture(e.Id, LoadedHourRegeneration.KeptManual);
            else if (!rowOf.ContainsKey(e.Id)) Gesture(e.Id, LoadedHourRegeneration.KeptUnknown);
            else if (e.Status != EntryStatus.Queued || AnnouncedTitles(e) > 0) reasons[e.Id] = LoadedHourRegeneration.KeptPreloaded;
            else if (starts.TryGetValue(e.Id, out var at) && at < nowUtc + guard) reasons[e.Id] = LoadedHourRegeneration.KeptImminent;
            else if (e.Timing == EntryTiming.Hard && e.HardStartUtc is { } h && h < nowUtc + HardGuard) reasons[e.Id] = LoadedHourRegeneration.KeptImminent;
        }

        // 2. Deplacees a la main : l'ordre du log est rompu (plus longue suite croissante des positions gardee, le reste a bouge). Une ligne d'une autre
        //    heure glissee au milieu n'a pas besoin d'etre reperee ici : elle arrete la suite (7).
        var logged = pending.Where(e => e.Origin == EntryOrigin.Log && rowOf.ContainsKey(e.Id)).ToList();
        var inOrder = LongestIncreasing(logged.Select(e => rowOf[e.Id].Position).ToList());
        for (int i = 0; i < logged.Count; i++) if (!inOrder.Contains(i)) Gesture(logged[i].Id, LoadedHourRegeneration.KeptMoved);

        // 3. Retouchees : marqueurs changes depuis le log (editeur de mix, voice track pose apres elle), voix posee pendant la ligne, voix enregistree.
        foreach (var e in logged)
        {
            var r = rowOf[e.Id];
            if (e.Overlay is not null) Gesture(e.Id, LoadedHourRegeneration.KeptVoice);
            else if (r.Kind == ItemKind.Voicetrack && r.MediaItemId is not null) Gesture(e.Id, LoadedHourRegeneration.KeptVoice);
            else if (CuesChanged(e, r)) Gesture(e.Id, LoadedHourRegeneration.KeptCues);
        }

        // 4. Voisines d'une voix (voice track a venir ou a l'antenne, du log ou pose a la main) : la voix est calee sur la fin de la precedente et le
        //    debut de la suivante.
        for (int i = 0; i < playlist.Count; i++)
        {
            var v = playlist[i];
            if (v.Kind != ItemKind.Voicetrack || !(v.IsPending || v.Status == EntryStatus.Playing)) continue;
            foreach (int j in new[] { Neighbour(playlist, i, -1), Neighbour(playlist, i, +1) })
                if (j >= 0 && playlist[j].IsPending && Mine(playlist[j])) Gesture(playlist[j].Id, LoadedHourRegeneration.KeptNextToVoice);
        }

        // 4 bis. Titres annonces par des « extraits à venir » dont le moteur a lance le montage (en attente, a l'antenne ou deja passes) : ils passent tels
        //        quels, sinon l'annonce mentirait. Les titres annonces deja passes comptent dans le nombre annonce.
        for (int i = 0; i < playlist.Count; i++)
        {
            int announced = AnnouncedTitles(playlist[i]);
            for (int j = i + 1; j < playlist.Count && announced > 0; j++)
            {
                var x = playlist[j];
                if (x.Kind != ItemKind.Music || x.IsHookPlaceholder || x.Cues.HookInMs is not { } hi || x.Cues.HookOutMs is not { } ho || ho <= hi + 200) continue;
                announced--;
                if (x.IsPending && Mine(x)) reasons.TryAdd(x.Id, LoadedHourRegeneration.KeptAnnounced);
            }
        }

        // 5. Ecrans pub de l'heure : remplacables (et recopies) seulement entierement a venir et sans ligne gardee.
        var screenGroups = rows.Where(r => r.ScreenListId is not null).GroupBy(r => r.ScreenListId!.Value)
            .Select(g => (Id: g.Key, Lines: g.Select(r => r.PlaylistEntryId is { } pid && index.TryGetValue(pid, out int k) ? playlist[k] : null).ToList())).ToList();
        foreach (var (_, lines) in screenGroups)
        {
            bool begun = lines.Any(e => e is null || !e.IsPending || !Mine(e));
            if (!begun && lines.All(e => !reasons.ContainsKey(e!.Id))) continue;
            string why = begun ? LoadedHourRegeneration.KeptScreenStarted : LoadedHourRegeneration.KeptScreenSplit;
            foreach (var e in lines)
                if (e is not null && e.IsPending && Mine(e)) reasons.TryAdd(e.Id, why);
        }

        // 6. La suite : les lignes remplacables qui se suivent a partir de la premiere ; un ecran coupe par l'arret reste entier (et la suite s'arrete avant lui).
        List<PlaylistEntry> region;
        while (true)
        {
            region = Run(playlist, e => e.IsPending && Mine(e) && !reasons.ContainsKey(e.Id));
            var inRegion = region.Select(e => e.Id).ToHashSet();
            bool split = false;
            foreach (var (_, lines) in screenGroups)
            {
                if (!lines.Any(e => e is not null && inRegion.Contains(e.Id)) || lines.All(e => e is not null && inRegion.Contains(e.Id))) continue;
                foreach (var e in lines) if (e is not null && e.IsPending && Mine(e)) split |= reasons.TryAdd(e.Id, LoadedHourRegeneration.KeptScreenSplit);
            }
            if (!split) break;
        }
        var regionIds = region.Select(e => e.Id).ToHashSet();
        int first = region.Count == 0 ? -1 : index[region[0].Id];
        int last = region.Count == 0 ? -1 : index[region[^1].Id];

        // 7. L'arret : des qu'une ligne de l'heure reste a venir apres la suite, la premiere ligne A VENIR qui suit la suite, quelle que soit son heure et
        //    quoi qu'il y ait de deja passe entre les deux (commande executee a son heure, ligne sautee : sans temps d'antenne). Sans ligne de l'heure
        //    apres, une ligne ajoutee ou d'une heure precedente arrete aussi la suite ; une ligne d'une heure suivante la laisse aller a la fin de l'heure.
        var after = last < 0 ? new List<PlaylistEntry>() : playlist.Skip(last + 1).Where(e => e.IsPending && Mine(e)).ToList();
        var nextPending = last < 0 ? null : playlist.Skip(last + 1).FirstOrDefault(e => e.IsPending);
        PlaylistEntry? stop = nextPending is not null && (after.Count > 0 || nextPending.LogHourUtc is not { } nh || nh <= hourStartUtc) ? nextPending : null;
        // Ligne de l'heure qui arrete la suite sans raison a elle : une ligne deja passee la separe de la suite.
        if (stop is not null && Mine(stop)) reasons.TryAdd(stop.Id, LoadedHourRegeneration.KeptAfterPassed);
        foreach (var e in after) reasons.TryAdd(e.Id, LoadedHourRegeneration.KeptAfterStop);

        // Gardees : celles de l'heure, puis la ligne d'arret quand elle n'est pas de l'heure.
        var kept = pending.Where(e => reasons.ContainsKey(e.Id)).Select(e => (e, reasons[e.Id])).ToList();
        if (stop is not null && !Mine(stop))
            kept.Add((stop, stop.Screen is not null ? LoadedHourRegeneration.KeptScreenInserted : stop.Origin switch
            {
                EntryOrigin.Manual => LoadedHourRegeneration.KeptManual,
                EntryOrigin.Filler => LoadedHourRegeneration.KeptFiller,
                _ => LoadedHourRegeneration.KeptOther,
            }));
        kept = kept.OrderBy(k => index[k.Item1.Id]).ToList();

        var done = playlist.Where(e => Mine(e) && (e.IsDone || e.Status == EntryStatus.Playing)).ToList();
        // L'heure a commence a l'antenne (une de ses lignes est passee, joue, ou reste devant la suite) : la suite reprend la ou l'antenne en sera.
        bool started = done.Count > 0 || (first >= 0 && pending.Any(e => index[e.Id] < first));
        // Historique du tirage : ce qui a vraiment ete diffuse ou joue (jamais une ligne sautee), et ce qui reste dans la playlist de l'heure ou ajoute.
        var aired = playlist.Where(e => Mine(e) && e.Status is EntryStatus.Played or EntryStatus.Playing && e.MediaItemId is not null)
            .Select(e => (e.MediaItemId!.Value, e.StartedAtUtc ?? e.ScheduledAtUtc ?? nowUtc)).ToList();
        aired.AddRange(playlist.Where(e => e.IsPending && !regionIds.Contains(e.Id) && e.MediaItemId is not null && (Mine(e) || e.LogHourUtc is null))
            .Select(e => (e.MediaItemId!.Value, starts.GetValueOrDefault(e.Id, nowUtc))));

        PlaylistEntry? before = first > 0 ? playlist.Take(first).LastOrDefault(e => e.MediaItemId is not null && !e.IsCommand) : null;
        PlaylistEntry? beforeMusic = first > 0 ? playlist.Take(first).LastOrDefault(e => e.Kind == ItemKind.Music && e.MediaItemId is not null) : null;

        // Spots et infos (hors ecrans) : par element et rang de l'element dans le log de l'heure. Ceux de la suite sont a replacer ; les autres (deja
        // diffuses, a l'antenne, sautes, gardes, retires de la playlist) ne reviennent jamais. Les creneaux d'horloge ne servent pas : ils changent a
        // chaque enregistrement de l'horloge.
        var obligations = new Dictionary<(long, int), PlaylistEntry>();
        var elsewhere = new HashSet<(long, int)>();
        var ranks = new Dictionary<long, int>();
        foreach (var r in rows.OrderBy(r => r.Position))
        {
            if (r.ScreenListId is not null || r.MediaItemId is not { } m || r.Kind is not (ItemKind.Ad or ItemKind.News)) continue;
            int rank = ranks.GetValueOrDefault(m);
            ranks[m] = rank + 1;
            if (r.PlaylistEntryId is { } pid && regionIds.Contains(pid)) obligations[(m, rank)] = playlist[index[pid]];
            else elsewhere.Add((m, rank));
        }

        long? playing = playlist.LastOrDefault(e => e.Status == EntryStatus.Playing)?.Id;
        var beforeIds = first < 0 ? new List<long>() : playlist.Take(first).Where(e => e.IsPending).Select(e => e.Id).ToList();
        // Empreinte de ce que l'operateur a vu et decide : heure, log, horloge, fin de la suite et ligne d'arret, lignes de l'heure apres le debut de la
        // suite gardees par un geste ou une regle (leur raison « geste », meme une fois prechargees). Pas ce que le temps seul fait bouger (ligne a
        // l'antenne, lignes prechargees ou imminentes devant la suite, montage d'extraits, ecran commence) : a travers un enchainement, la suite a
        // seulement glisse vers l'arriere. Le jeton porte aussi la premiere ligne remplacee de l'apercu : une suite relue qui commence AVANT elle
        // (ligne prechargee rendue par le moteur apres une insertion devant la suite) est refusee (MatchesPreview).
        string hash = Hash($"{hourStartUtc.Ticks}|{hourVersion}|{gridStamp}|{(region.Count == 0 ? null : region[^1].Id)}|{stop?.Id}|"
            + string.Join(",", pending.Where(e => first >= 0 && index[e.Id] > first && gestures.ContainsKey(e.Id)).Select(e => e.Id + ":" + gestures[e.Id])));
        string token = $"{(region.Count == 0 ? 0 : region[0].Id)}-{hash}";

        return new LoadedHourTail
        {
            HourStartUtc = hourStartUtc,
            Replaceable = region,
            Kept = kept,
            Done = done.Count,
            HourStarted = started,
            ResumeUtc = region.Count == 0 ? nowUtc : starts.GetValueOrDefault(region[0].Id, nowUtc),
            StopEntry = stop,
            UntilUtc = stop is null ? null : starts.GetValueOrDefault(stop.Id),
            Untouched = after.Count,
            Starts = starts,
            PreviousMediaId = before?.MediaItemId,
            PreviousMusicMediaId = beforeMusic?.MediaItemId,
            Aired = aired,
            IntegrableScreens = screenGroups.Where(s => s.Lines.All(e => e is not null && regionIds.Contains(e.Id))).Select(s => s.Id).ToHashSet(),
            Obligations = obligations,
            Elsewhere = elsewhere,
            Rows = rowOf,
            PlayingId = playing,
            BeforeIds = beforeIds,
            Fingerprints = region.ToDictionary(e => e.Id, Fingerprint),
            Token = token,
            MountedHooks = playlist.Where(e => AnnouncedTitles(e) > 0).Select(e => e.Id).ToHashSet(),
        };
    }

    /// <summary>
    /// Ecart entre la fin prevue de la suite tiree <paramref name="fresh"/>, une fois mise a la place de la suite dans une copie de
    /// <paramref name="playlist"/>, et le depart prevu de la ligne d'arret a la lecture : negatif, la ligne gardee partira plus tot ; positif, la suite la
    /// deborde. Null sans ligne d'arret (ou si la copie a bouge).
    /// </summary>
    public TimeSpan? StopShift(IReadOnlyList<PlaylistEntry> playlist, IReadOnlyList<PlaylistEntry> fresh, DateTime nowUtc)
    {
        if (StopEntry is null || UntilUtc is not { } until || fresh.Count == 0) return null;
        var copy = playlist.Select(e => e.Clone()).ToList();
        if (Splice(copy, fresh.Select(e => e.Clone()).ToList(), nowUtc) is null) return null;
        var starts = ProjectStarts(copy, nowUtc);
        var lastFresh = fresh[^1];
        return starts.TryGetValue(lastFresh.Id, out var at) ? at + lastFresh.AirLength - until : null;
    }

    /// <summary>
    /// Remplace la suite dans la playlist <paramref name="list"/> (sous son verrou) par les lignes tirees <paramref name="fresh"/>, en une fois. Null, sans
    /// rien toucher, si l'antenne a bouge depuis la lecture : suite deplacee, raccourcie ou allongee, ligne d'arret changee, ligne remplacee partie, prechargee
    /// ou retouchee (empreinte), autre ligne a l'antenne, ligne glissee devant la suite, ou depart de la suite decale de plus de <see cref="MaxShift"/>.
    /// </summary>
    public IReadOnlyList<PlaylistEntry>? Splice(List<PlaylistEntry> list, IReadOnlyList<PlaylistEntry> fresh, DateTime nowUtc)
    {
        if (Replaceable.Count == 0) return null;
        int at = list.FindIndex(e => e.Id == Replaceable[0].Id);
        if (at < 0 || at + Replaceable.Count > list.Count) return null;
        for (int k = 0; k < Replaceable.Count; k++)
        {
            var e = list[at + k];
            if (e.Id != Replaceable[k].Id || e.Status != EntryStatus.Queued || Fingerprint(e) != Fingerprints[e.Id]) return null;
        }
        // L'arret : la meme premiere ligne a venir apres la suite ; sans arret, rien a venir de l'heure apres elle et la suivante est d'une heure suivante.
        var next = list.Skip(at + Replaceable.Count).FirstOrDefault(e => e.IsPending);
        if (StopEntry is not null && next?.Id != StopEntry.Id) return null;
        if (StopEntry is null && next is not null && !(next.LogHourUtc is { } nh && nh > HourStartUtc)) return null;
        if (StopEntry is null && list.Skip(at + Replaceable.Count).Any(e => e.IsPending && e.LogHourUtc == HourStartUtc)) return null;
        if (list.LastOrDefault(e => e.Status == EntryStatus.Playing)?.Id != PlayingId) return null;
        if (!list.Take(at).Where(e => e.IsPending).Select(e => e.Id).SequenceEqual(BeforeIds)) return null;
        if (list.Take(at).Any(e => AnnouncedTitles(e) > 0 && !MountedHooks.Contains(e.Id))) return null; // montage d'extraits lance entre-temps
        if (PlayingId is not null && (ProjectStarts(list, nowUtc).GetValueOrDefault(list[at].Id) - ResumeUtc).Duration() > MaxShift) return null;
        list.RemoveRange(at, Replaceable.Count);
        list.InsertRange(at, fresh);
        return fresh;
    }

    /// <summary>
    /// Depart prevu des lignes en attente : a la fin de ce qui joue (sa reprise ou son depart, plus son temps d'antenne ; maintenant sans ligne a l'antenne),
    /// puis chaque ligne a la suite, une heure fixe a son heure (au plus tot maintenant), une heure souple pas avant son heure. Commandes : 0 ms.
    /// </summary>
    public static Dictionary<long, DateTime> ProjectStarts(IReadOnlyList<PlaylistEntry> list, DateTime nowUtc)
    {
        var cursor = LogLoader.HandoverUtc(list, nowUtc);
        var starts = new Dictionary<long, DateTime>();
        foreach (var e in list)
        {
            if (!e.IsPending) continue;
            var at = AirTime.NextStartAt(cursor, TimeSpan.Zero, e.Timing, e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc);
            if (at < nowUtc) at = nowUtc;
            starts[e.Id] = at;
            cursor = at + e.AirLength;
        }
        return starts;
    }

    /// <summary>
    /// Ce qui, change sur une ligne, en fait une ligne retouchee : marqueurs, fondu, voix posee, baisse, heure imposee, origine, heure de log, fichier ; et, pour
    /// des « extraits à venir », la note que le moteur pose en lancant leur montage.
    /// </summary>
    public static string Fingerprint(PlaylistEntry e)
        => string.Join('|', e.MediaItemId, e.FilePath, e.Cues, e.FadeOutMs, e.Overlay, e.Duck, e.Timing, e.FixedTimeUtc?.Ticks, e.Origin, e.LogHourUtc?.Ticks,
            e.Kind == ItemKind.Hook ? e.Note : null);

    /// <summary>Marqueurs de la ligne de playlist differents de ceux de sa ligne de log : retouches a la main (editeur de mix, voix posee apres elle).</summary>
    public static bool CuesChanged(PlaylistEntry e, LogEntryRow r)
        => e.Cues.CueInMs != r.CueInMs || e.Cues.CueOutMs != r.CueOutMs || e.Cues.SegueMs != r.SegueMs || e.Cues.IntroEndMs != r.IntroEndMs
           || e.Cues.OutroStartMs != r.OutroStartMs || e.FadeOutMs != r.FadeOutMs;

    /// <summary>
    /// Titres annonces par une ligne « extraits à venir » (ADR-0029) dont le moteur a commence le montage (<c>AutomationEngine.PrepareHook</c> : note
    /// « extraits : A · B · C », puis chemin et marqueurs du montage, puis prechargement) ; 0 tant qu'il n'y a pas touche : le montage prendra alors
    /// les titres qui suivront, regeneres ou non.
    /// </summary>
    internal static int AnnouncedTitles(PlaylistEntry e)
    {
        if (e.Kind != ItemKind.Hook || e.Status is EntryStatus.Skipped or EntryStatus.Error) return 0; // saute : rien n'a ete annonce
        if (e.Note is { } note && note.StartsWith(HookNote, StringComparison.Ordinal)) return note[HookNote.Length..].Split(" · ").Length;
        return e.Status != EntryStatus.Queued || !e.IsHookPlaceholder ? e.HookCount : 0;
    }

    /// <summary>Debut de la note posee par le moteur au lancement du montage des extraits (<c>AutomationEngine.PrepareHook</c>).</summary>
    private const string HookNote = "extraits : ";

    /// <summary>Lignes qui se suivent dans la playlist a partir de la premiere qui verifie <paramref name="take"/>, tant qu'elles le verifient.</summary>
    private static List<PlaylistEntry> Run(IReadOnlyList<PlaylistEntry> list, Func<PlaylistEntry, bool> take)
    {
        var run = new List<PlaylistEntry>();
        int i = 0;
        while (i < list.Count && !take(list[i])) i++;
        while (i < list.Count && take(list[i])) run.Add(list[i++]);
        return run;
    }

    /// <summary>Ligne jouable voisine (hors commandes) de la ligne <paramref name="i"/>, dans le sens donne ; -1 sans voisine.</summary>
    private static int Neighbour(IReadOnlyList<PlaylistEntry> list, int i, int step)
    {
        for (int j = i + step; j >= 0 && j < list.Count; j += step)
            if (!list[j].IsCommand) return j;
        return -1;
    }

    private static string Hash(string text) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text)))[..24].ToLowerInvariant();

    /// <summary>Indices d'une plus longue sous-suite strictement croissante (les lignes restees dans l'ordre du log ; les autres ont ete deplacees).</summary>
    internal static HashSet<int> LongestIncreasing(IReadOnlyList<int> values)
    {
        int n = values.Count;
        if (n == 0) return new HashSet<int>();
        var length = new int[n];
        var previous = new int[n];
        int best = 0;
        for (int i = 0; i < n; i++)
        {
            length[i] = 1; previous[i] = -1;
            for (int j = 0; j < i; j++)
                if (values[j] < values[i] && length[j] + 1 > length[i]) { length[i] = length[j] + 1; previous[i] = j; }
            // A egalite, la suite qui finit le plus tard garde les premieres lignes en place : celle qu'on a deplacee est la seule a bouger.
            if (length[i] >= length[best]) best = i;
        }
        var kept = new HashSet<int>();
        for (int k = best; k >= 0; k = previous[k]) kept.Add(k);
        return kept;
    }
}
