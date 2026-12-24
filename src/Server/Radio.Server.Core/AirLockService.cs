using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core;

/// <summary>
/// Verrou de diffusion par station, en base, avec bail. Un seul detenteur a la fois : le serveur ou un
/// client en studio local. Les ecritures sont protegees par un jeton de concurrence (RowVersion) :
/// deux pretendants simultanes ne peuvent pas gagner tous les deux.
/// </summary>
public sealed class AirLockService
{
    private readonly Func<RadioDbContext> _db;
    private readonly IClock _clock;
    private readonly ILogger _log;

    public AirLockService(Func<RadioDbContext> db, IClock? clock = null, ILogger? log = null)
    {
        _db = db;
        _clock = clock ?? SystemClock.Instance;
        _log = log ?? NullLogger.Instance;
    }

    public async Task<AirLockDto> GetAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.AirLocks.AsNoTracking().FirstOrDefaultAsync(l => l.StationId == stationId, ct);
        return ToDto(stationId, row);
    }

    /// <summary>Tente de prendre le verrou. Refuse si un autre detenteur a un bail valide, sauf prise forcee (admin, auditee).</summary>
    public async Task<LockResult> TryAcquireAsync(int stationId, string holderId, string holderName, LockHolderKind kind, TimeSpan lease, bool force = false, CancellationToken ct = default)
    {
        var now = _clock.UtcNow;
        for (int attempt = 0; attempt < 3; attempt++)
        {
            using var db = _db();
            var row = await db.AirLocks.FirstOrDefaultAsync(l => l.StationId == stationId, ct);
            if (row is null)
            {
                row = new AirLock { StationId = stationId };
                db.AirLocks.Add(row);
            }
            bool heldByOther = row.HolderKind != 0 && row.HolderId != holderId && row.LeaseUntilUtc is { } until && until > now;
            // Le serveur est le detenteur par defaut : un studio peut toujours lui prendre l'antenne (il passe en veille chaude).
            // Prendre l'antenne a un AUTRE studio exige la prise forcee (admin, auditee).
            bool serverYields = heldByOther && row.HolderKind == (int)LockHolderKind.Server && kind == LockHolderKind.Client;
            if (heldByOther && !force && !serverYields)
                return new LockResult(false, ToDto(stationId, row), null, $"Antenne tenue par {row.HolderName} jusqu'à {row.LeaseUntilUtc:HH:mm:ss} UTC");

            if (force && heldByOther && !serverYields)
                _log.LogWarning("Prise forcee de l'antenne {Station} par {Holder} (detenteur precedent : {Previous})", stationId, holderName, row.HolderName);

            bool sameHolder = row.HolderId == holderId && row.HolderKind == (int)kind;
            row.HolderKind = (int)kind;
            row.HolderId = holderId;
            row.HolderName = holderName;
            row.Token = sameHolder && row.Token != Guid.Empty ? row.Token : Guid.NewGuid();
            row.AcquiredAtUtc = sameHolder ? row.AcquiredAtUtc ?? now : now;
            row.LeaseUntilUtc = now + lease;
            row.Forced = force && heldByOther && !serverYields;
            row.RowVersion++;
            try
            {
                await db.SaveChangesAsync(ct);
                return new LockResult(true, ToDto(stationId, row), row.Token, null);
            }
            catch (DbUpdateConcurrencyException)
            {
                // Quelqu'un d'autre a ecrit entre temps : on relit et on retente.
                await Task.Delay(50 * (attempt + 1), ct);
            }
            catch (DbUpdateException) when (attempt == 0)
            {
                await Task.Delay(50, ct); // insertion concurrente de la ligne
            }
        }
        return new LockResult(false, await GetAsync(stationId, ct), null, "Conflit d'écriture répété sur le verrou");
    }

    /// <summary>Renouvelle le bail. Echoue si le verrou a change de main : detenteur et jeton verifies par la base dans l'ecriture, sans lecture avant.</summary>
    public async Task<bool> RenewAsync(int stationId, string holderId, Guid token, TimeSpan lease, CancellationToken ct = default)
    {
        using var db = _db();
        DateTime? until = _clock.UtcNow + lease;
        int updated = await db.AirLocks.Where(l => l.StationId == stationId && l.HolderId == holderId && l.Token == token)
            .ExecuteUpdateAsync(s => s.SetProperty(l => l.LeaseUntilUtc, until).SetProperty(l => l.RowVersion, l => l.RowVersion + 1), ct);
        return updated == 1;
    }

    /// <summary>Ce poste tient-il encore ce bail, avec ce jeton ? Lecture seule : un poste a l'antenne dont le droit vient d'etre retire reste servi tant qu'il la tient (ADR-0059).</summary>
    public async Task<bool> IsHeldByAsync(int stationId, string holderId, Guid token, CancellationToken ct = default)
    {
        using var db = _db();
        var now = _clock.UtcNow;
        return await db.AirLocks.AsNoTracking().AnyAsync(l => l.StationId == stationId && l.HolderId == holderId && l.Token == token && l.LeaseUntilUtc > now, ct);
    }

    public async Task<bool> ReleaseAsync(int stationId, string holderId, Guid token, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.AirLocks.FirstOrDefaultAsync(l => l.StationId == stationId, ct);
        if (row is null || row.HolderId != holderId || row.Token != token) return false;
        row.HolderKind = 0; row.HolderId = null; row.HolderName = null; row.LeaseUntilUtc = null; row.Forced = false; row.Token = Guid.Empty;
        row.RowVersion++;
        try { await db.SaveChangesAsync(ct); return true; }
        catch (DbUpdateConcurrencyException) { return false; }
    }

    private AirLockDto ToDto(int stationId, AirLock? row)
    {
        if (row is null || row.HolderKind == 0) return AirLockDto.Free(stationId);
        var dto = new AirLockDto(stationId, (LockHolderKind)row.HolderKind, row.HolderId, row.HolderName, row.LeaseUntilUtc, row.Forced);
        return dto;
    }
}
