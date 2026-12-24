using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;

namespace Radio.Server.Core.VoiceTracking;

/// <summary>
/// Voix a preparer d'une station (complement ADR-0014 du 2026-11-02, contrat 1.13) : pour une periode de jours locaux (14 au plus), heure par
/// heure, les emplacements voice track (vides ou remplis), les voix libres deja posees avant / apres une ligne et les voix posees pendant une
/// ligne, avec leur position, leur depart prevu, leur etat, leur auteur, leur duree et le contexte que le poste joue autour de la prise (fin du
/// precedent, debut du suivant). Lecture seule, liste principale seulement ; une heure deja chargee ou commencee est marquee non modifiable.
/// Partage par l'API, l'administration web et la CLI.
/// </summary>
public sealed class VoiceTrackScheduleService
{
    private readonly Func<RadioDbContext> _db;

    public VoiceTrackScheduleService(Func<RadioDbContext> db) => _db = db;

    /// <summary>Jours locaux <paramref name="from"/> a <paramref name="to"/> inclus. ArgumentException : periode inversee, plus de 14 jours, station inconnue.</summary>
    public async Task<VoiceTrackScheduleDto> GetAsync(int stationId, DateOnly from, DateOnly to, DateTime? nowUtc = null, CancellationToken ct = default)
    {
        if (to < from) throw new ArgumentException("La fin de la période précède son début.");
        int days = to.DayNumber - from.DayNumber + 1;
        if (days > VoiceSlotRules.MaxDays) throw new ArgumentException($"{days} jours demandés : {VoiceSlotRules.MaxDays} au plus par lecture.");
        var now = nowUtc ?? DateTime.UtcNow;
        using var db = _db();
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == stationId, ct) ?? throw new ArgumentException($"Station #{stationId} inconnue");
        var tz = GridResolver.FindTimeZone(station.TimeZone);
        DateTime fromUtc = GridResolver.LocalHourToUtc(from, 0, tz), toUtc = GridResolver.LocalHourToUtc(to.AddDays(1), 0, tz);
        // Une heure de part et d'autre de la periode : precedent d'une voix en tete d'heure, suivant d'une voix en fin d'heure.
        var hours = await db.LogHours.AsNoTracking().Include(h => h.Entries)
            .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.HourStartUtc >= fromUtc.AddHours(-1) && h.HourStartUtc < toUtc.AddHours(1))
            .OrderBy(h => h.HourStartUtc).ToListAsync(ct);

        // Fil des lignes qui s'entendent, dans l'ordre d'antenne : les voisins d'une voix se cherchent dedans (a travers les heures contigues).
        var audible = new List<(LogHourRow Hour, LogEntryRow Row)>();
        foreach (var h in hours)
            foreach (var r in h.Entries.OrderBy(e => e.Position))
                if (!r.IsEmptyVoiceSlot() && !AirTime.IsCommand(r.Kind, r.FilePath)) audible.Add((h, r));
        var audibleIndex = audible.Select((x, i) => (x.Row.Id, i)).ToDictionary(x => x.Id, x => x.i);

        // Auteur et date d'enregistrement des voix : ceux du voice track (« VT par … », date d'ajout).
        var voiceIds = hours.SelectMany(h => h.Entries).SelectMany(r => new[] { r.IsVoiceSlot() || r.IsFreeVoice() ? r.MediaItemId : null, r.ReadOverlay()?.MediaItemId })
            .Where(id => id is not null).Select(id => id!.Value).Distinct().ToList();
        Dictionary<long, (string By, DateTime At)> media = voiceIds.Count == 0 ? new()
            : (await db.MediaItems.AsNoTracking().Where(m => voiceIds.Contains(m.Id)).Select(m => new { m.Id, m.Comment, m.AddedAt }).ToListAsync(ct))
                .ToDictionary(m => m.Id, m => (VoiceTrackConventions.RecordedByFromComment(m.Comment), DateTime.SpecifyKind(m.AddedAt, DateTimeKind.Utc)));

        var dayViews = new List<VoiceTrackScheduleDayDto>(days);
        for (var date = from; date <= to; date = date.AddDays(1))
        {
            DateTime dayStart = GridResolver.LocalHourToUtc(date, 0, tz), dayEnd = GridResolver.LocalHourToUtc(date.AddDays(1), 0, tz);
            var dayHours = hours.Where(h => h.HourStartUtc >= dayStart && h.HourStartUtc < dayEnd).ToList();
            var hourViews = new List<VoiceTrackScheduleHourDto>();
            foreach (var h in dayHours)
            {
                bool editable = h.State == 0 && h.HourStartUtc > now;
                string? reason = h.State != 0 ? "heure chargée dans la playlist d'antenne"
                    : h.HourStartUtc.AddHours(1) <= now ? "heure passée"
                    : h.HourStartUtc <= now ? "heure commencée" : null;
                var items = new List<VoiceTrackScheduleItemDto>();
                foreach (var r in h.Entries.OrderBy(e => e.Position))
                {
                    if (r.IsVoiceSlot() || r.IsFreeVoice()) items.Add(Voice(h, r, editable));
                    if (r.ReadOverlay() is { } over) items.Add(Overlay(h, r, over, editable));
                }
                if (items.Count == 0) continue;
                var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(h.HourStartUtc, DateTimeKind.Utc), tz);
                hourViews.Add(new VoiceTrackScheduleHourDto(Utc(h.HourStartUtc), DateOnly.FromDateTime(local), local.Hour, h.State, editable, reason,
                    items.Count(i => i.State == VoiceTrackScheduleState.ToRecord), items.Count(i => i.State == VoiceTrackScheduleState.Recorded),
                    items.Where(i => i.State == VoiceTrackScheduleState.ToRecord).Sum(i => i.DurationMs), items.Where(i => i.State == VoiceTrackScheduleState.Recorded).Sum(i => i.DurationMs), items));
            }
            dayViews.Add(new VoiceTrackScheduleDayDto(date, dayHours.Count, hourViews.Sum(x => x.ToRecord), hourViews.Sum(x => x.Recorded), hourViews.Sum(x => x.ToRecordMs), hourViews.Sum(x => x.RecordedMs), hourViews));
        }
        return new VoiceTrackScheduleDto(stationId, station.Code, tz.Id, from, to, now, dayViews.Sum(d => d.ToRecord), dayViews.Sum(d => d.Recorded),
            dayViews.Sum(d => d.ToRecordMs), dayViews.Sum(d => d.RecordedMs), dayViews);

        VoiceTrackScheduleItemDto Voice(LogHourRow h, LogEntryRow r, bool editable)
        {
            bool slot = r.IsVoiceSlot(), empty = r.IsEmptyVoiceSlot();
            var (by, at) = !empty && r.MediaItemId is { } mid && media.TryGetValue(mid, out var m) ? (m.By, m.At) : ((string?)null, (DateTime?)null);
            var (previous, next) = Around(h, r);
            // Precedent revise par la prise de cet emplacement : le poste cale une nouvelle prise sur ses marqueurs d'avant.
            if (previous is not null && VoiceSlotRevision.Read(r) is { } rev && rev.EntryId == previous.LogEntryId)
            {
                var original = previous.Cues with { SegueMs = rev.SegueMs, FadeOutMs = rev.FadeOutMs ?? previous.Cues.FadeOutMs, IntroEndMs = rev.IntroEndMs };
                previous = previous with { Cues = original, AirLengthMs = AirTime.LineMs(previous.Kind, null, original, previous.DurationMs) };
            }
            int duration = empty ? VoiceSlotRules.Nominal(r.VoiceSlotMs) : Math.Max(0, (r.CueOutMs ?? r.DurationMs) - r.CueInMs);
            return new VoiceTrackScheduleItemDto(r.Id, slot ? VoiceTrackScheduleKind.Slot : VoiceTrackScheduleKind.Free,
                empty ? VoiceTrackScheduleState.ToRecord : VoiceTrackScheduleState.Recorded, Utc(h.HourStartUtc), r.Position, Offset(h, r.ScheduledAtUtc), Utc(r.ScheduledAtUtc),
                slot ? r.SourceLabel : null, duration, r.VoiceSlotMs, empty ? null : r.MediaItemId, empty ? null : r.Title, by, at, editable, previous, next);
        }

        VoiceTrackScheduleItemDto Overlay(LogHourRow h, LogEntryRow host, VoiceOverlayDto over, bool editable)
        {
            var (by, at) = over.MediaItemId is { } mid && media.TryGetValue(mid, out var m) ? (m.By, m.At) : ((string?)null, (DateTime?)null);
            var (previous, next) = Around(h, host);
            var start = Utc(host.ScheduledAtUtc).AddMilliseconds(over.OffsetMs);
            return new VoiceTrackScheduleItemDto(host.Id, VoiceTrackScheduleKind.Overlay, VoiceTrackScheduleState.Recorded, Utc(h.HourStartUtc), host.Position, Offset(h, start), start,
                null, over.VoiceMs, null, over.MediaItemId, over.Title, by, at, editable, previous, next, Context(h, host), over.OffsetMs);
        }

        (VoiceTrackContextDto? Previous, VoiceTrackContextDto? Next) Around(LogHourRow h, LogEntryRow r)
        {
            // Point d'insertion de la ligne dans le fil (elle-meme exclue) : derniere ligne audible avant elle, premiere apres.
            int before = -1;
            if (audibleIndex.TryGetValue(r.Id, out int self)) before = self - 1;
            else
            {
                for (int i = 0; i < audible.Count; i++)
                {
                    var (ah, ar) = audible[i];
                    if (ah.HourStartUtc < h.HourStartUtc || (ah.Id == h.Id && ar.Position < r.Position)) before = i;
                    else break;
                }
            }
            int after = audibleIndex.ContainsKey(r.Id) ? before + 2 : before + 1;
            var prev = before >= 0 && Contiguous(audible[before].Hour, h) ? Context(audible[before].Hour, audible[before].Row) : null;
            var next = after < audible.Count && Contiguous(h, audible[after].Hour) ? Context(audible[after].Hour, audible[after].Row) : null;
            return (prev, next);
        }
    }

    /// <summary>Meme heure, ou heures qui se suivent (une heure absente du log coupe le fil : pas de voisin au-dela).</summary>
    private static bool Contiguous(LogHourRow first, LogHourRow second)
        => first.Id == second.Id || second.HourStartUtc == first.HourStartUtc.AddHours(1);

    private static VoiceTrackContextDto Context(LogHourRow h, LogEntryRow r)
        => new(r.Id, r.MediaItemId, r.Kind, r.Title, r.Artist, r.DurationMs, new CuePointsDto(r.CueInMs, r.CueOutMs, r.IntroEndMs, r.OutroStartMs, r.SegueMs, null, r.FadeOutMs, r.GainDb),
            r.AirLengthMs, Utc(r.ScheduledAtUtc), Utc(h.HourStartUtc));

    private static int Offset(LogHourRow h, DateTime atUtc) => (int)Math.Clamp((atUtc - h.HourStartUtc).TotalMilliseconds, int.MinValue, int.MaxValue);

    private static DateTime Utc(DateTime d) => DateTime.SpecifyKind(d, DateTimeKind.Utc);
}
