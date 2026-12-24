using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Verrou de generation par station (complement ADR-0011 du 2026-09-30) : une seule generation a la fois, qu'elle vienne d'un poste (API),
/// de la ligne de commande (autre processus) ou de la generation automatique de la nuit. Une ligne de la table des reglages serveur
/// (« scheduling.generationLock:&lt;id station&gt; ») est creee a la prise — la cle primaire refuse une seconde creation — et supprimee a
/// la liberation ; un bail d'une heure libere le verrou d'un processus arrete en pleine generation.
/// </summary>
public static class GenerationLock
{
    /// <summary>Bail : au-dela, un verrou oublie (processus arrete) est repris.</summary>
    public static readonly TimeSpan Lease = TimeSpan.FromHours(1);

    public static string Key(int stationId) => "scheduling.generationLock:" + stationId.ToString(CultureInfo.InvariantCulture);

    /// <summary>
    /// Prend le verrou en attendant au plus <paramref name="wait"/> (nouvel essai toutes les 250 ms) ; <see cref="GenerationBusyException"/>
    /// s'il est toujours tenu, avec qui le tient et depuis quand.
    /// </summary>
    public static async Task<GenerationLease> AcquireAsync(Func<RadioDbContext> db, int stationId, string holder, TimeSpan wait, CancellationToken ct = default)
    {
        var deadline = DateTime.UtcNow + wait;
        while (true)
        {
            var (lease, held) = await TryAcquireAsync(db, stationId, holder, DateTime.UtcNow, ct);
            if (lease is not null) return lease;
            if (DateTime.UtcNow >= deadline)
                throw new GenerationBusyException($"Une génération est déjà en cours pour cette station ({held}) : réessayez quand elle sera terminée.");
            await Task.Delay(TimeSpan.FromMilliseconds(250), ct);
        }
    }

    /// <summary>Une tentative : le bail pris, ou qui tient le verrou (« automatique depuis 03:30:02 UTC »).</summary>
    public static async Task<(GenerationLease? Lease, string? HeldBy)> TryAcquireAsync(Func<RadioDbContext> db, int stationId, string holder, DateTime nowUtc, CancellationToken ct = default)
    {
        string key = Key(stationId);
        string clean = holder.Replace('|', '/');
        string value = string.Join('|', clean, nowUtc.ToString("O", CultureInfo.InvariantCulture), nowUtc.Add(Lease).ToString("O", CultureInfo.InvariantCulture), Guid.NewGuid().ToString("N"));
        for (int attempt = 0; attempt < 3; attempt++)
        {
            using var ctx = db();
            var row = await ctx.ServerSettings.AsNoTracking().FirstOrDefaultAsync(s => s.Key == key, ct);
            if (row is not null)
            {
                var (who, since, until) = Parse(row.Value);
                if (until > nowUtc) return (null, $"{who} depuis {since:HH:mm:ss} UTC");
                // Bail expire : retire seulement s'il n'a pas change entre-temps, puis nouvel essai.
                await ctx.ServerSettings.Where(s => s.Key == key && s.Value == row.Value).ExecuteDeleteAsync(ct);
                continue;
            }
            ctx.ServerSettings.Add(new ServerSettingRow { Key = key, Value = value, UpdatedAtUtc = nowUtc });
            try
            {
                await ctx.SaveChangesAsync(ct);
                return (new GenerationLease(db, key, value), null);
            }
            catch (DbUpdateException) { } // creation concurrente : relire
        }
        return (null, "une autre génération");
    }

    private static (string Who, DateTime Since, DateTime Until) Parse(string value)
    {
        var parts = value.Split('|');
        static DateTime At(string s) => DateTime.TryParse(s, CultureInfo.InvariantCulture, DateTimeStyles.AdjustToUniversal | DateTimeStyles.AssumeUniversal, out var d) ? d : DateTime.MinValue;
        return (parts.Length > 0 && parts[0].Length > 0 ? parts[0] : "génération", parts.Length > 1 ? At(parts[1]) : DateTime.MinValue, parts.Length > 2 ? At(parts[2]) : DateTime.MinValue);
    }
}

/// <summary>Verrou de generation tenu : le liberer (Dispose) supprime la ligne, seulement si c'est toujours la sienne.</summary>
public sealed class GenerationLease : IAsyncDisposable
{
    private readonly Func<RadioDbContext> _db;
    private readonly string _key, _value;
    private bool _released;

    internal GenerationLease(Func<RadioDbContext> db, string key, string value) { _db = db; _key = key; _value = value; }

    public async ValueTask DisposeAsync()
    {
        if (_released) return;
        _released = true;
        try
        {
            using var ctx = _db();
            await ctx.ServerSettings.Where(s => s.Key == _key && s.Value == _value).ExecuteDeleteAsync();
        }
        catch (Exception) { } // base injoignable : le bail expirera de lui-meme
    }
}
