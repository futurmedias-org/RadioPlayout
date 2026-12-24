using Radio.Contracts;

namespace Radio.Automation;

public enum PlayoutMode { Auto = 0, Assist = 1, Live = 2 }

public enum EntryTiming { Normal = 0, Hard = 1, Soft = 2 }

public enum EntryStatus { Queued = 0, Loaded = 1, Playing = 2, Played = 3, Skipped = 4, Error = 5 }

/// <summary>
/// Origine d'une ligne de playlist (complement ADR-0011 du 2026-09-27) : decide de son sort quand une heure fixe arrive alors qu'elle
/// est encore en attente devant elle. Log : sautee (reste de l'heure precedente) ; Manual : inseree a la main depuis un poste, elle
/// passe apres l'heure fixe ; Filler : bouche-trou de l'automation, retire s'il n'a pas servi ; Other (actions, secours, anciennes lignes) : sautee.
/// </summary>
public enum EntryOrigin { Other = 0, Log = 1, Manual = 2, Filler = 3 }

/// <summary>
/// Une ligne de playlist (log). Copie figee des champs utiles de l'element : la playlist reste jouable
/// si la base disparait. Les temps sont en millisecondes depuis le debut du fichier.
/// </summary>
public sealed class PlaylistEntry
{
    public long Id { get; init; }
    public long? MediaItemId { get; init; }
    public ItemKind Kind { get; init; } = ItemKind.Music;
    public string Title { get; init; } = "";
    public string Artist { get; init; } = "";
    public string FilePath { get; set; } = "";
    public int DurationMs { get; set; }
    /// <summary>Marqueurs de la ligne (copie des marqueurs effectifs du media, revisables par l'editeur de mix ou le voice tracking).</summary>
    public CuePointsDto Cues { get; set; } = new(0, null, null, null, null, null, null, 0);
    public int? IntroMs => Cues.IntroEndMs is { } i ? Math.Max(0, i - Cues.CueInMs) : null;

    public EntryTiming Timing { get; set; } = EntryTiming.Normal;
    /// <summary>Heure imposee (UTC) pour Hard / Soft.</summary>
    public DateTime? FixedTimeUtc { get; set; }
    public int FadeOutMs { get; set; } = 3000;

    /// <summary>Origine de la ligne (log, insertion a la main, bouche-trou, autre).</summary>
    public EntryOrigin Origin { get; set; }
    /// <summary>Debut (UTC) de l'heure de log principale dont vient la ligne ; null hors log. Sert a inserer l'heure suivante a sa place.</summary>
    public DateTime? LogHourUtc { get; set; }
    /// <summary>
    /// Nom de l'ecran (liste separee) auquel la ligne appartient, « Écran pub H15 » (complement ADR-0011 du 2026-09-30) : le poste groupe ses
    /// lignes sous un en-tete ; null hors ecran. Pose au chargement d'une heure qui integre ses ecrans et par l'action InsertList.
    /// </summary>
    public string? Screen { get; set; }

    /// <summary>
    /// Voix posee PENDANT la ligne (complement ADR-0014 du 2026-10-01) : jouee sur un player de voix du meme bus, a l'echantillon pres,
    /// la ligne baissee dessous ; aucun temps d'antenne (<see cref="AirLength"/> l'ignore). Null = aucune.
    /// </summary>
    public VoiceOverlayDto? Overlay { get; set; }
    /// <summary>Ligne voice track : baisse de ce qui joue sous la voix (fin du precedent, debut du suivant). Null = comportement d'avant.</summary>
    public VoiceDuckDto? Duck { get; set; }

    // Etat (ecrit par l'automation)
    public EntryStatus Status { get; set; } = EntryStatus.Queued;
    public DateTime? ScheduledAtUtc { get; set; }
    public DateTime? StartedAtUtc { get; set; }
    public DateTime? EndedAtUtc { get; set; }
    public string? Note { get; set; }

    /// <summary>
    /// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : instant UTC (horloge audio) ou le cue-in de la ligne a l'antenne
    /// aurait ete entendu, soit son depart reel moins le decalage de reprise ; position a l'instant t = t - AirAnchorUtc. Tenu a jour a
    /// chaque transition (depart, reprise, fin de pause, arret propre), persiste avec la ligne. Null tant que la ligne n'est pas partie.
    /// </summary>
    public DateTime? AirAnchorUtc { get; set; }
    /// <summary>Instant de l'arret propre du moteur pendant que la ligne etait a l'antenne (SIGTERM : redemarrage, mise a jour) ; null sinon.</summary>
    public DateTime? AirStoppedAtUtc { get; set; }

    public int CueInMs => Cues.CueInMs;
    public int CueOutMs => Cues.CueOutMs ?? DurationMs;
    /// <summary>Instant ou le suivant demarre : segue, sinon cue-out (<see cref="AirTime.NextStartMs"/>).</summary>
    public int NextStartMs => AirTime.NextStartMs(Cues, DurationMs);
    /// <summary>Temps d'antenne jusqu'au depart du suivant enchaine, 0 pour une commande (<see cref="AirTime.LineMs"/>, la meme mesure que le generateur).</summary>
    public TimeSpan AirLength => TimeSpan.FromMilliseconds(AirTime.LineMs(Kind, FilePath, Cues, DurationMs));
    public TimeSpan FullLength => TimeSpan.FromMilliseconds(Math.Max(0, CueOutMs - CueInMs));
    public bool IsDone => Status is EntryStatus.Played or EntryStatus.Skipped or EntryStatus.Error;
    public bool IsPending => Status is EntryStatus.Queued or EntryStatus.Loaded;

    /// <summary>Avance a appliquer a l'heure fixe pour que l'ancre (sinon le cue-in) tombe pile dessus.</summary>
    public TimeSpan AnchorOffset => TimeSpan.FromMilliseconds(CueRules.AnchorOffsetMs(Cues));
    /// <summary>Instant de depart effectif d'une heure fixe : FixedTimeUtc moins l'avance d'ancre.</summary>
    public DateTime? HardStartUtc => FixedTimeUtc is { } f ? f - AnchorOffset : null;
    /// <summary>Boucle effective (tapis) : seulement pour les beds, quand LoopIn/LoopOut sont poses et coherents.</summary>
    public bool HasLoop => Kind == ItemKind.Bed && Cues.LoopInMs is { } li && Cues.LoopOutMs is { } lo && lo > li + 100;

    public PlaylistEntry Clone() => (PlaylistEntry)MemberwiseClone();

    // ------------------------------------------------------------------ « extraits à venir » (ADR-0029)

    public const string HookScheme = "hook:";
    /// <summary>Element a rendre : le chemin « hook:N » sera remplace par le montage des hooks des N prochains titres au prechargement.</summary>
    public bool IsHookPlaceholder => FilePath.StartsWith(HookScheme, StringComparison.Ordinal);
    public int HookCount => IsHookPlaceholder && int.TryParse(FilePath.AsSpan(HookScheme.Length), out int n) ? Math.Clamp(n, 1, 10) : 3;

    // ------------------------------------------------------------------ « Commande » et « Flux » (ADR-0030)

    public const string CommandScheme = "command:";
    /// <summary>Ligne « Commande » : texte d'actions derriere « command: », executee quand son tour vient, jamais chargee dans un player.</summary>
    public bool IsCommand => Kind == ItemKind.Command || FilePath.StartsWith(CommandScheme, StringComparison.Ordinal);
    public string CommandText => FilePath.StartsWith(CommandScheme, StringComparison.Ordinal) ? FilePath[CommandScheme.Length..] : FilePath;
    /// <summary>Ligne « Flux » : le chemin est une URL, decodee par FFmpeg ; jamais verifiee comme un fichier.</summary>
    public bool IsStream => Kind == ItemKind.Stream || IsUrlPath(FilePath);

    public static bool IsUrlPath(string? path) => path is not null &&
        (path.StartsWith("http://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("https://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("icecast://", StringComparison.OrdinalIgnoreCase)
         || path.StartsWith("srt://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("rtmp://", StringComparison.OrdinalIgnoreCase) || path.StartsWith("rtsp://", StringComparison.OrdinalIgnoreCase)
         || path.StartsWith("udp://", StringComparison.OrdinalIgnoreCase));

    public static PlaylistEntry CommandEntry(string actions, string? title = null) => new()
    {
        Kind = ItemKind.Command,
        Title = title ?? "Commande",
        Artist = "",
        FilePath = CommandScheme + actions.Trim(),
        DurationMs = 0,
        Cues = new CuePointsDto(0, 0, null, null, 0, null, null, 0),
        FadeOutMs = 0,
    };

    public static PlaylistEntry StreamEntry(string url, string? title = null, int durationMs = 3_600_000) => new()
    {
        Kind = ItemKind.Stream,
        Title = title ?? url,
        Artist = "",
        FilePath = url,
        DurationMs = durationMs,
        Cues = new CuePointsDto(0, durationMs, null, null, durationMs, null, null, 0),
        FadeOutMs = 0,
    };

    public static PlaylistEntry HookPlaceholder(int count = 3, int nominalPerHookMs = 8000, string? title = null)
    {
        count = Math.Clamp(count, 1, 10);
        int ms = count * nominalPerHookMs;
        return new PlaylistEntry
        {
            Kind = ItemKind.Hook,
            Title = title ?? "Extraits à venir",
            Artist = "",
            FilePath = HookScheme + count,
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, ms, null, null, 0),
            FadeOutMs = 0,
        };
    }

    public override string ToString() => $"{Kind} {Artist} - {Title} [{Status}]";
}

/// <summary>
/// Truncation : l'element qui joue a l'heure fixe sera coupe ; Gap : trou avant une heure imposee ; Overflow : l'element ne demarrera pas
/// avant l'heure fixe (saute a l'heure, ou apres elle s'il est insere a la main) ; MissingFile : fichier introuvable.
/// </summary>
public enum ConflictKind { Truncation, Gap, Overflow, MissingFile }

/// <summary>Conflit de programmation remonte explicitement (jamais masque).</summary>
public sealed record BacktimingConflict(ConflictKind Kind, long EntryId, string Message, TimeSpan Amount);

public sealed record BacktimingResult(IReadOnlyList<BacktimingConflict> Conflicts, TimeSpan OffsetFromSchedule, DateTime? EndOfPlaylistUtc);

/// <summary>
/// Playlist en memoire, thread-safe par verrou (jamais touchee par le thread audio).
/// Toute modification incremente Version et leve Changed.
/// </summary>
public sealed class Playlist
{
    private readonly object _gate = new();
    private readonly List<PlaylistEntry> _entries = new();
    private long _nextId = 1;

    public int Version { get; private set; }
    public event Action? Changed;

    public IReadOnlyList<PlaylistEntry> Snapshot()
    {
        lock (_gate) return _entries.Select(e => e.Clone()).ToList();
    }

    /// <summary>Acces sous verrou pour l'automation (lecture + mutation coherentes).</summary>
    public T With<T>(Func<List<PlaylistEntry>, T> action)
    {
        lock (_gate) return action(_entries);
    }

    public void Mutate(Action<List<PlaylistEntry>> action)
    {
        lock (_gate)
        {
            action(_entries);
            Version++;
        }
        Changed?.Invoke();
    }

    public long NewId()
    {
        lock (_gate) return _nextId++;
    }

    public PlaylistEntry Append(PlaylistEntry entry) => Insert(int.MaxValue, entry);

    /// <summary>Ajoute plusieurs elements en fin de playlist en une seule modification (un seul evenement Changed, une seule ecriture).</summary>
    public IReadOnlyList<PlaylistEntry> AppendRange(IEnumerable<PlaylistEntry> entries)
    {
        var added = new List<PlaylistEntry>();
        Mutate(list =>
        {
            foreach (var entry in entries)
            {
                var e = entry.Id == 0 ? WithId(entry) : entry;
                list.Add(e);
                added.Add(e);
            }
        });
        return added;
    }

    public PlaylistEntry Insert(int index, PlaylistEntry entry)
    {
        var e = entry.Id == 0 ? WithId(entry) : entry;
        Mutate(list => list.Insert(Math.Clamp(index, 0, list.Count), e));
        return e;
    }

    /// <summary>
    /// Insere a l'index choisi sous le verrou (complement ADR-0008 du 2026-11-15, gardes de l'insertion) : <paramref name="place"/> voit la
    /// liste telle qu'elle est a cet instant et rend l'index d'insertion, ou null pour ne rien inserer. Aucune autre modification ne
    /// s'intercale entre le choix et l'insertion. Retourne la ligne inseree (identifiant attribue), ou null.
    /// </summary>
    public PlaylistEntry? InsertAt(PlaylistEntry entry, Func<IReadOnlyList<PlaylistEntry>, int?> place)
    {
        PlaylistEntry? inserted = null;
        lock (_gate)
        {
            if (place(_entries) is not { } index) return null;
            inserted = entry.Id == 0 ? WithId(entry) : entry;
            _entries.Insert(Math.Clamp(index, 0, _entries.Count), inserted);
            Version++;
        }
        Changed?.Invoke();
        return inserted;
    }

    /// <summary>Insere juste avant une ligne encore en attente (bouche-trou avant une heure fixe). Null si l'ancre est inconnue ou deja partie.</summary>
    public PlaylistEntry? InsertBefore(long anchorId, PlaylistEntry entry)
    {
        PlaylistEntry? inserted = null;
        lock (_gate)
        {
            int i = _entries.FindIndex(x => x.Id == anchorId);
            if (i < 0 || !_entries[i].IsPending) return null;
            inserted = entry.Id == 0 ? WithId(entry) : entry;
            _entries.Insert(i, inserted);
            Version++;
        }
        Changed?.Invoke();
        return inserted;
    }

    /// <summary>
    /// Insere les lignes d'une heure de log a sa place (complement ADR-0011 du 2026-09-27), en une seule modification : avant la
    /// premiere ligne en attente prevue plus tard (heure de log posterieure, ou heure imposee hors log a partir de la fin de l'heure),
    /// sinon en fin de liste ; jamais avant la zone en attente. Les lignes deja la sans heure prevue (insertions a la main, secours)
    /// restent devant : elles etaient la pour passer avant. Une ligne hors log a heure imposee dans l'heure (evenement insere en
    /// avance) est rangee parmi les lignes de l'heure selon son heure. Idempotent : une heure deja presente (meme LogHourUtc, jouee
    /// ou non) n'est pas reinseree et la liste retournee est vide. Retourne les lignes ajoutees, dans l'ordre du log.
    /// </summary>
    public IReadOnlyList<PlaylistEntry> InsertHour(DateTime hourStartUtc, IReadOnlyList<PlaylistEntry> entries)
    {
        var added = new List<PlaylistEntry>();
        lock (_gate)
        {
            if (entries.Count == 0 || _entries.Any(e => e.LogHourUtc == hourStartUtc)) return added;
            var hourEnd = hourStartUtc.AddHours(1);
            foreach (var entry in entries)
            {
                var e = entry.Id == 0 ? WithId(entry) : entry;
                e.LogHourUtc = hourStartUtc;
                e.Origin = EntryOrigin.Log;
                added.Add(e);
            }
            int first = _entries.FindIndex(e => e.IsPending);
            if (first < 0) first = _entries.Count;
            var intruders = _entries.Skip(first)
                .Where(e => e.IsPending && e.LogHourUtc is null && e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f >= hourStartUtc && f < hourEnd)
                .ToList();
            foreach (var x in intruders) _entries.Remove(x);
            var block = new List<PlaylistEntry>(added);
            foreach (var x in intruders.OrderBy(x => x.FixedTimeUtc))
            {
                int k = block.FindIndex(b => b.LogHourUtc == hourStartUtc && (b.ScheduledAtUtc ?? b.FixedTimeUtc ?? DateTime.MaxValue) > x.FixedTimeUtc);
                block.Insert(k < 0 ? block.Count : k, x);
            }
            int at = -1;
            for (int i = first; i < _entries.Count; i++)
                if (_entries[i].IsPending && IsPlannedAfter(_entries[i], hourStartUtc, hourEnd)) { at = i; break; }
            _entries.InsertRange(at < 0 ? _entries.Count : at, block);
            Version++;
        }
        Changed?.Invoke();
        return added;
    }

    /// <summary>
    /// Met les lignes d'une heure de log en suivant, devant tout ce qui reste a venir, en une seule modification (« Charger une heure » du
    /// poste, complement ADR-0011 du 2026-11-04). Les lignes deja terminees de cette heure (jouees, expirees) peuvent etre la ; si une de ses
    /// lignes est encore a venir, rien n'est insere et la liste retournee est vide. Les lignes donnees terminees (expirees) passent devant.
    /// </summary>
    public IReadOnlyList<PlaylistEntry> InsertHourNext(DateTime hourStartUtc, IReadOnlyList<PlaylistEntry> entries)
    {
        var added = new List<PlaylistEntry>();
        lock (_gate)
        {
            if (entries.Count == 0 || _entries.Any(e => e.LogHourUtc == hourStartUtc && e.IsPending)) return added;
            foreach (var entry in entries)
            {
                var e = entry.Id == 0 ? WithId(entry) : entry;
                e.LogHourUtc = hourStartUtc;
                e.Origin = EntryOrigin.Log;
                added.Add(e);
            }
            int first = _entries.FindIndex(e => e.IsPending);
            _entries.InsertRange(first < 0 ? _entries.Count : first, added);
            Version++;
        }
        Changed?.Invoke();
        return added;
    }

    /// <summary>Ligne prevue apres l'heure donnee : d'une heure de log posterieure, ou hors log a une heure imposee a partir de la fin de l'heure.</summary>
    private static bool IsPlannedAfter(PlaylistEntry e, DateTime hourStartUtc, DateTime hourEndUtc)
        => e.LogHourUtc is { } h ? h > hourStartUtc : e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f >= hourEndUtc;

    private PlaylistEntry WithId(PlaylistEntry entry)
    {
        long id = NewId();
        return new PlaylistEntry
        {
            Id = id,
            MediaItemId = entry.MediaItemId,
            Kind = entry.Kind,
            Title = entry.Title,
            Artist = entry.Artist,
            FilePath = entry.FilePath,
            DurationMs = entry.DurationMs,
            Cues = entry.Cues,
            Timing = entry.Timing,
            FixedTimeUtc = entry.FixedTimeUtc,
            FadeOutMs = entry.FadeOutMs,
            Status = entry.Status,
            Note = entry.Note,
            Origin = entry.Origin,
            LogHourUtc = entry.LogHourUtc,
            Screen = entry.Screen,
            Overlay = entry.Overlay,
            Duck = entry.Duck,
            // Une ligne deja terminee ajoutee telle quelle (historique importe, tests) garde ses horodatages : la retention s'y fie.
            ScheduledAtUtc = entry.ScheduledAtUtc,
            StartedAtUtc = entry.StartedAtUtc,
            EndedAtUtc = entry.EndedAtUtc,
            AirAnchorUtc = entry.AirAnchorUtc,
            AirStoppedAtUtc = entry.AirStoppedAtUtc,
        };
    }

    public bool Remove(long id) => With(list => list.RemoveAll(e => e.Id == id && e.IsPending)) > 0 && Bump();

    public bool Move(long id, int newIndex)
    {
        bool ok = With(list =>
        {
            int i = list.FindIndex(e => e.Id == id);
            if (i < 0 || !list[i].IsPending) return false;
            var e = list[i];
            list.RemoveAt(i);
            int firstPending = list.FindIndex(x => x.IsPending);
            if (firstPending < 0) firstPending = list.Count;
            list.Insert(Math.Clamp(newIndex, firstPending, list.Count), e);
            return true;
        });
        return ok && Bump();
    }

    /// <summary>
    /// Recycle un element deja joue (ou saute, ou en erreur) : une copie en attente est placee en suivant, juste apres l'element en cours.
    /// L'original garde son historique. Retourne la nouvelle ligne, ou null si l'element est introuvable ou encore en attente. Sans garde :
    /// le geste d'un operateur passe par <see cref="RecycledCopyOf"/> puis <c>PlaylistEditRules.ApplyInsert</c> (complement ADR-0008 du 2026-11-15).
    /// </summary>
    public PlaylistEntry? Recycle(long id)
    {
        var copy = RecycledCopyOf(id);
        if (copy is null) return null;
        int firstPending = With(list => list.FindIndex(e => e.IsPending));
        return Insert(firstPending < 0 ? int.MaxValue : firstPending, copy);
    }

    /// <summary>
    /// Copie en attente d'un element deja joue (ou saute, ou en erreur), pas encore inseree : l'operateur l'insere en suivant par les gardes du
    /// direct. Null si l'element est introuvable, encore en attente ou a l'antenne.
    /// </summary>
    public PlaylistEntry? RecycledCopyOf(long id)
    {
        PlaylistEntry? source = With(list => list.FirstOrDefault(e => e.Id == id && !e.IsPending && e.Status != EntryStatus.Playing));
        if (source is null) return null;
        var copy = new PlaylistEntry
        {
            MediaItemId = source.MediaItemId,
            Kind = source.Kind,
            Title = source.Title,
            Artist = source.Artist,
            FilePath = source.FilePath,
            DurationMs = source.DurationMs,
            Cues = source.Cues,
            Timing = EntryTiming.Normal,
            FadeOutMs = source.FadeOutMs,
            Status = EntryStatus.Queued,
            Note = string.IsNullOrEmpty(source.Note) ? "recyclé" : source.Note + " · recyclé",
            Origin = EntryOrigin.Manual, // geste de l'animateur : passe apres l'heure fixe s'il n'a pas eu le temps de partir
            // La voix posee pendant l'element ne suit pas : elle etait propre a cette diffusion (« il est 15 h… »). Le reglage de baisse d'un VT, si.
            Duck = source.Duck,
        };
        return copy;
    }

    /// <summary>Remplace les marqueurs d'une ligne encore a jouer ou en cours (editeur de mix). Faux si la ligne est inconnue ou terminee.</summary>
    public bool UpdateCues(long id, CuePointsDto cues, int? fadeOutMs = null) => With(list =>
    {
        var e = list.FirstOrDefault(x => x.Id == id);
        if (e is null || e.IsDone) return false;
        e.Cues = cues;
        if (fadeOutMs is { } f) e.FadeOutMs = f;
        return true;
    }) && Bump();

    /// <summary>
    /// Pose, remplace ou retire (null) la voix posee pendant une ligne encore a jouer ou en cours. Faux si la ligne est inconnue, terminee,
    /// ou ne peut pas porter de voix (commande, voice track). L'automation re-arme la voix du player qui tient la ligne
    /// (<see cref="AutomationEngine.UpdateOverlay"/>).
    /// </summary>
    public bool SetOverlay(long id, VoiceOverlayDto? overlay) => With(list =>
    {
        var e = list.FirstOrDefault(x => x.Id == id);
        if (e is null || e.IsDone) return false;
        if (overlay is not null && !VoiceOverlayRules.CanHost(e.Kind, e.FilePath)) return false;
        e.Overlay = overlay is null ? null : VoiceOverlayRules.Normalize(overlay);
        return true;
    }) && Bump();

    /// <summary>Place l'element juste apres l'element en cours (play next).</summary>
    public bool MakeNext(long id) => With(list =>
    {
        int i = list.FindIndex(e => e.Id == id);
        if (i < 0 || !list[i].IsPending) return false;
        var e = list[i];
        list.RemoveAt(i);
        int firstPending = list.FindIndex(x => x.IsPending);
        list.Insert(firstPending < 0 ? list.Count : firstPending, e);
        return true;
    }) && Bump();

    /// <summary>Vide la partie a venir : seuls les elements en attente (Queued / Loaded) partent ; l'historique et la ligne a l'antenne restent.</summary>
    public void Clear() => Mutate(list => list.RemoveAll(e => e.IsPending));

    /// <summary>Alias explicite de <see cref="Clear"/> : retire toutes les lignes en attente, retourne le nombre retire.</summary>
    public int ClearPending()
    {
        int n = With(list => list.RemoveAll(e => e.IsPending));
        if (n > 0) Bump();
        return n;
    }

    /// <summary>Retire les lignes en attente qui satisfont le predicat (heure remplacee par « Charger une heure ») ; retourne le nombre retire.</summary>
    public int RemovePending(Func<PlaylistEntry, bool> predicate)
    {
        int n = With(list => list.RemoveAll(e => e.IsPending && predicate(e)));
        if (n > 0) Bump();
        return n;
    }

    /// <summary>
    /// Retire les lignes terminees (jouees, sautees, en erreur) qui satisfont le predicat. Jamais une ligne a l'antenne ni une ligne
    /// en attente : la retention et « Retirer les elements joues » ne touchent qu'a l'historique affiche. Version incrementee seulement
    /// si quelque chose part. Retourne le nombre de lignes retirees.
    /// </summary>
    public int RemovePlayed(Func<PlaylistEntry, bool> predicate)
    {
        int n = With(list => list.RemoveAll(e => e.IsDone && predicate(e)));
        if (n > 0) Bump();
        return n;
    }

    /// <summary>Retire toutes les lignes terminees (bouton « Retirer les elements joues »).</summary>
    public int RemovePlayed() => RemovePlayed(_ => true);

    private bool Bump()
    {
        lock (_gate) Version++;
        Changed?.Invoke();
        return true;
    }
}
