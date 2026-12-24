using System.Globalization;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>Ligne planifiee d'une heure, avant ou apres persistance. Copie figee des champs de l'element.</summary>
public sealed class PlannedEntry
{
    public long? RowId { get; set; }
    public long? MediaItemId { get; init; }
    public ItemKind Kind { get; init; }
    public string Title { get; init; } = "";
    public string Artist { get; init; } = "";
    public string FilePath { get; init; } = "";
    public int DurationMs { get; init; }
    public CuePointsDto Cues { get; init; } = new(0, null, null, null, null, null, null, 0);
    public int FadeOutMs { get; init; } = 3000;
    public int AirLengthMs { get; init; }
    public int? CategoryId { get; init; }
    public EntryTiming Timing { get; set; }
    public DateTime? FixedTimeUtc { get; set; }
    public DateTime ScheduledAtUtc { get; set; }
    public int? ClockSlotId { get; set; }
    public string? SourceLabel { get; set; }
    public string? Note { get; set; }
    public Candidate? Candidate { get; init; }
    /// <summary>Ligne d'un ecran integre par un creneau Ecran (complement ADR-0011 du 2026-09-30) : liste d'origine et nom du groupe ; null sinon.</summary>
    public int? ScreenListId { get; set; }
    public string? ScreenName { get; set; }
    /// <summary>Voix posee pendant la ligne (complement ADR-0014 du 2026-10-01) : aucun temps d'antenne, AirLengthMs l'ignore.</summary>
    public VoiceOverlayDto? Overlay { get; set; }
    /// <summary>Ligne voice track : baisse de ce qui joue sous la voix.</summary>
    public VoiceDuckDto? Duck { get; set; }
    /// <summary>Emplacement voice track (complement ADR-0014 du 2026-11-02) : duree nominale ; null = ligne ordinaire.</summary>
    public int? VoiceSlotMs { get; set; }
    /// <summary>Emplacement rempli : ligne precedente revisee et ses marqueurs d'avant (restaures au vidage ou au reenregistrement).</summary>
    public VoiceSlotRevision? VoiceSlotRevision { get; set; }

    /// <summary>Ligne d'ecran recopiee dans l'heure principale : memes champs figes, sans timing (la premiere recoit celui du creneau).</summary>
    public PlannedEntry CopyForScreen(int listId, string name, int? clockSlotId) => new()
    {
        MediaItemId = MediaItemId,
        Kind = Kind,
        Title = Title,
        Artist = Artist,
        FilePath = FilePath,
        DurationMs = DurationMs,
        Cues = Cues,
        FadeOutMs = FadeOutMs,
        AirLengthMs = AirLengthMs,
        CategoryId = CategoryId,
        Candidate = Candidate,
        Timing = EntryTiming.Normal,
        FixedTimeUtc = null,
        ScheduledAtUtc = ScheduledAtUtc,
        ClockSlotId = clockSlotId,
        SourceLabel = SourceLabel,
        Note = Note,
        ScreenListId = listId,
        ScreenName = name,
        Overlay = Overlay,
        Duck = Duck,
        VoiceSlotMs = VoiceSlotMs,
        VoiceSlotRevision = VoiceSlotRevision,
    };

    public static PlannedEntry From(Candidate c) => new()
    {
        MediaItemId = c.Id,
        Kind = c.Kind,
        Title = c.Title,
        Artist = c.Artist,
        FilePath = c.FilePath,
        DurationMs = c.DurationMs,
        Cues = c.Cues,
        FadeOutMs = c.FadeOutMs,
        AirLengthMs = c.AirLengthMs,
        CategoryId = c.CategoryId,
        Candidate = c,
    };

    /// <summary>Ligne relue de la base : le temps d'antenne est recalcule depuis ses marqueurs (<see cref="AirTime"/>), jamais repris tel quel.</summary>
    public static PlannedEntry From(LogEntryRow r, Candidate? candidate = null)
    {
        var cues = new CuePointsDto(r.CueInMs, r.CueOutMs, r.IntroEndMs, r.OutroStartMs, r.SegueMs, null, r.FadeOutMs, r.GainDb);
        return new()
        {
            RowId = r.Id,
            MediaItemId = r.MediaItemId,
            Kind = r.Kind,
            Title = r.Title,
            Artist = r.Artist,
            FilePath = r.FilePath,
            DurationMs = r.DurationMs,
            Cues = cues,
            FadeOutMs = r.FadeOutMs,
            AirLengthMs = AirTime.LineMs(r.Kind, r.FilePath, cues, r.DurationMs),
            CategoryId = candidate?.CategoryId,
            Timing = (EntryTiming)r.Timing,
            FixedTimeUtc = r.FixedTimeUtc,
            ScheduledAtUtc = r.ScheduledAtUtc,
            ClockSlotId = r.ClockSlotId,
            SourceLabel = r.SourceLabel,
            Note = r.Note,
            Candidate = candidate,
            ScreenListId = r.ScreenListId,
            ScreenName = r.ScreenName,
            Overlay = r.ReadOverlay(),
            Duck = r.ReadDuck(),
            VoiceSlotMs = r.VoiceSlotMs,
            VoiceSlotRevision = VoiceSlotRevision.Read(r),
        };
    }

    /// <summary>Copie a l'identique (calculs a blanc : apercu d'un deplacement d'ecran).</summary>
    public PlannedEntry Clone() => new()
    {
        RowId = RowId,
        MediaItemId = MediaItemId,
        Kind = Kind,
        Title = Title,
        Artist = Artist,
        FilePath = FilePath,
        DurationMs = DurationMs,
        Cues = Cues,
        FadeOutMs = FadeOutMs,
        AirLengthMs = AirLengthMs,
        CategoryId = CategoryId,
        Timing = Timing,
        FixedTimeUtc = FixedTimeUtc,
        ScheduledAtUtc = ScheduledAtUtc,
        ClockSlotId = ClockSlotId,
        SourceLabel = SourceLabel,
        Note = Note,
        Candidate = Candidate,
        ScreenListId = ScreenListId,
        ScreenName = ScreenName,
        Overlay = Overlay,
        Duck = Duck,
        VoiceSlotMs = VoiceSlotMs,
        VoiceSlotRevision = VoiceSlotRevision,
    };

    /// <summary>Copie de la ligne avec d'autres marqueurs (proprietes init-only) ; temps d'antenne recalcule, tout le reste garde.</summary>
    public PlannedEntry WithCues(CuePointsDto cues) => new()
    {
        RowId = RowId,
        MediaItemId = MediaItemId,
        Kind = Kind,
        Title = Title,
        Artist = Artist,
        FilePath = FilePath,
        DurationMs = DurationMs,
        Cues = cues,
        FadeOutMs = cues.FadeOutMs ?? FadeOutMs,
        AirLengthMs = Candidate.AirLength(cues, DurationMs),
        CategoryId = CategoryId,
        Timing = Timing,
        FixedTimeUtc = FixedTimeUtc,
        ScheduledAtUtc = ScheduledAtUtc,
        ClockSlotId = ClockSlotId,
        SourceLabel = SourceLabel,
        Note = Note,
        Candidate = Candidate,
        ScreenListId = ScreenListId,
        ScreenName = ScreenName,
        Overlay = Overlay,
        Duck = Duck,
        VoiceSlotMs = VoiceSlotMs,
        VoiceSlotRevision = VoiceSlotRevision,
    };

    /// <summary>
    /// Emplacement voice track rempli qui quitte l'heure (retire ou remplace par le programmateur, complement ADR-0014 du 2026-11-02) : la ligne
    /// qu'il avait revisee, si elle est encore dans <paramref name="list"/>, retrouve ses marqueurs d'avant la prise.
    /// </summary>
    public static void RestoreRevised(IList<PlannedEntry> list, PlannedEntry slot)
    {
        if (slot.VoiceSlotRevision is not { } rev) return;
        for (int i = 0; i < list.Count; i++)
        {
            if (list[i].RowId != rev.EntryId) continue;
            var p = list[i];
            list[i] = p.WithCues(p.Cues with { SegueMs = rev.SegueMs, FadeOutMs = rev.FadeOutMs ?? p.Cues.FadeOutMs, IntroEndMs = rev.IntroEndMs });
            return;
        }
    }

    /// <summary>« Artiste - Titre », ou le titre seul pour l'habillage sans artiste.</summary>
    public string Name => string.IsNullOrWhiteSpace(Artist) ? Title : $"{Artist} - {Title}";

    public override string ToString() => $"{Artist} - {Title}";
}

/// <summary>
/// Revision d'une ligne par le remplissage d'un emplacement voice track (complement ADR-0014 du 2026-11-02) : la ligne revisee et ses marqueurs
/// d'avant (segue, fondu, fin d'intro), pour les restaurer quand l'emplacement est vide ou reenregistre.
/// </summary>
public sealed record VoiceSlotRevision(long EntryId, int? SegueMs, int? FadeOutMs, int? IntroEndMs)
{
    public static VoiceSlotRevision? Read(LogEntryRow r)
        => r.VoiceSlotPrevEntryId is { } id ? new VoiceSlotRevision(id, r.VoiceSlotPrevSegueMs, r.VoiceSlotPrevFadeOutMs, r.VoiceSlotPrevIntroEndMs) : null;

    public static void Write(LogEntryRow r, VoiceSlotRevision? v)
    {
        r.VoiceSlotPrevEntryId = v?.EntryId;
        r.VoiceSlotPrevSegueMs = v?.SegueMs;
        r.VoiceSlotPrevFadeOutMs = v?.FadeOutMs;
        r.VoiceSlotPrevIntroEndMs = v?.IntroEndMs;
    }
}

/// <summary>
/// Calcul de duree d'une heure : heures projetees, reperes (coupure / trou), duree totale. Partage generation / editeur.
/// Les conflits sont ecrits en heure locale de la station (<c>tz</c>) et en mots d'operateur ; jamais d'UTC.
/// </summary>
public static class HourTiming
{
    public const int HourMs = 3_600_000;

    /// <summary>
    /// Recalcule ScheduledAtUtc de chaque ligne et ajoute les conflits de duree. Retourne (duree planifiee, ecart a la cible).
    /// <paramref name="tz"/> : fuseau de la station pour les heures ecrites dans les messages (UTC si absent : tests seulement).
    /// <paramref name="screens"/> (liste principale, complement ADR-0011 du 2026-09-30) : ecrans inseres dans l'heure par leurs evenements ;
    /// ils prennent leur place entre les lignes comme a l'antenne (<see cref="ScreenPlacement"/>) et comptent dans la duree de l'heure :
    /// la fenetre du top (−5 s / +10 s) s'applique au total, ecrans compris.
    /// <paramref name="startMs"/> : depart de la premiere ligne (suite d'une heure deja a l'antenne, complement ADR-0011 du 2026-11-08) ; 0 = le
    /// debut de l'heure. La duree planifiee reste mesuree depuis le debut de l'heure. <paramref name="measureEnd"/> faux : les lignes s'arretent
    /// avant une ligne gardee a l'antenne (suite bornee) : la fin de l'heure ne se juge pas ici, aucun conflit de duree d'heure.
    /// </summary>
    public static (int PlannedMs, int DeltaMs) Apply(DateTime hourStartUtc, IList<PlannedEntry> entries, TimeSpan tolerance, ICollection<ScheduleConflictDto> conflicts, int targetMs = HourMs, TimeZoneInfo? tz = null,
        IReadOnlyList<ScreenBreak>? screens = null, long startMs = 0, bool measureEnd = true)
    {
        long tol = (long)tolerance.TotalMilliseconds;
        string tolText = $"tolérance {tolerance.TotalSeconds:0} s";
        var pending = ScreenTimeline.Normalize(screens).ToList();
        long screensMs = ScreenTimeline.Total(pending);
        long lineStart = Math.Max(0, startMs), lineMs = 0; // depart et temps d'antenne de la ligne precedente (ou de l'ecran) : le suivant part selon AirTime.NextStartAt
        long mainStart = 0, mainEnd = 0; // depart et fin de la derniere ligne de l'heure, hors ecrans
        long t = 0;
        for (int i = 0; i < entries.Count; i++)
        {
            if (i > 0) PlaceScreens(pending, ref lineStart, ref lineMs, mainStart, mainEnd, atEnd: false);
            var e = entries[i];
            t = lineStart + lineMs;
            if (e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } fixedAt)
            {
                long offset = (long)(fixedAt - hourStartUtc).TotalMilliseconds;
                bool hard = e.Timing == EntryTiming.Hard;
                string kind = hard ? "fixe" : "souple";
                string at = ToLocal(fixedAt, tz).ToString("HH:mm:ss", CultureInfo.InvariantCulture);
                string previous = i > 0 ? entries[i - 1].Name : "Le titre avant le repère";
                if (t > offset + tol)
                {
                    var over = TimeSpan.FromMilliseconds(t - offset);
                    string detail = $"repère {kind} à +{Fmt(TimeSpan.FromMilliseconds(offset))} ({at}) · fin du précédent à +{Fmt(TimeSpan.FromMilliseconds(t))} · débordement {Fmt(over)} · {tolText} · position {i + 1}";
                    conflicts.Add(hard
                        ? new ScheduleConflictDto(ScheduleConflictKind.MarkerOverrun, ConflictSeverity.Warning, hourStartUtc, i,
                            $"{previous} déborde de {Fmt(over)} sur le repère fixe de {at} : il sera coupé en fondu.",
                            "Réduisez le remplissage avant ce repère, ou déplacez le repère dans l'onglet HORLOGES.", detail)
                        : new ScheduleConflictDto(ScheduleConflictKind.MarkerOverrun, ConflictSeverity.Info, hourStartUtc, i,
                            $"{previous} déborde de {Fmt(over)} sur le repère souple de {at} : le repère sera décalé de {Fmt(over)}.",
                            "Rien d'obligatoire : un repère souple attend la fin du titre. Réduisez le remplissage si l'heure doit être tenue.", detail));
                }
                else if (t < offset - tol)
                {
                    var gap = TimeSpan.FromMilliseconds(offset - t);
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.MarkerGap, ConflictSeverity.Error, hourStartUtc, i,
                        $"Rien n'est prévu pendant {Fmt(gap)} avant le repère {kind} de {at} : silence à l'antenne {(hard ? "jusqu'au repère" : "si le repère attend son heure")}.",
                        hard ? "Ajoutez un titre ou un remplissage avant le repère, ou déplacez le repère dans l'onglet HORLOGES."
                             : "Ajoutez un titre ou un remplissage avant le repère, ou retirez l'heure du repère (simple enchaînement).",
                        $"repère {kind} à +{Fmt(TimeSpan.FromMilliseconds(offset))} ({at}) · fin du précédent à +{Fmt(TimeSpan.FromMilliseconds(t))} · trou {Fmt(gap)} · {tolText} · position {i + 1}"));
                }
            }
            long? nextAt = e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f ? (long)(f - hourStartUtc).TotalMilliseconds : null;
            lineStart = AirTime.NextStartAt(lineStart, lineMs, e.Timing, nextAt);
            lineMs = e.AirLengthMs;
            e.ScheduledAtUtc = hourStartUtc.AddMilliseconds(lineStart);
            mainStart = lineStart;
            mainEnd = lineStart + lineMs;
        }
        // Ecrans qui n'ont pas encore trouve leur place : ils passent apres la derniere ligne, avant le top (ils comptent dans l'heure).
        PlaceScreens(pending, ref lineStart, ref lineMs, mainStart, mainEnd, atEnd: true);
        t = lineStart + lineMs;
        long delta = t - targetMs;
        bool hour = targetMs == HourMs; // un ecran pub (liste avec duree cible) se mesure sur sa cible
        bool withScreens = hour && screensMs > 0;
        string target = hour ? "60:00" : Fmt(TimeSpan.FromMilliseconds(targetMs));
        string measured = $"planifié {Fmt(TimeSpan.FromMilliseconds(t))}{(withScreens ? $" dont écrans {Fmt(TimeSpan.FromMilliseconds(screensMs))}" : "")} · cible {target} · écart {(delta >= 0 ? "+" : "−")}{Fmt(TimeSpan.FromMilliseconds(Math.Abs(delta)))} · {tolText}";
        string planned = withScreens ? "L'heure planifiée, écrans compris," : "L'heure planifiée";
        if (measureEnd && delta > tol)
        {
            var over = Fmt(TimeSpan.FromMilliseconds(delta));
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, delta > 180_000 ? ConflictSeverity.Warning : ConflictSeverity.Info, hourStartUtc, entries.Count - 1,
                hour ? $"{planned} dépasse 60:00 de {over} : le dernier titre sera coupé par le repère de l'heure suivante ou la décalera."
                     : $"L'écran planifié dépasse sa durée cible de {target} de {over} : le dernier spot sera coupé ou décalera la suite.",
                hour ? "Retirez un titre ou raccourcissez un remplissage ; sinon l'antenne coupera en fondu au top de l'heure suivante."
                     : "Retirez un spot ou raccourcissez le remplissage de l'écran.", measured));
        }
        else if (measureEnd && delta < -tol)
        {
            var missing = Fmt(TimeSpan.FromMilliseconds(-delta));
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourUnderrun, hour ? ConflictSeverity.Error : ConflictSeverity.Warning, hourStartUtc, entries.Count == 0 ? null : entries.Count - 1,
                hour ? $"Il manque {missing} pour arriver à 60:00{(withScreens ? " (écrans compris)" : "")} : l'heure suivante partira en avance, ou un silence apparaîtra si un repère attend son heure."
                     : $"Il manque {missing} pour arriver à la durée cible de l'écran ({target}) : l'antenne reprendra plus tôt que prévu.",
                hour ? "Ajoutez un titre, ou un remplissage automatique en fin d'horloge."
                     : "Réservez plus de spots pour cet écran, ou ajoutez un remplissage dans son horloge.", measured));
        }
        return ((int)Math.Min(t, int.MaxValue), (int)Math.Clamp(delta, int.MinValue, int.MaxValue));
    }

    /// <summary>
    /// Place les ecrans dus entre la ligne precedente et la suivante, comme l'action InsertList les insere a l'antenne : en position Next
    /// (defaut) l'ecran passe apres la ligne suivante de celle qui joue quand il part, donc ici quand il est parti avant le debut de la
    /// derniere ligne placee ; en position Top apres la ligne qui joue, donc quand il est parti avant sa fin ; a heure fixe, a son heure
    /// (la ligne qui joue est coupee). <paramref name="atEnd"/> : apres la derniere ligne de l'heure, tout ce qui reste passe.
    /// </summary>
    private static void PlaceScreens(List<ScreenBreak> pending, ref long lineStart, ref long lineMs, long mainStart, long mainEnd, bool atEnd)
    {
        for (int k = 0; k < pending.Count;)
        {
            var s = pending[k];
            bool due = atEnd || (s.Placement == ScreenPlacement.AfterNext ? s.OffsetMs < mainStart : s.OffsetMs < mainEnd);
            if (!due) { k++; continue; }
            pending.RemoveAt(k);
            lineStart = s.Placement == ScreenPlacement.AtTime && !atEnd
                ? Math.Max(lineStart, AirTime.NextStartAt(lineStart, lineMs, EntryTiming.Hard, s.OffsetMs))
                : lineStart + lineMs;
            lineMs = s.LengthMs;
        }
    }

    public static string Fmt(TimeSpan ts) => ts.TotalHours >= 1 ? ts.ToString(@"h\:mm\:ss") : ts.ToString(@"m\:ss");

    /// <summary>Heure locale de la station (UTC si aucun fuseau).</summary>
    public static DateTime ToLocal(DateTime utc, TimeZoneInfo? tz)
        => tz is null ? utc : TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz);
}

/// <summary>Passage reserve par une campagne, aplati pour le generateur : un par (campagne, jour, heure, ecran).</summary>
public sealed record CampaignBooking(int CampaignId, string Name, long MediaItemId, int Priority, DateOnly StartDate, DateOnly EndDate, int DayOfWeek, int Hour, int LogListId, int Count);

/// <summary>Tout ce dont le generateur a besoin, charge une fois par generation. Sans base : testable en memoire.</summary>
public sealed class GenerationContext
{
    /// <summary>Reservations des campagnes actives sur la periode (toutes listes ; le generateur filtre par ecran, jour, heure et dates).</summary>
    public IReadOnlyList<CampaignBooking> Campaigns { get; init; } = Array.Empty<CampaignBooking>();
    public required MediaCatalog Catalog { get; init; }
    public required SeparationIndex History { get; init; }
    public required RotationRules Rules { get; init; }
    public IReadOnlyDictionary<int, CategoryRule> CategoryRules { get; init; } = new Dictionary<int, CategoryRule>();
    public IReadOnlyDictionary<int, MusicTemplate> Templates { get; init; } = new Dictionary<int, MusicTemplate>();
    public TimeZoneInfo TimeZone { get; init; } = TimeZoneInfo.Utc;
    public Random Rng { get; init; } = Random.Shared;
    /// <summary>
    /// Heures des ecrans (listes separees) pour les heures generees de la liste principale : ce que les creneaux Ecran recopient (complement
    /// ADR-0011 du 2026-09-30, ecrans dans l'heure). Une cle absente = ecran non genere a cette heure.
    /// </summary>
    public IReadOnlyDictionary<(int ListId, DateTime HourStartUtc), ScreenHour> ScreenHours { get; init; } = new Dictionary<(int, DateTime), ScreenHour>();
    public TimeSpan Tolerance => TimeSpan.FromSeconds(Math.Max(0, Rules.HourToleranceSec));
}

/// <summary>Resultat de la generation d'une heure.</summary>
public sealed class HourPlan
{
    public required DateTime HourStartUtc { get; init; }
    public Clock? Clock { get; init; }
    /// <summary>Sequence musicale de la case de grille utilisee pour cette heure (null : l'horloge portait ses propres sequences).</summary>
    public MusicTemplate? MusicTemplate { get; init; }
    /// <summary>
    /// Les creneaux de l'horloge tels que l'heure les a deroules, dans l'ordre : chaque creneau Condition dont le cas retenu a un contenu y est
    /// l'element fixe ou le titre tire de ce cas (complement ADR-0011 du 2026-11-11) ; les autres creneaux sont ceux de l'horloge, memes instances.
    /// Vide sans horloge. Liste construite une seule fois par heure : la boucle du generateur, la reserve d'un remplissage et « Régénérer la suite »
    /// (ce que l'horloge place a coup sur) lisent la meme.
    /// </summary>
    public IReadOnlyList<ClockSlot> Slots { get; set; } = Array.Empty<ClockSlot>();
    public List<PlannedEntry> Entries { get; } = new();
    public List<ScheduleConflictDto> Conflicts { get; } = new();
    /// <summary>Duree planifiee ; pour la liste principale, ecrans compris.</summary>
    public int PlannedMs { get; set; }
    public int DeltaMs { get; set; }
    /// <summary>Ecrans inseres dans l'heure (liste principale) : leur place est reservee dans le remplissage.</summary>
    public IReadOnlyList<ScreenBreak> Screens { get; set; } = Array.Empty<ScreenBreak>();
    public int ScreensMs => ScreenTimeline.Total(Screens);
    /// <summary>Ecrans integres dans l'heure par ses creneaux Ecran : leurs lignes sont dans <see cref="Entries"/> (ils ne sont plus reserves).</summary>
    public List<IntegratedScreen> Integrated { get; } = new();
    public bool HasErrors => Conflicts.Any(c => c.Severity == ConflictSeverity.Error);
}

/// <summary>Un ecran integre dans une heure principale : liste, code, nom, nombre de lignes recopiees et leur temps d'antenne.</summary>
public sealed record IntegratedScreen(int ListId, string Code, string Name, int Lines, int AirMs);

/// <summary>
/// Reprise d'une heure deja a l'antenne (« Régénérer la suite », complement ADR-0011 du 2026-11-08) : le generateur deroule l'horloge depuis le debut
/// de l'heure, a blanc jusqu'a <see cref="AtMs"/> (les lignes qui partiraient avant sont du passe : ni placees, ni comptees, ni ecrites dans
/// l'historique), puis produit la suite a partir de cet instant, chaque remplissage visant toujours son repere. Ainsi la suite tombe sur les heures
/// fixes et souples de l'horloge actuelle, quelle que soit la duree reelle de ce qui a deja joue.
/// <see cref="MustKeep"/> : lignes jamais laissees au passe (ecrans pub, spots et infos remplaces pas encore diffuses) ; elles ouvrent la suite.
/// <see cref="Counts"/> : lignes de l'heure deja passees, par categorie (plafond MaxPerHour).
/// <see cref="UntilMs"/> : la suite s'arrete la (depart d'une ligne gardee a l'antenne) : un remplissage vise au plus cet instant moins
/// <see cref="StopReserveMs"/>, rien ne part a partir de lui ni ne le deborde de plus de <see cref="StopLateMs"/>, les creneaux qui suivent ne sont
/// pas produits (ils sont deja dans la playlist) et les ecrans a venir par leur evenement ne sont pas retires du temps a remplir (l'arret est une
/// projection de la playlist, qui ne les compte pas encore) ; null = jusqu'a la fin de l'heure.
/// <see cref="AlreadyThere"/> : spots et infos deja diffuses ou gardes ailleurs dans l'heure : jamais places une seconde fois (sans prendre de temps).
/// <see cref="NowMs"/> : l'instant present depuis le debut de l'heure (null = <see cref="AtMs"/>). Sans arret, les ecrans que leur evenement inserera
/// encore (tir a partir de maintenant) sont reserves ; ceux qui tirent avant la reprise (pendant les lignes gardees devant la suite) le sont a la reprise.
/// </summary>
public sealed record ResumePoint(int AtMs, Func<PlannedEntry, bool>? MustKeep = null, IReadOnlyDictionary<int, int>? Counts = null, int? UntilMs = null,
    Func<PlannedEntry, bool>? AlreadyThere = null, int StopReserveMs = 0, int? NowMs = null)
{
    /// <summary>Debordement tolere sur l'arret (fenetre de fin d'un remplissage) : au-dela, la ligne n'est pas placee et la generation s'arrete.</summary>
    public const int StopLateMs = 10_000;
}

/// <summary>
/// Generateur de log : deroule les creneaux d'une horloge (choix, elements fixes, modeles, reperes, remplissage) et
/// produit les lignes de l'heure avec leurs heures projetees et un rapport de conflits explicite. Pur : aucune base,
/// aucune E/S. Deterministe a graine egale. L'element precedent est conserve d'une heure a l'autre (flux d'energie).
/// Chaque conflit est ecrit pour un operateur : une phrase en heure locale, un conseil, le detail technique a part.
/// </summary>
public sealed class LogGenerator
{
    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    private readonly GenerationContext _ctx;
    private readonly RotationSelector _selector;

    public LogGenerator(GenerationContext ctx)
    {
        _ctx = ctx;
        _selector = new RotationSelector(ctx.Catalog, ctx.History, ctx.Rules, ctx.CategoryRules, ctx.Rng);
    }

    /// <summary>Dernier element place, tous types confondus (jamais deux fois le meme de suite). Peut etre initialise depuis l'historique.</summary>
    public Candidate? Previous { get; set; }

    /// <summary>Dernier titre musical place : porte le flux d'energie d'une heure a l'autre, meme a travers l'habillage.</summary>
    public Candidate? PreviousMusic { get; set; }

    private sealed class Build
    {
        public required HourPlan Plan;
        public long T;
        public (EntryTiming Timing, int OffsetMs)? Pending;
        public readonly Dictionary<int, int> Counts = new();
        public int TargetMs = HourTiming.HourMs;
        public int LogListId;
        /// <summary>
        /// Ecrans de l'heure (liste principale) pas encore places : <see cref="T"/> est l'instant de l'heure, ecrans places compris ; chaque
        /// ecran prend sa place entre deux lignes au fil de la generation, avec la regle de la projection (<see cref="HourTiming.Apply"/>).
        /// </summary>
        public readonly List<ScreenBreak> Screens = new();
        /// <summary>Depart et fin de la derniere ligne placee (hors ecrans) : ou tombe l'instant de tir d'un ecran.</summary>
        public long MainStart, MainEnd;
        /// <summary>Temps d'antenne des sources pendant l'heure generee (cache).</summary>
        public readonly Dictionary<PickSource, (int Min, int Max, int Low, int High)?> Lengths = new();
        /// <summary>
        /// Sources d'habillage pendant l'heure generee (cache) : temps d'antenne tries de leurs elements diffusables, tous de l'habillage court
        /// (<see cref="IsImagingItem"/>) ; null = pas une source d'habillage (titres, voix, infos, elements longs, source vide ou mixte).
        /// </summary>
        public readonly Dictionary<PickSource, int[]?> Imaging = new();
        /// <summary>Nombre de titres refuses au tour d'un habillage (<see cref="StandInFilter"/>) : un tirage sait ainsi s'il en a refuse un.</summary>
        public int Refused;
        /// <summary>
        /// Tirage en cours, au tour d'un habillage : aucun habillage ne pouvait etre garde en respectant les regles et en laissant une fin dans la
        /// fenetre ; les autres sources du bloc le remplacent comme avant (<see cref="StandInFilter"/> rend null).
        /// </summary>
        public bool AllowTitles;
        /// <summary>Tirage en cours : tour d'un habillage court (pour ecrire un titre qui prend sa place).</summary>
        public bool ImagingTurn;
        /// <summary>Tirages encore permis au remplissage en cours (plafond MaxItems) pendant le tirage en cours (<see cref="KeepPossible"/>).</summary>
        public int PicksLeft = int.MaxValue;
        /// <summary>
        /// Position du creneau dont l'heure fixe / souple a deja ete donnee a son premier element : un creneau qui produit plusieurs elements
        /// (ecran pub, bloc de sequence, remplissage, ecran recopie) ne donne son heure qu'au premier, les suivants enchainent (-1 = aucun).
        /// </summary>
        public int TimedSlotDone = -1;
        /// <summary>Ecrans (listes) que les creneaux Ecran de l'horloge integreront dans cette heure : heure generee, non vide, pas deja inseree.</summary>
        public readonly Dictionary<int, ScreenHour> Integrable = new();
        /// <summary>Reprise d'une heure deja a l'antenne (<see cref="ResumePoint"/>) ; null pour une heure entiere.</summary>
        public ResumePoint? Resume;
        /// <summary>Reprise : la premiere ligne de la suite est placee, les suivantes passent normalement.</summary>
        public bool Resumed;
        /// <summary>Reprise bornee (<see cref="ResumePoint.UntilMs"/>) : l'arret est atteint, plus rien n'est place.</summary>
        public bool Stopped;
        /// <summary>
        /// Creneaux Condition de l'heure (complement ADR-0011 du 2026-11-11), par creneau deroule : le cas retenu, en mots, pour le detail des
        /// conflits que son contenu ecrit. Null pour une horloge sans condition : rien ne change a son deroule.
        /// </summary>
        public Dictionary<ClockSlot, string>? CaseNotes;
        /// <summary>Creneaux Condition que rien ne permet de derouler (aucun cas, aucun cas qui corresponde, contenu illisible) : phrase, conseil, detail.</summary>
        public Dictionary<ClockSlot, (string Message, string Advice, string Detail)>? BrokenConditions;

        /// <summary>Place les ecrans dus avant la ligne suivante (regle d'InsertList, comme la projection) : <see cref="T"/> avance d'autant.</summary>
        public void PlaceDueScreens()
        {
            if (Plan.Entries.Count == 0) return;
            for (int k = 0; k < Screens.Count;)
            {
                var s = Screens[k];
                bool due = s.Placement == ScreenPlacement.AfterNext ? s.OffsetMs < MainStart : s.OffsetMs < MainEnd;
                if (!due) { k++; continue; }
                Screens.RemoveAt(k);
                T = (s.Placement == ScreenPlacement.AtTime ? Math.Max(Math.Min(T, s.OffsetMs), MainStart) : T) + s.LengthMs;
            }
        }

        /// <summary>
        /// Temps que les ecrans pas encore places occuperont avant la cible d'un remplissage si la prochaine ligne part a <paramref name="start"/> :
        /// fin de l'heure = tous (ils passent avant le top) ; repere ou « jusqu'à » = ceux partis avant cette ligne (ils passent juste apres elle,
        /// donc avant le repere) et ceux a heure fixe avant la cible. Un ecran qui part pendant la derniere ligne du remplissage passe apres le
        /// repere : il n'est pas compte (sinon l'heure attendrait le repere en silence).
        /// </summary>
        public long ScreensBefore(long start, long target, bool endOfHour)
        {
            long sum = 0;
            foreach (var s in Screens)
                if (endOfHour || (s.Placement == ScreenPlacement.AtTime ? s.OffsetMs < target : s.OffsetMs < start)) sum += s.LengthMs;
            return sum;
        }
    }

    /// <summary>
    /// Genere une heure. <paramref name="gridTemplate"/> : sequence musicale affectee par la grille ; les creneaux Template / Fill
    /// qui n'ont pas de sequence propre l'utilisent, bloc par bloc (l'horloge donne la structure, la sequence la couleur).
    /// <paramref name="logListId"/> : liste generee (les creneaux AdBreak prennent les reservations de cet ecran) ;
    /// <paramref name="targetMs"/> : duree cible d'un ecran (remplissage et conflits de duree), null = l'heure entiere.
    /// <paramref name="screens"/> (liste principale, complement ADR-0011 du 2026-09-30) : ecrans que leurs evenements inseront dans
    /// l'heure ; chacun prend sa place entre deux lignes comme l'action InsertList le placera, le remplissage de fin d'heure les reserve tous,
    /// un repere ceux qui passeront avant lui ; la duree de l'heure les compte : 60:00 au total, a −5 s / +10 s.
    /// <paramref name="resume"/> (complement ADR-0011 du 2026-11-08, « Régénérer la suite ») : seule la suite de l'heure a partir de
    /// <see cref="ResumePoint.AtMs"/> est produite, calee sur l'horloge (voir <see cref="ResumePoint"/>) ; les ecrans inseres par evenement avant
    /// ce point sont passes, plus reserves.
    /// </summary>
    public HourPlan GenerateHour(DateTime hourStartUtc, Clock? clock, MusicTemplate? gridTemplate = null, int logListId = 0, int? targetMs = null, IReadOnlyList<ScreenBreak>? screens = null,
        ResumePoint? resume = null)
    {
        int target = targetMs is { } t && t > 0 ? t : HourTiming.HourMs;
        var reserved = logListId == 0 && target == HourTiming.HourMs ? ScreenTimeline.Normalize(screens) : Array.Empty<ScreenBreak>();
        // Reprise : avant un arret, aucun ecran reserve (l'arret, projection de la playlist, ne les compte pas encore). Sinon, ceux que leur evenement
        // inserera encore : tir a partir de maintenant ; un tir avant la reprise (pendant ce qui joue ou est garde devant la suite) prend sa place a la
        // reprise. Les ecrans deja tires (avant maintenant) sont dans la playlist ou passes.
        if (resume is not null)
        {
            int from = Math.Min(resume.NowMs ?? resume.AtMs, resume.AtMs);
            reserved = resume.UntilMs is not null ? Array.Empty<ScreenBreak>()
                : reserved.Where(s => s.OffsetMs >= from)
                    .Select(s => s.OffsetMs < resume.AtMs ? s with { OffsetMs = resume.AtMs, Placement = ScreenPlacement.AfterCurrent } : s).ToList();
        }
        // Ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : un ecran que l'horloge integre par un creneau Ecran a ses lignes dans
        // l'heure ; il n'est plus reserve (son evenement ne l'insere pas une seconde fois). Les autres gardent leur reservation.
        var integrable = new Dictionary<int, ScreenHour>();
        if (logListId == 0 && clock is not null)
            foreach (var s in clock.Slots.Where(s => s.Kind == ClockSlotKind.ListInsert && s.LogListId is > 0))
                if (_ctx.ScreenHours.TryGetValue((s.LogListId!.Value, hourStartUtc), out var sh) && sh.Entries.Count > 0 && sh.State != 1) integrable[sh.ListId] = sh;
        if (integrable.Count > 0) reserved = reserved.Where(s => !integrable.ContainsKey(s.LogListId)).ToList();
        var plan = new HourPlan { HourStartUtc = hourStartUtc, Clock = clock, MusicTemplate = gridTemplate, Screens = reserved };
        if (clock is null)
        {
            var local = Local(hourStartUtc);
            plan.Conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.NoClock, ConflictSeverity.Error, hourStartUtc, null,
                $"La grille n'a pas d'horloge pour {DayHour(local)} : rien ne peut être programmé.",
                logListId == 0 ? "Affectez une horloge à cette case dans l'onglet GRILLE (ou posez une exception de date)."
                               : "Affectez une horloge à cette case dans l'onglet GRILLE, liste de l'écran sélectionnée (ou posez une exception de date).",
                $"{local:ddd dd/MM HH:mm} (heure locale) · liste {logListId}"));
            plan.DeltaMs = -target;
            return plan;
        }
        var b = new Build { Plan = plan, TargetMs = target, LogListId = logListId, Resume = resume };
        b.Screens.AddRange(reserved);
        foreach (var (id, sh) in integrable) b.Integrable[id] = sh;
        // Reprise : ce qui est deja passe de l'heure compte dans le plafond par categorie (MaxPerHour).
        if (resume?.Counts is { } counts) foreach (var (cat, n) in counts) b.Counts[cat] = n;
        var slots = clock.Slots.OrderBy(s => s.Position).ToList();
        // Creneaux Condition (complement ADR-0011 du 2026-11-11) : juges une fois, ici, avant de derouler l'heure. Celui dont le cas a un contenu
        // devient l'element fixe ou le titre tire de ce cas ; tout ce qui suit (cible et reserve d'un remplissage, heures fixes, reprise) lit cette
        // liste. Une horloge sans condition garde sa liste telle quelle : son deroule ne change pas.
        if (slots.Exists(s => s.Kind == ClockSlotKind.Condition)) slots = ResolveConditions(b, slots);
        plan.Slots = slots;
        for (int i = 0; i < slots.Count && !b.Stopped; i++)
        {
            var slot = slots[i];
            int written = plan.Conflicts.Count;
            switch (slot.Kind)
            {
                case ClockSlotKind.Marker:
                    b.Pending = ((EntryTiming)(slot.Timing == 0 ? 1 : slot.Timing), slot.OffsetMs);
                    break;
                case ClockSlotKind.Item:
                    PlaceFixedItem(b, slot);
                    break;
                case ClockSlotKind.Pick:
                    PickAndPlace(b, slot.Source, slot, slot.Label, null);
                    break;
                case ClockSlotKind.Template:
                    if (ResolveTemplate(b, slot, gridTemplate) is { } template)
                        foreach (var ts in BlockSlots(template, slot.Block)) { if (b.Stopped) break; PickAndPlace(b, ts.Source, slot, ts.Label ?? slot.Label, null); }
                    break;
                case ClockSlotKind.Fill:
                    Fill(b, slot, NextTimedOffset(slots, i), ReserveAfter(b, slots, i, gridTemplate), gridTemplate, TimedScreenAfter(b, slots, i));
                    break;
                case ClockSlotKind.AdBreak:
                    PlaceAdBreak(b, slot, logListId);
                    break;
                case ClockSlotKind.AutoHook:
                    PlaceHook(b, slot);
                    break;
                case ClockSlotKind.ListInsert:
                    PlaceScreen(b, slot);
                    break;
                case ClockSlotKind.VoiceTrack:
                    PlaceVoiceSlot(b, slot);
                    break;
                case ClockSlotKind.Condition:
                    // Reste une condition : son cas ne donne rien (aucune ligne, aucune heure posee, rien a dire : comme un ecran pub sans campagne,
                    // le creneau a heure dite reste la cible du remplissage d'avant), ou elle est abimee, et c'est ecrit en erreur, jamais muet.
                    if (b.BrokenConditions is { } broken && broken.TryGetValue(slot, out var why))
                        Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error, why.Message, why.Advice, why.Detail);
                    break;
            }
            // Conflits ecrits par le contenu d'un cas (element indisponible, source vide, regle assouplie…) : le detail dit de quel cas ils viennent.
            if (b.CaseNotes is { } notes && notes.TryGetValue(slot, out var note))
                for (int k = written; k < plan.Conflicts.Count; k++)
                    plan.Conflicts[k] = plan.Conflicts[k] with { Detail = plan.Conflicts[k].Detail is { Length: > 0 } detail ? $"{detail} · {note}" : note };
        }
        (plan.PlannedMs, plan.DeltaMs) = HourTiming.Apply(hourStartUtc, plan.Entries, _ctx.Tolerance, plan.Conflicts, b.TargetMs, _ctx.TimeZone, reserved, resume?.AtMs ?? 0,
            measureEnd: resume?.UntilMs is null);
        return plan;
    }

    /// <summary>
    /// Reprise (complement ADR-0011 du 2026-11-08) : la ligne qui part a <paramref name="start"/> entre-t-elle dans la suite ? Avant le point de reprise,
    /// l'horloge se deroule a blanc : la ligne est du passe, elle n'est pas placee et ne laisse aucune trace (ni historique, ni compteur, ni conflit) ;
    /// celle qui chevauche le point de reprise s'y arrete (la suite part au point de reprise, le remplissage en cours vise toujours sa cible). Une
    /// ligne que l'appelant doit garder (<see cref="ResumePoint.MustKeep"/> : ecran pub ou spot pas encore diffuse) n'est jamais du passe : elle ouvre
    /// la suite, sans son heure fixe (deja passee). Un spot ou une info deja la (<see cref="ResumePoint.AlreadyThere"/>) n'est jamais place une seconde
    /// fois. Reprise bornee (<see cref="ResumePoint.UntilMs"/>) : une ligne qui partirait a l'arret ou apres, ou le deborderait de plus de
    /// <see cref="ResumePoint.StopLateMs"/>, n'est pas placee et la generation s'arrete. Hors reprise, toujours vrai.
    /// </summary>
    private static bool Admit(Build b, PlannedEntry e, ref long start, long airMs)
    {
        if (b.Resume is not { } resume) return true;
        if (b.Stopped) return false;
        if (!b.Resumed)
        {
            if (start < resume.AtMs)
            {
                if (resume.MustKeep?.Invoke(e) != true)
                {
                    b.T = Math.Min(start + airMs, resume.AtMs);
                    return false;
                }
                start = resume.AtMs;
                e.Timing = EntryTiming.Normal;
                e.FixedTimeUtc = null;
            }
            else if (resume.AlreadyThere?.Invoke(e) == true) return false;
            b.Resumed = true;
        }
        else if (resume.AlreadyThere?.Invoke(e) == true) return false; // deja diffuse ou garde ailleurs dans l'heure : jamais deux fois, sans prendre de temps
        // Suite bornee : rien qui parte a l'arret ou apres, rien qui le deborde de plus de StopLateMs ; la generation s'arrete la.
        if (resume.UntilMs is { } until && (start >= until || start + airMs > until + ResumePoint.StopLateMs))
        {
            b.Stopped = true;
            return false;
        }
        return true;
    }

    /// <summary>
    /// Creneaux Condition (complement ADR-0011 du 2026-11-11) : chaque creneau est juge a sa position prevue dans l'horloge, en heure
    /// locale de la station, par la regle du contrat (<see cref="ClockConditions.Resolve"/>, celle que le poste applique aussi) : jamais la duree des
    /// elements, donc jamais le tirage. Le premier cas qui correspond gagne. Rend les creneaux a derouler : celui dont le cas a un contenu y est
    /// remplace par un creneau Element fixe ou Titre tire qui garde son identifiant, sa place, son heure fixe ou souple, et prend le libelle du cas
    /// (a defaut le sien) ; la source est celle du cas, meme instance (le cache des durees d'une source est indexe par reference). Un cas « rien »
    /// laisse le creneau tel quel : il ne placera rien. Une condition qui ne peut pas se derouler (aucun cas en base, aucun cas qui corresponde,
    /// contenu illisible) reste aussi telle quelle : sa raison est gardee et ecrite en erreur a son tour dans l'heure, jamais un cas pris au hasard.
    /// </summary>
    private List<ClockSlot> ResolveConditions(Build b, List<ClockSlot> slots)
    {
        if (b.LogListId != LogListDto.MainId)
        {
            // Horloge d'un ecran : l'heure de l'ecran passe a la minute d'insertion de sa liste, pas a son debut ; le
            // jugement serait faux. Refusee a l'enregistrement (ClockConditions.ListProblem) ; une base qui en contient deja une ne joue rien pour ce
            // creneau et le dit en erreur, jamais un cas juge au debut de l'heure.
            foreach (var slot in slots.Where(s => s.Kind == ClockSlotKind.Condition))
                Broken(b, slot, $"{ClockConditions.MainListOnly} Rien n'a été programmé pour ce créneau.",
                    "Retirez ce créneau de l'horloge de l'écran dans l'onglet HORLOGES et posez la condition dans l'horloge de la liste principale.",
                    $"créneau {slot.Position + 1} · horloge {b.Plan.Clock?.Code} · liste {b.LogListId} · condition hors de la liste principale");
            return slots;
        }
        var dtos = slots.ConvertAll(SchedulingMapping.ToDto);
        var judged = ClockConditions.Resolve(dtos, b.Plan.HourStartUtc, _ctx.TimeZone, b.TargetMs);
        var resolved = new List<ClockSlot>(slots.Count);
        const string Advice = "Rouvrez ce créneau dans l'onglet HORLOGES et enregistrez ses cas (au moins « Sinon »).";
        for (int i = 0; i < slots.Count; i++)
        {
            var slot = slots[i];
            if (judged[i] is not { } verdict) { resolved.Add(slot); continue; }
            string name = RotationSelector.Capitalize(SlotName(slot));
            string where = $"créneau {slot.Position + 1} · horloge {b.Plan.Clock?.Code}";
            string at = $"jugée {verdict.Local.ToString("ddd dd/MM", Fr)} à {verdict.Local.ToString("HH:mm:ss", CultureInfo.InvariantCulture)} (à {ClockConditions.Offset(verdict.OffsetMs)} de l'heure)";
            var cases = slot.Branches.OrderBy(c => c.Position).ToList(); // l'ordre de SchedulingMapping.ToDto : celui des index du jugement
            ClockSlot? effective = null;
            if (cases.Count == 0)
                Broken(b, slot, $"{name} (condition) n'a aucun cas : rien n'a été programmé pour ce créneau.", Advice, $"{where} · condition sans cas");
            else if (verdict.Branch < 0 || verdict.Branch >= cases.Count)
                Broken(b, slot, $"{name} (condition) n'a plus de cas « Sinon » et aucun cas ne correspond {RotationSelector.DayAt(verdict.Local)} : rien n'a été programmé pour ce créneau.",
                    Advice, $"{where} · condition : aucun cas retenu sur {cases.Count}, {at}");
            else
            {
                var chosen = cases[verdict.Branch];
                var dto = dtos[i].Branches![verdict.Branch];
                string caseName = ClockConditions.IsAlways(dto) ? "cas « Sinon »" : $"cas {verdict.Branch + 1} ({ClockConditions.Describe(dto)})";
                string? label = string.IsNullOrWhiteSpace(chosen.Label) ? slot.Label : chosen.Label;
                switch (chosen.Kind)
                {
                    case null:
                        break; // rien : le creneau reste une condition, qui ne place rien
                    case ClockSlotKind.Item:
                        effective = new ClockSlot { Id = slot.Id, ClockId = slot.ClockId, Position = slot.Position, Kind = ClockSlotKind.Item, Label = label, OffsetMs = slot.OffsetMs, Timing = slot.Timing, MediaItemId = chosen.MediaItemId };
                        break;
                    case ClockSlotKind.Pick when !chosen.Source.IsEmpty:
                        effective = new ClockSlot { Id = slot.Id, ClockId = slot.ClockId, Position = slot.Position, Kind = ClockSlotKind.Pick, Label = label, OffsetMs = slot.OffsetMs, Timing = slot.Timing, Source = chosen.Source };
                        break;
                    default:
                        // Titre tire sans source (il tirerait dans toute la mediatheque) ou contenu d'une nature inconnue ici : rien n'est place.
                        Broken(b, slot, $"Le {caseName} du{SlotName(slot)[2..]} (condition) n'a pas de contenu utilisable : rien n'a été programmé pour ce créneau.",
                            "Rouvrez ce créneau dans l'onglet HORLOGES et choisissez le contenu de ce cas (élément fixe, titre tiré dans une catégorie, ou rien).",
                            $"{where} · condition : {caseName}, {at} · contenu {(chosen.Kind == ClockSlotKind.Pick ? "titre tiré sans source" : chosen.Kind.ToString())}");
                        break;
                }
                if (effective is not null) (b.CaseNotes ??= new Dictionary<ClockSlot, string>(ReferenceEqualityComparer.Instance))[effective] = $"condition : {caseName}, {at}";
            }
            resolved.Add(effective ?? slot);
        }
        return resolved;
    }

    private static void Broken(Build b, ClockSlot slot, string message, string advice, string detail)
        => (b.BrokenConditions ??= new Dictionary<ClockSlot, (string, string, string)>(ReferenceEqualityComparer.Instance))[slot] = (message, advice, detail);

    /// <summary>
    /// Prochain repere ou creneau a heure fixe / souple apres le creneau <paramref name="index"/> : la cible d'un remplissage sans « jusqu'à ».
    /// Un creneau vide dans cette heure (ecran pub sans reservation, creneau Ecran sans heure d'ecran) reste une cible (le bloc garde sa
    /// structure) mais son heure ne passe a aucun autre element : jamais de repere orphelin (<see cref="PlaceAdBreak"/>, <see cref="PlaceScreen"/>).
    /// </summary>
    private static int? NextTimedOffset(List<ClockSlot> slots, int index)
    {
        for (int j = index + 1; j < slots.Count; j++)
            if (slots[j].Kind == ClockSlotKind.Marker || slots[j].Timing != 0) return slots[j].OffsetMs;
        return null;
    }

    /// <summary>Creneau Ecran dont l'ecran sera integre dans cette heure (heure d'ecran generee, non vide, pas deja passee a l'antenne).</summary>
    private static bool Integrates(Build b, ClockSlot slot) => slot.Kind == ClockSlotKind.ListInsert && slot.LogListId is { } id && b.Integrable.ContainsKey(id);

    /// <summary>
    /// Heure d'un creneau Ecran a heure fixe / souple qui suit immediatement un remplissage (et sera integre) : le remplissage vise cette heure
    /// meme si sa borne « jusqu'à » est plus tot (horloges importees de mAirList : « Bloc 1 jusqu'à 14:30 » puis l'ecran a 15:00), sinon un
    /// trou resterait avant l'ecran. Null sinon.
    /// </summary>
    private static int? TimedScreenAfter(Build b, List<ClockSlot> slots, int index)
        => index + 1 < slots.Count && slots[index + 1] is { Kind: ClockSlotKind.ListInsert, Timing: not 0 } next && Integrates(b, next) ? next.OffsetMs : null;

    /// <summary>
    /// Heure fixe / souple d'un creneau pour son prochain element : celle du creneau tant que son premier element n'est pas place, sinon le
    /// repere en attente (Marker precedent). Un creneau a plusieurs elements ne donne son heure qu'au premier (les suivants enchainent).
    /// </summary>
    private static (EntryTiming Timing, int OffsetMs)? SlotTiming(Build b, ClockSlot slot)
        => slot.Timing != 0 && b.TimedSlotDone != slot.Position ? ((EntryTiming)slot.Timing, slot.OffsetMs) : b.Pending;

    /// <summary>« le créneau 3 », « le remplissage (créneau 3) », « le créneau « Hit » » : comment on nomme un creneau a l'operateur.</summary>
    private static string SlotName(ClockSlot slot)
    {
        int n = slot.Position + 1;
        if (!string.IsNullOrWhiteSpace(slot.Label)) return $"le créneau « {slot.Label} »";
        return slot.Kind == ClockSlotKind.Fill ? $"le remplissage (créneau {n})" : $"le créneau {n}";
    }

    /// <summary>Sequence d'un creneau : la sienne, sinon celle de la grille ; null (avec conflit ecrit) si aucune n'existe.</summary>
    private MusicTemplate? ResolveTemplate(Build b, ClockSlot slot, MusicTemplate? gridTemplate)
    {
        string name = SlotName(slot);
        if (slot.MusicTemplateId is { } tid)
        {
            if (_ctx.Templates.TryGetValue(tid, out var own)) return own;
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
                $"La séquence musicale n° {tid} attendue par {name} n'existe plus : rien n'a été programmé pour ce créneau.",
                "Choisissez une autre séquence pour ce créneau dans l'onglet HORLOGES, ou recréez-la dans l'onglet SÉQUENCES.",
                $"séquence n° {tid} · créneau {slot.Position + 1} · horloge {b.Plan.Clock?.Code}");
            return null;
        }
        if (gridTemplate is not null) return gridTemplate;
        if (slot.Kind == ClockSlotKind.Fill && !slot.Source.IsEmpty) return null; // remplissage sur sa propre source : pas de sequence requise
        Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
            $"{RotationSelector.Capitalize(name)} attend une séquence musicale mais n'en a aucune : ni dans l'horloge, ni dans la case de grille.",
            "Affectez une séquence à la case de grille (onglet GRILLE) ou au créneau lui-même (onglet HORLOGES).",
            $"créneau {slot.Position + 1} · horloge {b.Plan.Clock?.Code} · case de grille sans séquence");
        return null;
    }

    /// <summary>Creneaux d'un bloc de la sequence ; une sequence sans ce bloc rend tous ses creneaux (sequence a un seul bloc).</summary>
    public static IReadOnlyList<MusicTemplateSlot> BlockSlots(MusicTemplate template, int block)
    {
        var own = template.Slots.Where(s => s.Block == block).OrderBy(s => s.Position).ToList();
        return own.Count > 0 ? own : template.Slots.OrderBy(s => s.Position).ToList();
    }

    /// <summary>
    /// Fenetre de fin d'un remplissage (complement ADR-0011 du 2026-09-29) : la fin du dernier titre (son enchainement, <see cref="AirTime"/>)
    /// tombe entre 5 s avant la cible (moins si la tolerance de la station est plus serree) et 10 s apres, de preference apres : un leger
    /// debordement est coupe en fondu par le repere (ou decale un repere souple), un trou avant une heure fixe appelle un bouche-trou.
    /// </summary>
    public const int FillEarlyMs = 5_000, FillLateMs = 10_000;

    /// <summary>
    /// Tant que le bloc peut encore continuer normalement, le titre qui le finit pile doit etre dans cette part du bassin, la moins recemment diffusee
    /// (complement ADR-0011 du 2026-11-05) : sans cela, les rares titres dont la duree tombe juste reviennent toutes les 4 h, seule la separation les arrete.
    /// </summary>
    public const double FitOldestShare = 0.5;

    /// <summary>Fin d'un remplissage : bord avant de la fenetre (ms) et sources du cycle.</summary>
    private sealed record FillEnd(long EarlyMs, List<(PickSource Source, string? Label)> Sources)
    {
        /// <summary>Temps d'antenne tries des elements diffusables du bloc qui ne sont pas de l'habillage court (cache, <see cref="KeepPossible"/>).</summary>
        public int[]? TitleLengths { get; set; }
    }

    /// <summary>
    /// Remplissage : titres tires en boucle sur les sources (creneau ou bloc de sequence) jusqu'a la cible (« jusqu'à », sinon prochain
    /// repere, sinon fin de l'heure, moins ce que les creneaux fixes suivants occuperont), mesures au temps d'antenne effectif. Loin de
    /// la fin, tirage normal ; pres de la fin, le titre est choisi pour que l'heure finisse dans la fenetre (<see cref="PickToFit"/>).
    /// </summary>
    private void Fill(Build b, ClockSlot slot, int? nextTimedOffset, long reserveMs, MusicTemplate? gridTemplate, int? timedScreenAt = null)
    {
        // Un ecran a heure fixe juste apres le remplissage : le bloc vise l'heure de l'ecran (l'ecran part a 15:00 pile, sans trou devant lui).
        long target = slot.FillUntilMs is { } until ? (timedScreenAt is { } at && at > until ? at : until) : (nextTimedOffset ?? b.TargetMs) - reserveMs;
        // Heure complete, ecrans compris : la fin de l'heure reserve tous les ecrans pas encore places ; un repere, ceux qui passeront avant lui.
        bool endOfHour = slot.FillUntilMs is null && nextTimedOffset is null;
        // Reprise bornee : le remplissage finit au depart de la ligne gardee qui suit (elle et ce qui la suit sont deja dans la playlist), moins le
        // temps des spots et infos de la suite qui doivent encore passer avant elle (second tirage : StopReserveMs).
        if (b.Resume?.UntilMs is { } stop && stop - b.Resume.StopReserveMs < target) { target = stop - b.Resume.StopReserveMs; endOfHour = false; }
        var sources = new List<(PickSource Source, string? Label)>();
        if (slot.MusicTemplateId is not null || (slot.Source.IsEmpty && gridTemplate is not null))
        {
            var template = ResolveTemplate(b, slot, gridTemplate);
            if (template is null) return;
            foreach (var ts in BlockSlots(template, slot.Block)) sources.Add((ts.Source, ts.Label ?? slot.Label));
        }
        if (sources.Count == 0) sources.Add((slot.Source, slot.Label));
        var end = new FillEnd(Math.Min(FillEarlyMs, (long)_ctx.Tolerance.TotalMilliseconds), sources);

        int count = 0, cycle = 0;
        while (!b.Stopped && (slot.MaxItems is not { } max || count < max))
        {
            long start = EffectiveStart(b, slot);
            long remaining = target - start - b.ScreensBefore(start, target, endOfHour);
            if (remaining <= end.EarlyMs) break;
            int picksLeft = slot.MaxItems is { } m ? m - count : int.MaxValue;
            var (o, index) = PickToFit(b, slot, end, cycle, remaining, picksLeft);
            var (src, label) = sources[index];
            if (o is null) break; // au plus 10 s avant la cible et rien ne finit dans la fenetre : un titre de plus deborderait de plusieurs minutes
            if (!o.Success)
            {
                PickFailed(b, o, slot, label, src);
                break;
            }
            int placed = b.Plan.Entries.Count;
            Place(b, o, slot, label);
            // Au tour d'un habillage, un element d'une autre source qui n'en est pas (comportement d'avant, faute d'habillage qui laisse finir le
            // bloc) : c'est ecrit sur sa ligne, comme les autres ajustements.
            if (b.ImagingTurn && !IsImagingItem(o.Item!) && b.Plan.Entries.Count > placed)
            {
                var e = b.Plan.Entries[^1];
                e.Note = string.IsNullOrEmpty(e.Note) ? StandInNote : $"{e.Note} · {StandInNote}";
            }
            count++;
            cycle++;
        }
    }

    /// <summary>Note d'un element qui prend la place de l'habillage du tour (complement ADR-0011 du 2026-11-17).</summary>
    public const string StandInNote = "à la place de l'habillage de la séquence : aucun ne laissait finir le bloc dans sa fenêtre";

    /// <summary>
    /// Un titre du remplissage (et l'indice de sa source). Loin de la fin : tirage normal. Pres de la fin, pour que l'heure finisse dans
    /// la fenetre, regles de rotation respectees d'abord : 1) un element qui finit 0 a 10 s apres la cible (sinon juste avant), de la
    /// source du tour puis des autres sources du bloc (un jingle a la place du dernier titre), pourvu que ce soit son tour de passer
    /// (<see cref="FitOldestShare"/>) ; 2) un titre qui laisse un reste que les sources suivantes du cycle peuvent finir dans la fenetre ;
    /// 2 bis) le titre qui finit pile, meme s'il est passe recemment ; 3) si le moindre titre du tour deborderait de beaucoup, un element plus
    /// court d'une autre source ; 4) a defaut, la meme chose en assouplissant les regles (toujours ecrit), puis le titre dont la fin tombe
    /// au plus pres de +5 s. Null = s'arreter la : il manque au plus 10 s et rien ne finit dans la fenetre (un titre de plus serait coupe
    /// apres quelques secondes ; le bouche-trou couvre ce trou court).
    /// Alternance : au tour d'un habillage court, une autre source ne le remplace que par de l'habillage (<see cref="StandInFilter"/>).
    /// Si un titre a ainsi ete refuse, l'habillage du tour dont la duree laisse un titre finir le bloc dans la fenetre passe, regles respectees
    /// (<see cref="Keep"/>) ; s'il n'y en a pas, le tirage reprend exactement comme avant (<see cref="Build.AllowTitles"/>) : le titre d'une autre
    /// source finit le bloc, et c'est ecrit sur sa ligne.
    /// </summary>
    private (PickOutcome? Outcome, int Source) PickToFit(Build b, ClockSlot slot, FillEnd end, int cycle, long remaining, int picksLeft)
    {
        int index = cycle % end.Sources.Count;
        var src = end.Sources[index].Source;
        b.AllowTitles = b.ImagingTurn = false;
        if (Lengths(b, src) is not { } r) return (Pick(b, src, slot, null, null), index); // source vide : l'echec est ecrit par l'appelant
        b.ImagingTurn = IsImaging(b, src);
        int refused = b.Refused;
        b.PicksLeft = picksLeft;
        // Loin de la fin : quel que soit le titre tire, le reste pourra encore finir dans la fenetre. Tirage normal.
        if (picksLeft > 1 && remaining - r.Max >= ContinuousFrom(b, end, cycle + 1, picksLeft - 1)) return (Pick(b, src, slot, null, null), index);

        if (FinishAny(b, slot, end, index, remaining, strict: true, FitOldestShare) is { } due) return due;
        if (b.Refused != refused)
        {
            // Un titre aurait fini le bloc au tour de l'habillage : l'habillage dont la duree laisse un titre du bloc finir dans la fenetre, regles
            // respectees. Sinon, rien ne permet de garder l'habillage : le tirage reprend comme avant (les tentatives refusees n'ont rien tire).
            if (Keep(b, slot, end, src, remaining) is { Success: true } kept) return (kept, index);
            b.AllowTitles = true;
            if (FinishAny(b, slot, end, index, remaining, strict: true, FitOldestShare) is { } before) return before;
        }
        foreach (bool strict in new[] { true, false })
        {
            if (strict && remaining > FillLateMs && picksLeft > 1)
            {
                var go = Pick(b, src, slot, l => remaining - l > end.EarlyMs && Reachable(b, end, cycle + 1, remaining - l, picksLeft - 1), null, strict: true);
                if (go.Success) return (go, index);
            }
            if (FinishAny(b, slot, end, index, remaining, strict) is { } done) return done;
            if (remaining <= FillLateMs) continue; // il manque au plus 10 s : finir, ou s'arreter
            if (picksLeft > 1 && remaining < r.Min)
            {
                // Le moindre titre de la source du tour deborderait de beaucoup : un element plus court d'une autre source du bloc
                // (jingle, top) rapproche la fin sans la depasser ; le tour suivant la termine.
                foreach (int other in Others(end, index))
                {
                    var alt = end.Sources[other].Source;
                    if (Lengths(b, alt) is not { } ra || ra.Min > remaining - end.EarlyMs) continue;
                    var o = Pick(b, alt, slot, l => l <= remaining - end.EarlyMs, (int)Math.Min(int.MaxValue, remaining), strict, accept: StandInFilter(b, end, index, other, remaining));
                    if (o.Success) return (o, other);
                }
            }
        }
        if (remaining <= FillLateMs) return (null, index);
        return (Pick(b, src, slot, null, (int)Math.Min(int.MaxValue, remaining + FillLateMs / 2), strict: false), index);
    }

    /// <summary>Les autres sources du bloc, dans l'ordre du cycle a partir de la source du tour (chacune une fois).</summary>
    private static IEnumerable<int> Others(FillEnd end, int index)
    {
        var seen = new HashSet<PickSource> { end.Sources[index].Source };
        for (int k = 1; k < end.Sources.Count; k++)
        {
            int other = (index + k) % end.Sources.Count;
            if (seen.Add(end.Sources[other].Source)) yield return other;
        }
    }

    /// <summary>
    /// Habillage court : jingle, top (Id) ou sweeper d'au plus <see cref="ImagingMaxMs"/>. Une voix, une info, un flux, un tapis
    /// ou un element de plusieurs minutes n'en est pas : la sequence ne le place pas « entre deux titres » comme une transition, et le garder a la
    /// place d'un titre deplacerait la fin du bloc de plusieurs minutes. Une minute couvre les promos et sweepers longs sans prendre les chroniques.
    /// </summary>
    public const int ImagingMaxMs = 60_000;

    public static bool IsImagingItem(Candidate c) => c.Kind is ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper && c.AirLengthMs <= ImagingMaxMs;

    /// <summary>
    /// Alternance de la sequence (complement ADR-0011 du 2026-11-17) : ce que la source <paramref name="other"/> peut fournir a la
    /// place de la source du tour pour ajuster la fin. Null = tout, comme avant : tour d'un titre (un autre titre ou un jingle ne colle jamais deux
    /// titres), source du tour qui n'est pas de l'habillage court, ou habillage qui ne laisserait aucune fin possible dans la fenetre
    /// (<see cref="KeepPossible"/> : on revient alors au comportement d'avant plutot que de deborder). Sinon, seulement son habillage court
    /// (<see cref="IsImagingItem"/>) : un titre a la place du jingle suivrait le titre d'avant et precederait celui du tour suivant. Une source
    /// mixte peut ainsi encore fournir un jingle. Une sequence sans habillage ne rencontre jamais de tour d'habillage : son tirage ne change pas.
    /// </summary>
    private Func<Candidate, bool>? StandInFilter(Build b, FillEnd end, int index, int other, long remaining)
    {
        if (b.AllowTitles || other == index || !IsImaging(b, end.Sources[index].Source) || IsImaging(b, end.Sources[other].Source)) return null;
        return KeepPossible(b, end, index, remaining) ? IsImagingItem : null;
    }

    private bool IsImaging(Build b, PickSource src) => ImagingLengths(b, src) is not null;

    /// <summary>Temps d'antenne tries d'une source d'habillage court pendant l'heure generee ; null si ce n'en est pas une (calcule une fois par heure).</summary>
    private int[]? ImagingLengths(Build b, PickSource src)
    {
        if (b.Imaging.TryGetValue(src, out var cached)) return cached;
        var local = Local(b.Plan.HourStartUtc);
        var lengths = new List<int>();
        bool imaging = true;
        foreach (var c in _ctx.Catalog.Matching(src))
        {
            if (c.IsMissing || !c.IsAvailableAt(local) || c.AirLengthMs <= 0) continue;
            if (!IsImagingItem(c)) { imaging = false; break; }
            lengths.Add(c.AirLengthMs);
        }
        int[]? result = imaging && lengths.Count > 0 ? lengths.Distinct().OrderBy(l => l).ToArray() : null;
        return b.Imaging[src] = result;
    }

    /// <summary>
    /// Garder l'habillage du tour laisse-t-il une fin possible dans la fenetre ? Vrai si un de ses elements finit le bloc seul, ou si, apres lui,
    /// un element du bloc qui n'est pas de l'habillage court (le tour de titre suivant peut prendre n'importe quelle source du bloc) finit dans la
    /// fenetre. Mesure sur les durees ; les regles de rotation se jugent au tirage (<see cref="Keep"/>, sinon <see cref="Build.AllowTitles"/>).
    /// </summary>
    private bool KeepPossible(Build b, FillEnd end, int index, long remaining)
    {
        var own = ImagingLengths(b, end.Sources[index].Source)!;
        var titles = end.TitleLengths ??= TitleLengthsOf(b, end);
        foreach (int l in own)
        {
            if (l >= remaining - end.EarlyMs && l <= remaining + FillLateMs) return true;
            if (b.PicksLeft > 1 && AnyIn(titles, remaining - l - end.EarlyMs, remaining - l + FillLateMs)) return true;
        }
        return false;
    }

    /// <summary>L'habillage du tour dont la duree laisse un element du bloc (autre que de l'habillage court) finir dans la fenetre juste apres lui.</summary>
    private PickOutcome Keep(Build b, ClockSlot slot, FillEnd end, PickSource src, long remaining)
    {
        var titles = end.TitleLengths ??= TitleLengthsOf(b, end);
        return Pick(b, src, slot, l => AnyIn(titles, remaining - l - end.EarlyMs, remaining - l + FillLateMs), null, strict: true);
    }

    /// <summary>Un temps d'antenne de la liste triee tombe-t-il entre <paramref name="lo"/> et <paramref name="hi"/> ?</summary>
    private static bool AnyIn(int[] sorted, long lo, long hi)
    {
        int k = Array.BinarySearch(sorted, (int)Math.Clamp(lo, int.MinValue, int.MaxValue));
        if (k < 0) k = ~k;
        return k < sorted.Length && sorted[k] <= hi;
    }

    private int[] TitleLengthsOf(Build b, FillEnd end)
    {
        var local = Local(b.Plan.HourStartUtc);
        var seen = new HashSet<PickSource>(end.Sources.Select(s => s.Source));
        return seen.SelectMany(s => _ctx.Catalog.Matching(s)).Where(c => !c.IsMissing && c.IsAvailableAt(local) && c.AirLengthMs > 0 && !IsImagingItem(c))
            .Select(c => c.AirLengthMs).Distinct().OrderBy(l => l).ToArray();
    }

    /// <summary>
    /// Un element qui finit dans la fenetre : de la source du tour, sinon d'une autre source du bloc, dans ce qu'elle peut fournir sans casser
    /// l'alternance (<see cref="StandInFilter"/>) ; null s'il n'y en a pas. Un titre qui aurait fini mais a ete refuse est compte (<see cref="Build.Refused"/>).
    /// </summary>
    private (PickOutcome, int)? FinishAny(Build b, ClockSlot slot, FillEnd end, int index, long remaining, bool strict, double? oldestShare = null)
    {
        foreach (int i in Others(end, index).Prepend(index))
        {
            if (Lengths(b, end.Sources[i].Source) is not { } r || r.Max < remaining - end.EarlyMs || r.Min > remaining + FillLateMs) continue;
            var accept = StandInFilter(b, end, index, i, remaining);
            var o = Finish(b, slot, end.Sources[i].Source, remaining, end.EarlyMs, strict, oldestShare, accept);
            if (o.Success) return (o, i);
            if (accept is not null && WouldFinish(b, end.Sources[i].Source, remaining, end.EarlyMs)) b.Refused++;
        }
        return null;
    }

    /// <summary>Un element de la source qui n'est pas de l'habillage court finirait-il dans la fenetre (durees seules) ?</summary>
    private bool WouldFinish(Build b, PickSource src, long remaining, long earlyMs)
    {
        var local = Local(b.Plan.HourStartUtc);
        return _ctx.Catalog.Matching(src).Any(c => !c.IsMissing && c.IsAvailableAt(local) && !IsImagingItem(c) && c.AirLengthMs >= remaining - earlyMs && c.AirLengthMs <= remaining + FillLateMs);
    }

    /// <summary>Un element de la source qui finit dans la fenetre, de preference 0 a 10 s apres la cible.</summary>
    private PickOutcome Finish(Build b, ClockSlot slot, PickSource src, long remaining, long earlyMs, bool strict, double? oldestShare, Func<Candidate, bool>? accept = null)
    {
        var late = Pick(b, src, slot, l => l >= remaining && l <= remaining + FillLateMs, null, strict, oldestShare, accept);
        return late.Success || earlyMs <= 0 ? late : Pick(b, src, slot, l => l >= remaining - earlyMs && l < remaining, null, strict, oldestShare, accept);
    }

    /// <summary>
    /// Vrai si les sources suivantes du cycle (a partir de <paramref name="position"/>, au plus <paramref name="picks"/> titres) peuvent
    /// couvrir <paramref name="rest"/> en finissant dans la fenetre. Estimation prudente par les temps d'antenne usuels de chaque source
    /// (1er et 9e deciles) : une somme de n titres couvre tout l'intervalle entre ses bornes.
    /// </summary>
    private bool Reachable(Build b, FillEnd end, int position, long rest, int picks)
    {
        long lo = 0, hi = 0;
        int n = Math.Min(picks, 12);
        for (int k = 0; k < n; k++)
        {
            if (Lengths(b, end.Sources[(position + k) % end.Sources.Count].Source) is not { } r) return false;
            lo += r.Low; hi += r.High;
            if (rest >= lo - FillLateMs && rest <= hi + end.EarlyMs) return true;
            if (rest < lo - FillLateMs) return false;
        }
        return picks > 12; // loin de la fin : la couverture est continue
    }

    /// <summary>
    /// Reste a partir duquel tout est atteignable par les sources suivantes du cycle (les intervalles de <see cref="Reachable"/> se
    /// recouvrent de proche en proche) ; <see cref="long.MaxValue"/> si ce n'est jamais le cas en 12 titres (sources vides, plafond).
    /// </summary>
    private long ContinuousFrom(Build b, FillEnd end, int position, int picks)
    {
        const int Horizon = 12;
        int n = Math.Min(picks, Horizon);
        var lo = new long[n];
        var hi = new long[n];
        long l = 0, h = 0;
        for (int k = 0; k < n; k++)
        {
            if (Lengths(b, end.Sources[(position + k) % end.Sources.Count].Source) is not { } r) return long.MaxValue;
            l += r.Low; h += r.High;
            lo[k] = l - FillLateMs; hi[k] = h + end.EarlyMs;
        }
        // Premier rang a partir duquel chaque intervalle touche le suivant. Avec un plafond de titres (MaxItems), la couverture s'arrete
        // au dernier intervalle : jamais continue, chaque tirage se choisit.
        int from = n - 1;
        while (from > 0 && lo[from] <= hi[from - 1]) from--;
        return picks > Horizon ? lo[from] : long.MaxValue;
    }

    /// <summary>
    /// Temps d'antenne des elements diffusables d'une source pendant l'heure generee : minimum, maximum, 1er et 9e deciles (null = aucun).
    /// Calcule une fois par source et par heure (les masques de diffusion sont a l'heure).
    /// </summary>
    private (int Min, int Max, int Low, int High)? Lengths(Build b, PickSource src)
    {
        if (b.Lengths.TryGetValue(src, out var cached)) return cached;
        var local = Local(b.Plan.HourStartUtc);
        var lengths = _ctx.Catalog.Matching(src).Where(c => !c.IsMissing && c.IsAvailableAt(local) && c.AirLengthMs > 0).Select(c => c.AirLengthMs).OrderBy(l => l).ToList();
        (int, int, int, int)? range = lengths.Count == 0 ? null
            : (lengths[0], lengths[^1], lengths[(int)((lengths.Count - 1) * 0.10)], lengths[(int)Math.Ceiling((lengths.Count - 1) * 0.90)]);
        b.Lengths[src] = range;
        return range;
    }

    /// <summary>
    /// Temps que les creneaux suivant un remplissage occuperont avant le prochain repere (ou la fin de l'heure) : elements fixes (leur
    /// temps d'antenne), extraits a venir (duree nominale), tirages et blocs de sequence (temps d'antenne median de leur source). Le
    /// remplissage s'arrete d'autant plus tot pour que l'heure, eux compris, finisse dans la fenetre.
    /// </summary>
    private long ReserveAfter(Build b, List<ClockSlot> slots, int index, MusicTemplate? gridTemplate)
    {
        long reserve = 0;
        for (int j = index + 1; j < slots.Count; j++)
        {
            var s = slots[j];
            if (s.Kind is ClockSlotKind.Marker or ClockSlotKind.Fill || s.Timing != 0) break;
            switch (s.Kind)
            {
                case ClockSlotKind.ListInsert when s.LogListId is { } lid && b.Integrable.TryGetValue(lid, out var screen):
                    reserve += screen.AirMs; // ecran recopie apres le remplissage : ses lignes comptent dans l'heure
                    break;
                case ClockSlotKind.Item when s.MediaItemId is { } id && _ctx.Catalog.ById(id) is { IsMissing: false } c:
                    reserve += c.AirLengthMs;
                    break;
                case ClockSlotKind.AutoHook:
                    reserve += Math.Clamp(s.MaxItems ?? 3, 1, 10) * HookNominalMs;
                    break;
                case ClockSlotKind.VoiceTrack when b.LogListId == LogListDto.MainId:
                    reserve += VoiceSlotRules.Nominal(s.DurationMs); // voix a enregistrer : sa duree nominale compte dans l'heure
                    break;
                case ClockSlotKind.Pick:
                    reserve += Median(b, s.Source);
                    break;
                case ClockSlotKind.Template:
                    var template = s.MusicTemplateId is { } tid ? _ctx.Templates.GetValueOrDefault(tid) : gridTemplate;
                    if (template is not null) foreach (var ts in BlockSlots(template, s.Block)) reserve += Median(b, ts.Source);
                    break;
            }
        }
        return reserve;
    }

    private int Median(Build b, PickSource src)
    {
        var local = Local(b.Plan.HourStartUtc);
        var lengths = _ctx.Catalog.Matching(src).Where(c => !c.IsMissing && c.IsAvailableAt(local)).Select(c => c.AirLengthMs).OrderBy(l => l).ToList();
        return lengths.Count == 0 ? 0 : lengths[lengths.Count / 2];
    }

    /// <summary>
    /// Écran pub : les spots reserves par les campagnes pour cet ecran, ce jour et cette heure locale, par priorite decroissante
    /// (puis nom), chacun autant de fois que reserve ; MaxItems plafonne l'ecran et le surplus est ecrit dans le rapport, jamais perdu en silence.
    /// </summary>
    /// <summary>Passages reserves pour cet ecran (liste), ce jour et cette heure locale, periode respectee, par priorite decroissante puis nom.</summary>
    private List<CampaignBooking> Bookings(Build b, int logListId)
    {
        var local = Local(b.Plan.HourStartUtc);
        var date = DateOnly.FromDateTime(local);
        return _ctx.Campaigns
            .Where(k => k.LogListId == logListId && k.DayOfWeek == (int)local.DayOfWeek && k.Hour == local.Hour && date >= k.StartDate && date <= k.EndDate)
            .OrderByDescending(k => k.Priority).ThenBy(k => k.Name, StringComparer.OrdinalIgnoreCase).ThenBy(k => k.CampaignId)
            .ToList();
    }

    private void PlaceAdBreak(Build b, ClockSlot slot, int logListId)
    {
        var local = Local(b.Plan.HourStartUtc);
        var bookings = Bookings(b, logListId);
        string what = slot.Label ?? "écran pub";
        if (bookings.Count == 0)
        {
            // Rien a placer : l'heure fixe ou souple du creneau ne passe a aucun autre element (jamais de repere orphelin qui couperait le
            // titre en cours au milieu de l'heure) ; le remplissage d'avant la garde seulement comme cible, le suivant enchaine.
            Conflict(b, ScheduleConflictKind.EmptySource, ConflictSeverity.Info,
                $"L'écran « {what} » n'a aucune campagne réservée {DayHour(local)} : il reste vide.",
                logListId == 0 && slot.Timing != 0
                    ? "Rien à faire si c'est voulu. Pour placer ici un écran pub séparé (ECRAN15, ECRAN45…), utilisez un créneau « Écran (liste séparée) » dans l'onglet HORLOGES."
                    : ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.EmptySource, ConflictSeverity.Info),
                $"liste {logListId} · {local:ddd dd/MM HH:mm} (heure locale) · réservations 0{(slot.Timing != 0 ? $" · heure {(slot.Timing == 1 ? "fixe" : "souple")} {HourTiming.Fmt(TimeSpan.FromMilliseconds(slot.OffsetMs))} non posée" : "")}");
            return;
        }
        int placed = 0, max = slot.MaxItems ?? int.MaxValue;
        var skipped = new List<string>();
        foreach (var k in bookings)
        {
            for (int n = 0; n < k.Count; n++)
            {
                if (b.Stopped) return; // reprise bornee : l'ecran tombe apres l'arret, il est deja dans la playlist
                if (placed >= max) { skipped.Add(k.Name); break; }
                var c = _ctx.Catalog.ById(k.MediaItemId);
                if (c is null)
                {
                    Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
                        $"Le spot de la campagne « {k.Name} » (élément n° {k.MediaItemId}) est introuvable, désactivé ou en doublon : il n'a pas été placé dans l'écran « {what} ».",
                        "Rattachez un spot valide à la campagne dans l'onglet CAMPAGNES, ou réactivez l'élément dans la médiathèque.",
                        $"campagne n° {k.CampaignId} · élément n° {k.MediaItemId} · liste {logListId}");
                    break;
                }
                if (c.IsMissing)
                {
                    Conflict(b, ScheduleConflictKind.MissingFile, ConflictSeverity.Error,
                        $"Le spot de la campagne « {k.Name} » ({c.Title}) est programmé mais son fichier est introuvable sur le serveur : il n'a pas été placé dans l'écran « {what} ».",
                        "Rescannez la médiathèque, ou rattachez un autre spot à la campagne dans l'onglet CAMPAGNES.",
                        $"campagne n° {k.CampaignId} · élément n° {c.Id} · fichier {c.FilePath}");
                    break;
                }
                Place(b, new PickOutcome(c, 0, null, null, 1), slot, $"PUB · {k.Name}");
                placed++;
            }
        }
        if (skipped.Count > 0)
        {
            var names = skipped.Distinct().ToList();
            Conflict(b, ScheduleConflictKind.ScreenFull, ConflictSeverity.Warning,
                $"L'écran « {what} » est plein ({max} spot{(max > 1 ? "s" : "")} au maximum) : {(names.Count == 1 ? "la réservation de " : "les réservations de ")}{RotationSelector.JoinFr(names)} {(names.Count == 1 ? "n'a pas été placée" : "n'ont pas été placées")}.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ScreenFull, ConflictSeverity.Warning),
                $"plafond {max} · réservations {bookings.Sum(k => k.Count)} · placés {placed} · liste {logListId}");
        }
    }

    /// <summary>
    /// Creneau « Écran (liste séparée) » (complement ADR-0011 du 2026-09-30, ecrans dans l'heure) : les lignes de l'heure de l'ecran, generee
    /// juste avant, sont recopiees ici, groupees sous le nom de la liste. La premiere prend l'heure du creneau (heure fixe : l'ecran part a son
    /// heure, ce qui joue est coupe ; sinon elle suit la ligne precedente, comme le conteneur de mAirList apres le bloc musical), les autres
    /// enchainent. Ecran non genere ou vide : rien n'est recopie, c'est ecrit, et aucune heure n'est posee (jamais de repere orphelin).
    /// </summary>
    private void PlaceScreen(Build b, ClockSlot slot)
    {
        int n = slot.Position + 1;
        var local = Local(b.Plan.HourStartUtc);
        if (slot.LogListId is not { } listId || listId <= 0)
        {
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
                $"Le créneau Écran {n} de l'horloge n'a pas de liste : rien n'a été intégré.",
                "Choisissez la liste de l'écran (ECRAN15, ECRAN45…) pour ce créneau dans l'onglet HORLOGES.",
                $"créneau {n} · horloge {b.Plan.Clock?.Code} · liste absente");
            return;
        }
        if (b.LogListId != 0)
        {
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
                $"Le créneau Écran {n} n'a de sens que dans une horloge de la liste principale : il a été ignoré.",
                "Retirez ce créneau de l'horloge de l'écran (onglet HORLOGES).",
                $"créneau {n} · horloge {b.Plan.Clock?.Code} · liste générée {b.LogListId}");
            return;
        }
        if (!b.Integrable.TryGetValue(listId, out var screen))
        {
            _ctx.ScreenHours.TryGetValue((listId, b.Plan.HourStartUtc), out var known);
            if (known is { State: 1 }) return; // deja insere a l'antenne par son evenement (heure passee) : rien a recopier, rien a dire
            string name = known?.Name ?? slot.Label ?? $"liste n° {listId}";
            bool empty = known is not null;
            Conflict(b, ScheduleConflictKind.ScreenMissing, empty ? ConflictSeverity.Info : ConflictSeverity.Warning,
                empty ? $"L'écran « {name} » est vide {DayHour(local)} : rien n'a été intégré dans l'heure."
                      : $"L'écran « {name} » n'est pas généré {DayHour(local)} : rien n'a été intégré dans l'heure.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ScreenMissing, empty ? ConflictSeverity.Info : ConflictSeverity.Warning),
                $"créneau {n} · liste {known?.Code ?? listId.ToString(CultureInfo.InvariantCulture)} · {local:ddd dd/MM HH:mm} (heure locale) · {(empty ? "heure sans ligne" : "aucune heure générée")}");
            return;
        }
        if (b.Plan.Integrated.Any(x => x.ListId == listId))
        {
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Warning,
                $"L'écran « {screen.Name} » est placé deux fois dans l'horloge : seul le premier créneau Écran l'intègre.",
                "Retirez le créneau Écran en double dans l'onglet HORLOGES.",
                $"créneau {n} · liste {screen.Code} · horloge {b.Plan.Clock?.Code}");
            return;
        }
        b.PlaceDueScreens(); // ecrans inseres par evenement partis avant cette ligne : ils passent avant elle (regle d'InsertList)
        var timing = SlotTiming(b, slot);
        int? slotId = slot.Id == 0 ? null : slot.Id;
        int air = 0;
        for (int k = 0; k < screen.Entries.Count; k++)
        {
            var e = screen.Entries[k].CopyForScreen(listId, screen.Name, slotId);
            if (k == 0)
            {
                long start = b.T;
                if (timing is { } tm && tm.Timing != EntryTiming.Normal)
                {
                    e.Timing = tm.Timing;
                    e.FixedTimeUtc = b.Plan.HourStartUtc.AddMilliseconds(tm.OffsetMs);
                    start = AirTime.NextStartAt(b.T, 0, tm.Timing, tm.OffsetMs);
                }
                b.Pending = null;
                if (slot.Timing != 0) b.TimedSlotDone = slot.Position;
                // Reprise : l'ecran entre dans la suite ou reste au passe d'un bloc (jamais a moitie).
                if (!Admit(b, e, ref start, screen.Entries.Sum(x => (long)x.AirLengthMs))) return;
                b.T = start;
            }
            e.ScheduledAtUtc = b.Plan.HourStartUtc.AddMilliseconds(b.T);
            b.T += e.AirLengthMs;
            b.MainStart = b.T - e.AirLengthMs; b.MainEnd = b.T;
            air += e.AirLengthMs;
            b.Plan.Entries.Add(e);
        }
        b.Plan.Integrated.Add(new IntegratedScreen(listId, screen.Code, screen.Name, screen.Entries.Count, air));
    }

    /// <summary>Duree nominale d'un hook pour le backtiming avant rendu (la duree reelle remplace celle-ci au prechargement).</summary>
    public const int HookNominalMs = 8000;

    /// <summary>« Extraits à venir » (ADR-0029) : element a rendre par l'automation, MaxItems = nombre de titres (3 par defaut).</summary>
    private void PlaceHook(Build b, ClockSlot slot)
    {
        int count = Math.Clamp(slot.MaxItems ?? 3, 1, 10);
        int ms = count * HookNominalMs;
        string title = slot.Label ?? "Extraits à venir";
        var e = new PlannedEntry
        {
            MediaItemId = null,
            Kind = ItemKind.Hook,
            Title = title,
            Artist = "",
            FilePath = PlaylistEntry.HookScheme + count,
            DurationMs = ms,
            AirLengthMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, ms, null, null, 0),
            FadeOutMs = 0,
            ClockSlotId = slot.Id == 0 ? null : slot.Id,
            SourceLabel = title,
        };
        b.PlaceDueScreens(); // ecrans partis avant cette ligne : ils passent avant elle (regle d'InsertList)
        var timing = SlotTiming(b, slot);
        long start = b.T;
        if (timing is { } tm && tm.Item1 != EntryTiming.Normal)
        {
            e.Timing = tm.Item1;
            e.FixedTimeUtc = b.Plan.HourStartUtc.AddMilliseconds(tm.Item2);
            start = AirTime.NextStartAt(b.T, 0, tm.Item1, tm.Item2);
        }
        b.Pending = null;
        if (slot.Timing != 0) b.TimedSlotDone = slot.Position;
        if (!Admit(b, e, ref start, ms)) return;
        b.T = start;
        e.ScheduledAtUtc = b.Plan.HourStartUtc.AddMilliseconds(b.T);
        b.T += ms;
        b.MainStart = b.T - ms; b.MainEnd = b.T;
        b.Plan.Entries.Add(e);
    }

    /// <summary>
    /// Emplacement voice track (complement ADR-0014 du 2026-11-02) : ligne Voicetrack sans media, « à enregistrer », de la duree nominale du
    /// creneau (20 s par defaut) comptee dans le minutage de l'heure ; l'animateur la remplit depuis le poste. Elle prend l'heure fixe du
    /// creneau comme un element. Un emplacement ne sert que dans la liste principale (un ecran pub n'a pas de voix a preparer) : ailleurs il est
    /// ignore, et c'est ecrit.
    /// </summary>
    private void PlaceVoiceSlot(Build b, ClockSlot slot)
    {
        if (b.LogListId != LogListDto.MainId)
        {
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Warning,
                $"L'emplacement voice track du créneau {slot.Position + 1} n'a de sens que dans une horloge de la liste principale : il a été ignoré.",
                "Retirez ce créneau de l'horloge de l'écran et placez la voix dans l'horloge principale (onglet HORLOGES).",
                $"créneau {slot.Position + 1} · horloge {b.Plan.Clock?.Code} · liste générée {b.LogListId}");
            return;
        }
        int ms = VoiceSlotRules.Nominal(slot.DurationMs);
        string? label = string.IsNullOrWhiteSpace(slot.Label) ? null : slot.Label.Trim();
        var e = new PlannedEntry
        {
            MediaItemId = null,
            Kind = ItemKind.Voicetrack,
            Title = VoiceSlotRules.Title(label),
            Artist = VoiceTrackConventions.Artist,
            FilePath = "",
            DurationMs = ms,
            AirLengthMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, ms, null, 0, 0),
            FadeOutMs = 0,
            ClockSlotId = slot.Id == 0 ? null : slot.Id,
            SourceLabel = label,
            Note = VoiceSlotRules.PendingNote,
            VoiceSlotMs = ms,
        };
        b.PlaceDueScreens(); // ecrans partis avant cette ligne : ils passent avant elle (regle d'InsertList)
        var timing = SlotTiming(b, slot);
        long start = b.T;
        if (timing is { } tm && tm.Timing != EntryTiming.Normal)
        {
            e.Timing = tm.Timing;
            e.FixedTimeUtc = b.Plan.HourStartUtc.AddMilliseconds(tm.OffsetMs);
            start = AirTime.NextStartAt(b.T, 0, tm.Timing, tm.OffsetMs);
        }
        b.Pending = null;
        if (slot.Timing != 0) b.TimedSlotDone = slot.Position;
        if (!Admit(b, e, ref start, ms)) return;
        b.T = start;
        e.ScheduledAtUtc = b.Plan.HourStartUtc.AddMilliseconds(b.T);
        b.T += ms;
        b.MainStart = b.T - ms; b.MainEnd = b.T;
        b.Plan.Entries.Add(e);
    }

    private void PlaceFixedItem(Build b, ClockSlot slot)
    {
        var c = slot.MediaItemId is { } id ? _ctx.Catalog.ById(id) : null;
        string what = slot.Label ?? $"élément n° {slot.MediaItemId}";
        int n = slot.Position + 1;
        if (c is null)
        {
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
                $"L'élément fixe « {what} » du créneau {n} est introuvable, désactivé ou en doublon : il a été sauté.",
                "Choisissez un autre élément pour ce créneau dans l'onglet HORLOGES, ou réactivez-le dans la médiathèque.",
                $"élément n° {slot.MediaItemId} · créneau {n} · horloge {b.Plan.Clock?.Code}");
            return;
        }
        if (c.IsMissing)
        {
            Conflict(b, ScheduleConflictKind.MissingFile, ConflictSeverity.Error,
                $"« {what} » est programmé mais son fichier est introuvable sur le serveur : il a été sauté.",
                "Rescannez la médiathèque, ou remplacez l'élément dans l'horloge (onglet HORLOGES).",
                $"élément n° {c.Id} · fichier {c.FilePath} · créneau {n}");
            return;
        }
        long startT = EffectiveStart(b, slot);
        var local = Local(b.Plan.HourStartUtc.AddMilliseconds(startT));
        if (!c.IsAvailableAt(local))
        {
            Conflict(b, ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Error,
                $"« {what} » n'est pas diffusable à {local:HH:mm} (hors dates de validité ou hors masque de diffusion) : il a été sauté.",
                "Choisissez un autre élément pour ce créneau dans l'onglet HORLOGES, ou élargissez son masque de diffusion et ses dates dans la médiathèque.",
                $"élément n° {c.Id} · {local:ddd dd/MM HH:mm:ss} (heure locale) · validité {(c.StartDate is { } s ? s.ToString("dd/MM/yyyy", Fr) : "…")} → {(c.EndDate is { } e ? e.ToString("dd/MM/yyyy", Fr) : "…")} · créneau {n}");
            return;
        }
        Place(b, new PickOutcome(c, 0, null, null, 1), slot, slot.Label ?? c.Title);
    }

    private bool PickAndPlace(Build b, PickSource source, ClockSlot slot, string? label, int? maxAirMs)
    {
        var o = Pick(b, source, slot, maxAirMs, null);
        if (!o.Success)
        {
            PickFailed(b, o, slot, label, source);
            return false;
        }
        Place(b, o, slot, label);
        return true;
    }

    /// <summary>Echec d'un tirage ecrit pour l'operateur : source vide (categorie sans titre) ou aucun titre possible (masques, dates, duree).</summary>
    private void PickFailed(Build b, PickOutcome o, ClockSlot slot, string? label, PickSource source)
    {
        var kind = o.FailureKind ?? ScheduleConflictKind.NoCandidate;
        string where = label is null ? RotationSelector.Capitalize(SlotName(slot)) : $"Le créneau « {label} »";
        string src = _ctx.Catalog.Describe(source);
        string detail = $"{o.Detail} · créneau {slot.Position + 1} · horloge {b.Plan.Clock?.Code}";
        if (kind == ScheduleConflictKind.EmptySource)
            Conflict(b, kind, ConflictSeverity.Error,
                $"{where} tire dans {src}, qui ne contient aucun titre actif : rien n'a été programmé.",
                $"Ajoutez des titres dans {src}, ou changez la source du créneau dans l'onglet HORLOGES.", detail);
        else
            Conflict(b, kind, ConflictSeverity.Error,
                $"{o.Failure} {where} reste vide.",
                $"Élargissez le masque de diffusion ou les dates de validité des titres de {src}, ou ajoutez-y des titres.", detail);
    }

    private PickOutcome Pick(Build b, PickSource source, ClockSlot slot, int? maxAirMs, int? preferAirMs)
    {
        var at = b.Plan.HourStartUtc.AddMilliseconds(EffectiveStart(b, slot));
        return _selector.Pick(new PickRequest(source, at, Local(at), maxAirMs, Previous, b.Counts, null, preferAirMs, PreviousMusic ?? Previous));
    }

    /// <summary>Tirage contraint sur le temps d'antenne (fin de remplissage) ; <paramref name="strict"/> : regles respectees ou rien.</summary>
    private PickOutcome Pick(Build b, PickSource source, ClockSlot slot, Func<int, bool>? fits, int? preferAirMs, bool strict, double? oldestShare = null, Func<Candidate, bool>? accept = null)
    {
        var at = b.Plan.HourStartUtc.AddMilliseconds(EffectiveStart(b, slot));
        return _selector.Pick(new PickRequest(source, at, Local(at), null, Previous, b.Counts, null, preferAirMs, PreviousMusic ?? Previous, fits, strict ? 0 : null, oldestShare, accept));
    }

    /// <summary>Instant de depart du prochain element, compte tenu d'un repere en attente ou d'une heure fixe portee par le creneau (<see cref="AirTime.NextStartAt"/>).</summary>
    private static long EffectiveStart(Build b, ClockSlot slot)
    {
        var timing = SlotTiming(b, slot);
        return timing is { } tm ? AirTime.NextStartAt(b.T, 0, tm.Item1, tm.Item2) : b.T;
    }

    private void Place(Build b, PickOutcome outcome, ClockSlot slot, string? label)
    {
        var c = outcome.Item!;
        var e = PlannedEntry.From(c);
        e.ClockSlotId = slot.Id == 0 ? null : slot.Id;
        e.SourceLabel = label;
        b.PlaceDueScreens(); // ecrans partis avant cette ligne : ils passent avant elle (regle d'InsertList)
        // Heure du creneau pour son premier element seulement : trois spots d'un ecran a 15:00 partent a 15:00, 15:30, 16:00, pas tous a 15:00
        // (chacun coupait le precedent), un remplissage ou un bloc de sequence a heure fixe enchaine apres son premier titre.
        var timing = SlotTiming(b, slot);
        long start = b.T;
        if (timing is { } tm && tm.Item1 != EntryTiming.Normal)
        {
            e.Timing = tm.Item1;
            e.FixedTimeUtc = b.Plan.HourStartUtc.AddMilliseconds(tm.Item2);
            start = AirTime.NextStartAt(b.T, 0, tm.Item1, tm.Item2);
        }
        b.Pending = null;
        if (slot.Timing != 0) b.TimedSlotDone = slot.Position;
        if (!Admit(b, e, ref start, c.AirLengthMs)) return;
        b.T = start;
        e.ScheduledAtUtc = b.Plan.HourStartUtc.AddMilliseconds(b.T);
        int position = b.Plan.Entries.Count;
        string name = RotationSelector.Name(c);
        string why = outcome.Violations ?? "aucune règle enfreinte";
        if (outcome.RelaxLevel >= RotationSelector.MaxRelaxLevel)
        {
            // Dernier palier : aucun titre ne respectait les regles, meme assouplies. Erreur, toujours ecrite.
            string pool = outcome.Eligible <= 1 ? "c'était le seul titre disponible" : $"aucun des {outcome.Eligible} titres disponibles ne convenait";
            e.Note = $"règles ignorées : {why}";
            b.Plan.Conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Error, b.Plan.HourStartUtc, position,
                $"Aucun titre ne respectait les règles : {name} passe alors que {why} ({pool}).",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Error), outcome.Detail));
        }
        else if (outcome.RelaxLevel > 0)
        {
            e.Note = $"{outcome.RelaxedRules} : {why}";
            b.Plan.Conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning, b.Plan.HourStartUtc, position,
                $"{name} : {outcome.RelaxedRules} pour trouver un titre — {why}.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Warning), outcome.Detail));
        }
        else if (outcome.Penalty > 0)
        {
            // Budget de penalite (MaxPenalty > 0) : la regle enfreinte est acceptee, mais toujours ecrite (ADR-0027).
            e.Note = $"écart accepté : {why}";
            b.Plan.Conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info, b.Plan.HourStartUtc, position,
                $"{name} : {why}, écart accepté dans le budget de pénalité.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.RuleRelaxed, ConflictSeverity.Info), outcome.Detail));
        }
        _ctx.History.Record(c, e.ScheduledAtUtc);
        _ctx.Catalog.Touch(c, e.ScheduledAtUtc);
        if (c.CategoryId is { } cat) b.Counts[cat] = b.Counts.GetValueOrDefault(cat) + 1;
        b.T += c.AirLengthMs;
        b.MainStart = b.T - c.AirLengthMs; b.MainEnd = b.T;
        b.Plan.Entries.Add(e);
        Previous = c;
        if (c.Kind == ItemKind.Music) PreviousMusic = c;
    }

    private void Conflict(Build b, ScheduleConflictKind kind, ConflictSeverity severity, string message, string? advice = null, string? detail = null)
        => b.Plan.Conflicts.Add(new ScheduleConflictDto(kind, severity, b.Plan.HourStartUtc, b.Plan.Entries.Count, message, advice ?? ScheduleConflictText.DefaultAdvice(kind, severity), detail));

    private DateTime Local(DateTime utc) => HourTiming.ToLocal(utc, _ctx.TimeZone);

    /// <summary>« le lundi 21/09 à 12 h » en heure locale de la station.</summary>
    public static string DayHour(DateTime local) => $"le {local.ToString("dddd dd/MM", Fr)} à {local:HH} h";
}
