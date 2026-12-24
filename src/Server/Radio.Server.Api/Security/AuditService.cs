using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>Journal d'audit des actions sensibles : ecrit tout de suite (une action d'administration merite une ligne), jamais bloquant pour l'appelant.</summary>
public sealed class AuditService
{
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;

    public AuditService(Func<RadioDbContext> db, ILogger? log = null)
    {
        _db = db;
        _log = log ?? NullLogger.Instance;
    }

    public async Task LogAsync(string user, string action, int? stationId, string? details, string? remote, bool success = true, CancellationToken ct = default)
    {
        _log.LogInformation("Audit {User} {Action} station {Station} {Success} : {Details}", user, action, stationId, success ? "ok" : "REFUSE", details);
        try
        {
            using var db = _db();
            db.Audit.Add(new AuditRow { User = user, Action = action, StationId = stationId, Details = details is { Length: > 2048 } ? details[..2048] : details, RemoteAddress = remote, Success = success });
            await db.SaveChangesAsync(ct);
        }
        catch (Exception ex) { _log.LogWarning("Audit non ecrit ({Action}) : {Error}", action, ex.Message); }
    }

    public Task<List<AuditEntryDto>> QueryAsync(DateTime fromUtc, DateTime toUtc, string? user, int take = 500, CancellationToken ct = default)
        => QueryAsync(fromUtc, toUtc, user, null, null, null, take, ct);

    /// <summary>
    /// Lecture filtree (journal de l'administration web) : periode, compte exact, action (prefixe : « stereotool » couvre « stereotool.licence »),
    /// station, issue (reussie ou refusee) ; plus recent d'abord.
    /// </summary>
    public async Task<List<AuditEntryDto>> QueryAsync(DateTime fromUtc, DateTime toUtc, string? user, string? actionPrefix, int? stationId, bool? success, int take = 500, CancellationToken ct = default)
    {
        using var db = _db();
        var q = db.Audit.AsNoTracking().Where(a => a.AtUtc >= fromUtc && a.AtUtc < toUtc);
        if (!string.IsNullOrEmpty(user)) q = q.Where(a => a.User == user);
        if (!string.IsNullOrEmpty(actionPrefix)) q = q.Where(a => a.Action.StartsWith(actionPrefix));
        if (stationId is { } sid) q = q.Where(a => a.StationId == sid);
        if (success is { } ok) q = q.Where(a => a.Success == ok);
        return await q.OrderByDescending(a => a.AtUtc).ThenByDescending(a => a.Id).Take(Math.Clamp(take, 1, 5000))
            .Select(a => new AuditEntryDto(a.Id, a.AtUtc, a.User, a.Action, a.StationId, a.Details, a.RemoteAddress, a.Success)).ToListAsync(ct);
    }

    /// <summary>Actions presentes dans le journal (liste du filtre), triees.</summary>
    public async Task<List<string>> ActionsAsync(CancellationToken ct = default)
    {
        using var db = _db();
        return await db.Audit.AsNoTracking().Select(a => a.Action).Distinct().OrderBy(a => a).Take(500).ToListAsync(ct);
    }
}
