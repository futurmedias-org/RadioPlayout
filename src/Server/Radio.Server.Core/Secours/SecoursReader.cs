using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Secours;

/// <summary>
/// Lectures du secours (ADR-0051), toutes sans suivi ni verrou, sur un contexte en lecture seule (<see cref="ReadOnlyCommandGuard"/>) : ni <c>AirLockService</c>, ni
/// <c>PlaylistStore</c>, ni <c>LogLoader</c> ici, ils ecrivent. Une migration ajoutee par un serveur plus recent ne gene pas : seules les colonnes connues sont lues.
/// </summary>
public sealed class SecoursReader
{
    private readonly Func<RadioDbContext> _db;

    public SecoursReader(Func<RadioDbContext> readOnlyDb) => _db = readOnlyDb;

    /// <summary>Stations couvertes : actives, et dans la liste quand il y en a une (casse ignoree). Une station desactivee est arretee par le serveur : son secours aussi.</summary>
    public async Task<List<SecoursStationInfo>> ReadStationsAsync(IReadOnlyList<string>? codes, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.Stations.AsNoTracking().Where(s => s.IsEnabled).OrderBy(s => s.Id).Select(s => new { s.Id, s.Code, s.Name, s.TimeZone }).ToListAsync(ct);
        return rows.Where(s => codes is null || codes.Contains(s.Code, StringComparer.OrdinalIgnoreCase))
            .Select(s => new SecoursStationInfo(s.Id, s.Code, s.Name, GridResolver.FindTimeZone(s.TimeZone))).ToList();
    }

    public async Task<SecoursLive> ReadLiveAsync(int stationId, DateTime nowUtc, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.PlaylistEntries.AsNoTracking().Where(r => r.StationId == stationId && r.Status < (int)EntryStatus.Played)
            .OrderBy(r => r.Sequence).ThenBy(r => r.Id).ToListAsync(ct);
        var lines = rows.Select(r =>
        {
            var e = PlaylistStore.ToEntry(r);
            if (e.Status == EntryStatus.Loaded) e.Status = EntryStatus.Queued; // comme PlaylistStore : ce qui etait precharge redevient en attente
            return e;
        }).ToList();
        var profiles = await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == stationId).OrderBy(r => r.Id).ToListAsync(ct);
        var airLock = await db.AirLocks.AsNoTracking().Where(l => l.StationId == stationId).Select(l => new { l.HolderKind, l.HolderName, l.LeaseUntilUtc }).FirstOrDefaultAsync(ct);
        return new SecoursLive(lines, profiles.Select(p => p.ToDto()).ToList(),
            profiles.Where(p => p.RelayFromMount is not null).ToDictionary(p => p.Id, p => p.RelayFromMount!),
            (LockHolderKind)(airLock?.HolderKind ?? 0), airLock?.HolderName, airLock?.LeaseUntilUtc is { } until ? DateTime.SpecifyKind(until, DateTimeKind.Utc) : null, nowUtc);
    }

    public async Task<SecoursPlan> ReadPlanAsync(SecoursStationInfo station, DateTime nowUtc, int hoursAhead, CancellationToken ct = default)
    {
        using var db = _db();
        var settings = await db.NowPlayingSettings.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == station.Id, ct);
        var nowPlaying = settings is null ? new NowPlayingOptions(DefaultDisplay: station.Code) : EncoderProfileService.ToOptions(settings, station.Code);
        var floor = new DateTime(nowUtc.Year, nowUtc.Month, nowUtc.Day, nowUtc.Hour, 0, 0, DateTimeKind.Utc);
        var lo = floor.AddHours(-1);
        var hi = floor.AddHours(hoursAhead + 1);
        // Etat 0 : pas encore chargee par le serveur. Les lignes chargees sont dans la playlist.
        var hours = await db.LogHours.AsNoTracking().Include(h => h.Entries)
            .Where(h => h.StationId == station.Id && h.LogListId == LogListDto.MainId && h.State == 0 && h.HourStartUtc >= lo && h.HourStartUtc < hi)
            .OrderBy(h => h.HourStartUtc).ToListAsync(ct);
        var result = new List<SecoursLogHour>(hours.Count);
        var ignored = new List<IncidentDto>(); // emplacements voice track vides : retires comme au chargement, sans incident ecrit
        foreach (var hour in hours)
        {
            var hourStart = DateTime.SpecifyKind(hour.HourStartUtc, DateTimeKind.Utc);
            var rows = hour.Entries.OrderBy(e => e.Position).ToList();
            var entries = rows.Select(r => SchedulingMapping.ToPlaylistEntry(r, hourStart)).ToList();
            if (hour.IsFree) LogLoader.StripFreeHourTimesOffline(rows, entries); // heure libre : son top seulement, comme au chargement
            if (rows.Any(r => r.IsEmptyVoiceSlot())) (_, entries) = LogLoader.DropEmptyVoiceSlots(rows, rows, entries, station.TimeZone, nowUtc, ignored);
            if (entries.Count > 0) result.Add(new SecoursLogHour(hourStart, entries, hour.IsFree));
        }
        // Heures libres recentes ou a venir, chargees ou non : l'heure qui suit une heure libre reprend a sa fin, sur le secours aussi. Depuis
        // quatre heures : une emission longue peut deborder sur plusieurs heures.
        var lowFree = floor.AddHours(-4);
        var free = await db.LogHours.AsNoTracking()
            .Where(h => h.StationId == station.Id && h.LogListId == LogListDto.MainId && h.IsFree && h.HourStartUtc >= lowFree && h.HourStartUtc < hi)
            .Select(h => h.HourStartUtc).ToListAsync(ct);
        return new SecoursPlan(nowPlaying, result, nowUtc, free.Select(h => DateTime.SpecifyKind(h, DateTimeKind.Utc)).ToList());
    }
}
