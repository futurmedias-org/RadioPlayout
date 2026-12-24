using System.Globalization;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Place d'un ecran dans l'heure par rapport a la ligne a l'antenne quand son evenement part (action InsertList, complement ADR-0020
/// du 2026-09-30) : c'est la regle de <c>ServerActionHost.InsertListAsync</c>, reproduite pour projeter l'heure.
/// </summary>
public enum ScreenPlacement
{
    /// <summary>Position Top, sans heure : l'ecran passe juste apres la ligne a l'antenne.</summary>
    AfterCurrent,
    /// <summary>Position Next (defaut, ecrans importes de mAirList) : l'ecran passe apres la ligne suivante, deja prechargee.</summary>
    AfterNext,
    /// <summary>Heure fixe (timing=Hard) : l'ecran part a son heure, ce qui joue est coupe en fondu.</summary>
    AtTime,
}

/// <summary>
/// Un ecran (liste separee) insere dans une heure de la liste principale : ou il part (<paramref name="OffsetMs"/> depuis le debut de
/// l'heure : instant de tir de l'evenement, ou heure fixe), combien de temps il occupe (<paramref name="LengthMs"/> : duree planifiee de
/// l'heure de l'ecran, ou sa duree cible quand l'ecran n'est pas encore genere, <paramref name="Estimated"/>).
/// </summary>
public sealed record ScreenBreak(int LogListId, string Code, string Name, int OffsetMs, int LengthMs, ScreenPlacement Placement = ScreenPlacement.AfterNext, bool Estimated = false);

/// <summary>
/// Heure complete, ecrans compris (complement ADR-0011 du 2026-09-30) : une heure de la liste principale fait 60:00 **avec** les ecrans
/// inseres par leurs evenements. Le generateur place chaque ecran entre deux lignes au fil de la generation, avec la regle de l'action
/// InsertList (position Next : apres la ligne qui suit celle qui joue quand l'evenement part) : la fin de l'heure reserve tous les ecrans,
/// un repere seulement ceux qui passeront avant lui. La projection de l'heure (<see cref="HourTiming.Apply"/>) applique la meme regle :
/// les heures affichees au poste sont celles de l'antenne, ecrans compris.
/// </summary>
public static class ScreenTimeline
{
    /// <summary>Ecrans utiles d'une heure : duree positive, depart dans l'heure, dans l'ordre de depart.</summary>
    public static IReadOnlyList<ScreenBreak> Normalize(IEnumerable<ScreenBreak>? screens)
        => screens is null ? Array.Empty<ScreenBreak>() : screens.Where(s => s.LengthMs > 0 && s.OffsetMs < HourTiming.HourMs).OrderBy(s => s.OffsetMs).ThenBy(s => s.Code, StringComparer.Ordinal).ToList();

    /// <summary>Temps d'antenne total des ecrans.</summary>
    public static int Total(IEnumerable<ScreenBreak>? screens) => screens is null ? 0 : (int)Math.Min(int.MaxValue, screens.Where(s => s.LengthMs > 0).Sum(s => (long)s.LengthMs));
}

/// <summary>Une liste separee telle que le calcul des ecrans la voit.</summary>
public sealed record ScreenList(int Id, string Code, string Name, int? TargetMs);

/// <summary>Une insertion d'ecran par un evenement : sa planification, la position et le timing de l'action InsertList.</summary>
public sealed record ScreenInsertion(string ListCode, EventSchedule Schedule, InsertPosition Position, EntryTiming Timing, int OffsetSeconds, string EventName);

/// <summary>Ecrans de chaque heure principale, et ecrans planifies qu'aucun evenement n'insere (conflit « Écran non inséré »).</summary>
public sealed class ScreenPlan
{
    public Dictionary<DateTime, List<ScreenBreak>> ByHour { get; } = new();
    public Dictionary<DateTime, List<ScreenList>> NotInserted { get; } = new();

    /// <summary>
    /// Ecrans reserves dans l'heure principale ; <paramref name="integrated"/> : listes dont les lignes sont deja dans l'heure (creneau Ecran,
    /// complement ADR-0011 du 2026-09-30) — leur evenement ne les insere pas, leur place n'est pas reservee une seconde fois.
    /// </summary>
    public IReadOnlyList<ScreenBreak> For(DateTime hourStartUtc, IEnumerable<int>? integrated = null)
    {
        if (!ByHour.TryGetValue(hourStartUtc, out var l)) return Array.Empty<ScreenBreak>();
        var except = integrated?.ToHashSet();
        return ScreenTimeline.Normalize(except is null || except.Count == 0 ? l : l.Where(s => !except.Contains(s.LogListId)));
    }

    /// <summary>Conflits de l'heure principale : un ecran planifie sans evenement d'insertion (sauf s'il est integre dans l'heure par un creneau Ecran).</summary>
    public IEnumerable<ScheduleConflictDto> Conflicts(DateTime hourStartUtc, TimeZoneInfo tz, IEnumerable<int>? integrated = null)
    {
        if (!NotInserted.TryGetValue(hourStartUtc, out var lists)) yield break;
        var local = HourTiming.ToLocal(hourStartUtc, tz);
        var except = integrated?.ToHashSet() ?? new HashSet<int>();
        foreach (var l in lists.Where(l => !except.Contains(l.Id)))
            yield return new ScheduleConflictDto(ScheduleConflictKind.ScreenNotInserted, ConflictSeverity.Warning, hourStartUtc, null,
                $"L'écran « {l.Name} » est planifié {LogGenerator.DayHour(local)} mais aucun événement ne l'insère à l'antenne : il ne passera pas et sa place n'est pas réservée dans l'heure.",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ScreenNotInserted, ConflictSeverity.Warning),
                $"liste {l.Code} (#{l.Id}) · aucun événement actif avec « InsertList list={l.Code} »");
    }
}

/// <summary>
/// Ecrans de chaque heure de la liste principale (complement ADR-0020 du 2026-09-30), sans base : l'evenement fait foi. Une liste est
/// inseree a l'heure H si l'un de ses evenements actifs (action InsertList, directe ou dans une liste d'actions appelee par RunList) a
/// une heure nominale dans H — c'est l'heure que l'action lit (<c>InsertListAsync</c> prend l'heure de l'heure nominale). Sa duree :
/// l'heure de l'ecran si elle est generee (vide = rien d'insere, 0), sinon la duree cible de la liste si sa grille a une horloge a H.
/// Une liste sans aucun evenement n'est jamais inseree : si elle a une heure planifiee non vide, l'heure principale le signale.
/// </summary>
public static class ScreenPlanner
{
    /// <param name="lists">Listes separees de la station.</param>
    /// <param name="insertions">Insertions trouvees dans les evenements actifs.</param>
    /// <param name="screenHours">Heures generees des ecrans : (liste, heure) → (duree planifiee, nombre de lignes).</param>
    /// <param name="hasClock">La grille de la liste a-t-elle une horloge a cette heure (duree cible d'un ecran pas encore genere).</param>
    public static ScreenPlan Plan(IReadOnlyCollection<DateTime> hours, TimeZoneInfo tz, IReadOnlyList<ScreenList> lists, IReadOnlyList<ScreenInsertion> insertions,
        IReadOnlyDictionary<(int ListId, DateTime Hour), (int PlannedMs, int Entries)> screenHours, Func<int, DateTime, bool> hasClock)
    {
        var plan = new ScreenPlan();
        if (hours.Count == 0 || lists.Count == 0) return plan;
        var wanted = hours.ToHashSet();
        DateTime lo = hours.Min(), hi = hours.Max().AddHours(1);
        foreach (var list in lists)
        {
            var mine = insertions.Where(i => string.Equals(i.ListCode.Trim(), list.Code, StringComparison.OrdinalIgnoreCase)).ToList();
            if (mine.Count == 0)
            {
                foreach (var h in wanted)
                    if (screenHours.TryGetValue((list.Id, h), out var sh) && sh.Entries > 0) Add(plan.NotInserted, h, list);
                continue;
            }
            // Une seule insertion par heure et par liste : InsertList ne charge l'heure de l'ecran qu'une fois (etat charge ensuite).
            var byHour = new Dictionary<DateTime, (int OffsetMs, ScreenPlacement Placement)>();
            foreach (var ins in mine)
                foreach (var nominal in Nominals(ins.Schedule, lo, hi, tz))
                {
                    var hour = GridResolver.FloorHour(nominal);
                    if (!wanted.Contains(hour)) continue;
                    var (offset, placement) = Where(ins, nominal, hour);
                    if (!byHour.TryGetValue(hour, out var known) || offset < known.OffsetMs) byHour[hour] = (offset, placement);
                }
            foreach (var (hour, at) in byHour)
            {
                int length;
                bool estimated = false;
                if (screenHours.TryGetValue((list.Id, hour), out var sh)) length = sh.Entries > 0 ? Math.Max(0, sh.PlannedMs) : 0;
                else if (list.TargetMs is { } target && target > 0 && hasClock(list.Id, hour)) { length = target; estimated = true; }
                else length = 0;
                if (length > 0) Add(plan.ByHour, hour, new ScreenBreak(list.Id, list.Code, list.Name, at.OffsetMs, length, at.Placement, estimated));
            }
        }
        return plan;
    }

    private static void Add<T>(Dictionary<DateTime, List<T>> map, DateTime hour, T value)
    {
        if (!map.TryGetValue(hour, out var l)) map[hour] = l = new List<T>();
        l.Add(value);
    }

    /// <summary>Instant de depart et place de l'ecran dans l'heure : heure fixe (heure nominale + decalage), sinon instant de tir (avance comprise).</summary>
    private static (int OffsetMs, ScreenPlacement Placement) Where(ScreenInsertion ins, DateTime nominalUtc, DateTime hourStartUtc)
    {
        if (ins.Timing == EntryTiming.Hard)
            return ((int)Math.Clamp((nominalUtc.AddSeconds(ins.OffsetSeconds) - hourStartUtc).TotalMilliseconds, 0, HourTiming.HourMs), ScreenPlacement.AtTime);
        long fire = (long)(ins.Schedule.FireTimeUtc(nominalUtc) - hourStartUtc).TotalMilliseconds;
        return ((int)Math.Clamp(fire, 0, HourTiming.HourMs), ins.Position == InsertPosition.Top ? ScreenPlacement.AfterCurrent : ScreenPlacement.AfterNext);
    }

    /// <summary>Heures nominales de l'evenement dans [lo, hi[.</summary>
    public static IEnumerable<DateTime> Nominals(EventSchedule schedule, DateTime lo, DateTime hi, TimeZoneInfo tz)
    {
        DateTime? n;
        try { n = schedule.NextNominalUtc(lo.AddTicks(-1), tz); }
        catch (FormatException) { yield break; } // minutes illisibles : l'evenement ne part pas non plus a l'antenne
        int guard = 0;
        while (n is { } x && x < hi && guard++ < 100_000)
        {
            yield return x;
            n = schedule.NextNominalUtc(x, tz);
        }
    }

    /// <summary>
    /// Insertions d'ecran des evenements actifs : chaque action InsertList, directe ou dans une liste d'actions nommee appelee par RunList
    /// (un niveau). Un evenement illisible est ignore (il ne part pas non plus a l'antenne).
    /// </summary>
    public static List<ScreenInsertion> FromEvents(IEnumerable<ScheduledEvent> events, IReadOnlyDictionary<string, ActionList> namedLists)
    {
        var result = new List<ScreenInsertion>();
        foreach (var ev in events)
        {
            if (!ev.IsEnabled) continue;
            foreach (var action in ev.Actions.Actions)
            {
                IEnumerable<PlayoutAction> actions = action is RunListAction run && namedLists.TryGetValue(run.Name, out var named) ? named.Actions : new[] { action };
                foreach (var a in actions)
                    if (a is InsertListAction il) result.Add(new ScreenInsertion(il.List.Trim().ToUpperInvariant(), ev.Schedule, il.Position, il.Timing, il.OffsetSeconds, ev.Name));
            }
        }
        return result;
    }
}

/// <summary>
/// Heure d'un ecran (liste separee) telle qu'un creneau Ecran la recopie dans l'heure principale (complement ADR-0011 du 2026-09-30, ecrans
/// dans l'heure) : liste, code, nom (libelle du groupe), lignes dans l'ordre (vide = heure sans ligne), etat de l'heure (1 = deja inseree a
/// l'antenne par son evenement ou chargee : jamais recopiee).
/// </summary>
/// <summary>Heure d'un ecran ; <paramref name="EditedBy"/> / <paramref name="EditedAtUtc"/> : auteur et date de sa derniere retouche a la main (null si generee telle quelle).</summary>
public sealed record ScreenHour(int ListId, string Code, string Name, IReadOnlyList<PlannedEntry> Entries, int State = 0, string? EditedBy = null, DateTime? EditedAtUtc = null)
{
    public int AirMs => (int)Math.Min(int.MaxValue, Entries.Sum(e => (long)e.AirLengthMs));
}

/// <summary>
/// Ecrans integres dans les heures principales par les creneaux Ecran (complement ADR-0011 du 2026-09-30) : copie des lignes de l'ecran, et
/// mise a jour des copies quand l'ecran est regenere ou edite apres la principale (les copies suivent toujours leur ecran).
/// </summary>
public static class ScreenIntegration
{
    /// <summary>Etat d'une heure d'ecran integree a l'heure principale (LogHourRow.State).</summary>
    public const int IntegratedState = 2;

    /// <summary>
    /// Copies des lignes de l'ecran pour l'heure principale : la premiere porte l'heure du creneau (<paramref name="timing"/>, a
    /// <paramref name="fixedAtUtc"/>), les suivantes enchainent ; chaque copie est marquee de sa liste et du nom du groupe.
    /// </summary>
    public static List<PlannedEntry> Copy(ScreenHour screen, EntryTiming timing, DateTime? fixedAtUtc, int? clockSlotId)
    {
        var list = new List<PlannedEntry>(screen.Entries.Count);
        for (int k = 0; k < screen.Entries.Count; k++)
        {
            var e = screen.Entries[k].CopyForScreen(screen.ListId, screen.Name, clockSlotId);
            if (k == 0 && timing != EntryTiming.Normal && fixedAtUtc is not null) { e.Timing = timing; e.FixedTimeUtc = fixedAtUtc; }
            list.Add(e);
        }
        return list;
    }

    /// <summary>Memes lignes, dans le meme ordre (element, fichier, marqueurs, libelles) : la copie est a jour.</summary>
    public static bool SameContent(IReadOnlyList<PlannedEntry> copies, IReadOnlyList<PlannedEntry> screen)
    {
        if (copies.Count != screen.Count) return false;
        for (int i = 0; i < copies.Count; i++)
        {
            var a = copies[i];
            var b = screen[i];
            if (a.MediaItemId != b.MediaItemId || a.FilePath != b.FilePath || a.Title != b.Title || a.Cues != b.Cues || a.DurationMs != b.DurationMs || a.SourceLabel != b.SourceLabel) return false;
        }
        return true;
    }

    /// <summary>
    /// Remplace les copies d'un ecran dans les lignes d'une heure principale par ses lignes actuelles (a la place de la premiere copie, meme
    /// heure fixe) ; ecran absent, vide ou deja passe a l'antenne : les copies sont retirees sans deplacer leur heure sur une autre ligne
    /// (jamais de repere orphelin). Retourne vrai si les lignes ont change.
    /// </summary>
    public static bool Refresh(List<PlannedEntry> lines, int listId, ScreenHour? screen)
    {
        int first = lines.FindIndex(e => e.ScreenListId == listId);
        if (first < 0) return false;
        var old = lines.Where(e => e.ScreenListId == listId).ToList();
        bool usable = screen is { State: not 1 } && screen.Entries.Count > 0;
        if (usable && SameContent(old, screen!.Entries))
        {
            // Nom de liste change : le libelle du groupe suit.
            bool renamed = false;
            foreach (var e in old) if (e.ScreenName != screen.Name) { e.ScreenName = screen.Name; renamed = true; }
            return renamed;
        }
        lines.RemoveAll(e => e.ScreenListId == listId);
        if (usable) lines.InsertRange(Math.Min(first, lines.Count), Copy(screen!, old[0].Timing, old[0].FixedTimeUtc, old[0].ClockSlotId));
        return true;
    }
}
