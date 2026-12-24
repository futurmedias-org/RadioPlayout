using Microsoft.EntityFrameworkCore;
using Radio.Automation.Cartwall;
using Radio.Server.Data;

namespace Radio.Server.Core;

/// <summary>Disposition du cartwall par station, en base (une ligne JSON versionnee). Backend de l'API du jalon 11.</summary>
public sealed class CartwallService
{
    private readonly Func<RadioDbContext> _db;

    public CartwallService(Func<RadioDbContext> db) => _db = db;

    /// <summary>Retourne la disposition de la station, ou une disposition par defaut (2 pages 4x3) si aucune n'est enregistree.</summary>
    public async Task<CartwallLayout> GetAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.CartwallLayouts.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct);
        if (row is null) return CartwallLayout.Default();
        try { return CartwallLayout.FromJson(row.Json); }
        catch (Exception) { return CartwallLayout.Default(); } // JSON corrompu : on ne bloque pas le studio
    }

    public async Task SaveAsync(int stationId, CartwallLayout layout, string? updatedBy = null, CancellationToken ct = default)
    {
        string json = layout.ToJson();
        CartwallLayout.FromJson(json); // valide avant d'ecrire
        using var db = _db();
        var row = await db.CartwallLayouts.FirstOrDefaultAsync(r => r.StationId == stationId, ct);
        if (row is null) { row = new CartwallLayoutRow { StationId = stationId }; db.CartwallLayouts.Add(row); }
        row.Json = json;
        row.UpdatedAtUtc = DateTime.UtcNow;
        row.UpdatedBy = updatedBy;
        await db.SaveChangesAsync(ct);
    }
}
