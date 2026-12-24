using System.Globalization;

namespace Radio.Automation;

public sealed record BacktimingOptions(
    /// <summary>Un trou inferieur a cette valeur avant une heure fixe n'est pas signale.</summary>
    TimeSpan? GapTolerance = null,
    /// <summary>Une coupure inferieure a cette valeur n'est pas signalee.</summary>
    TimeSpan? TruncationTolerance = null,
    /// <summary>Fuseau des heures ecrites dans les messages (heure locale de la station) ; null = UTC.</summary>
    TimeZoneInfo? TimeZone = null);

/// <summary>
/// Backtiming : projette l'heure de depart de chaque element a venir a partir de l'element en cours, applique les heures fixes
/// (hard : coupe / soft : attend la fin) et remonte les conflits, sans jamais les masquer. Pure : ne touche pas a l'audio, et
/// depuis le complement ADR-0011 du 2026-09-27 ne reordonne plus rien (fin de l'auto float) : l'ordre de la playlist fait foi.
/// Ce qui ne demarre pas avant une heure fixe est annonce (Overflow) : saute a l'heure, ou joue apres elle s'il a ete insere a la main.
/// Appelee sous le verrou de la playlist.
/// </summary>
public static class Backtiming
{
    public static BacktimingResult Compute(List<PlaylistEntry> entries, DateTime nowUtc, TimeSpan? currentRemaining, BacktimingOptions? options = null)
    {
        options ??= new BacktimingOptions();
        var gapTol = options.GapTolerance ?? TimeSpan.FromSeconds(1);
        var cutTol = options.TruncationTolerance ?? TimeSpan.FromMilliseconds(500);
        var tz = options.TimeZone ?? TimeZoneInfo.Utc;
        var conflicts = new List<BacktimingConflict>();

        // Point de depart : fin (au sens "depart du suivant") de l'element en cours, sinon maintenant.
        DateTime t = nowUtc;
        var playing = entries.FirstOrDefault(e => e.Status == EntryStatus.Playing);
        TimeSpan offset = TimeSpan.Zero;
        if (playing is not null)
        {
            t = nowUtc + (currentRemaining ?? playing.AirLength);
            if (playing.ScheduledAtUtc is { } sched && playing.StartedAtUtc is { } started) offset = started - sched;
        }

        // Depart de chaque ligne : la regle unique du temps d'antenne (AirTime.NextStartAt), a partir de l'enchainement de la precedente.
        DateTime lineStart = t;
        TimeSpan lineAir = TimeSpan.Zero; // la ligne a l'antenne enchaine a t
        // Debut du segment courant : l'element a l'antenne (fin = t) ou la derniere heure fixe (fin = son depart + sa duree).
        PlaylistEntry? anchor = playing;
        DateTime anchorEnd = t;
        var segment = new List<PlaylistEntry>(); // lignes en attente depuis le debut du segment
        foreach (var e in entries)
        {
            if (!e.IsPending) continue;
            if (e.IsCommand && e.Timing == EntryTiming.Hard && e.HardStartUtc is { } at)
            {
                // Commande a heure fixe : executee a son heure sans prendre l'antenne, ce n'est pas une barriere pour la projection.
                e.ScheduledAtUtc = at;
                continue;
            }
            var cursor = lineStart + lineAir; // enchainement de la ligne precedente
            switch (e.Timing)
            {
                case EntryTiming.Hard when e.HardStartUtc is { } hard:
                    if (cursor > hard)
                    {
                        // Ce qui ne demarre pas avant l'heure fixe n'aura pas lieu avant elle ; le dernier element parti avant elle est coupe.
                        foreach (var x in segment)
                        {
                            if (x.IsCommand || x.Origin == EntryOrigin.Filler || x.ScheduledAtUtc is not { } xs || xs < hard) continue;
                            string fate = x.Origin == EntryOrigin.Manual ? "inséré à la main, il passera juste après" : "il sera sauté à l'heure";
                            conflicts.Add(new BacktimingConflict(ConflictKind.Overflow, x.Id, $"« {x.Title} » ne démarrera pas avant l'heure fixe {Fmt(hard, tz)} : {fate}", xs - hard));
                        }
                        var cutOne = segment.LastOrDefault(x => !x.IsCommand && x.ScheduledAtUtc is { } xs && xs < hard);
                        var cutEnd = cutOne is not null ? cutOne.ScheduledAtUtc!.Value + cutOne.AirLength : anchorEnd;
                        cutOne ??= anchor;
                        var cut = cutEnd - hard;
                        if (cutOne is not null && cut > cutTol)
                            conflicts.Add(new BacktimingConflict(ConflictKind.Truncation, cutOne.Id, $"« {cutOne.Title} » sera coupé de {Fmt(cut)} par l'heure fixe {Fmt(hard, tz)}", cut));
                    }
                    else if (hard - cursor > gapTol)
                    {
                        conflicts.Add(new BacktimingConflict(ConflictKind.Gap, e.Id, $"Trou de {Fmt(hard - cursor)} avant l'heure fixe {Fmt(hard, tz)}", hard - cursor));
                    }
                    segment.Clear();
                    anchor = e;
                    anchorEnd = hard + e.AirLength;
                    break;
                case EntryTiming.Soft when e.FixedTimeUtc is { } soft:
                    if (cursor < soft && soft - cursor > gapTol)
                        conflicts.Add(new BacktimingConflict(ConflictKind.Gap, e.Id, $"Trou de {Fmt(soft - cursor)} avant l'heure souple {Fmt(soft, tz)}", soft - cursor));
                    break;
            }
            var start = AirTime.NextStartAt(lineStart, lineAir, e.Timing, e.Timing == EntryTiming.Hard ? e.HardStartUtc : e.FixedTimeUtc);
            e.ScheduledAtUtc = start;
            lineStart = start;
            lineAir = e.AirLength;
            if (!ReferenceEquals(anchor, e)) segment.Add(e);
        }

        return new BacktimingResult(conflicts, offset, entries.Any(e => e.IsPending) ? lineStart + lineAir : null);
    }

    private static string Fmt(TimeSpan t) => t.TotalHours >= 1 ? t.ToString(@"h\:mm\:ss") : t.ToString(@"mm\:ss");

    private static string Fmt(DateTime utc, TimeZoneInfo tz)
        => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz).ToString("HH:mm:ss", CultureInfo.InvariantCulture);
}
