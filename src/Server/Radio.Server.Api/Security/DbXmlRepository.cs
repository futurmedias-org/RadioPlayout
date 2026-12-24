using System.Xml.Linq;
using Microsoft.AspNetCore.DataProtection.Repositories;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>
/// Cles de la protection des donnees d'ASP.NET Core (cookie de session de l'administration web, jetons antiforgery, messages flash) gardees
/// en base, table ServerSettings (« dataprotection.key:key-… »), comme le secret des jetons des postes : elles survivent au redemarrage et au
/// remplacement du pod (systeme de fichiers en lecture seule dans le chart) et valent pour toute instance sur la meme base (ADR-0044).
/// Non chiffrees au repos, comme le secret des jetons : la base est deja le coffre du serveur (comptes, mots de passe des sorties).
/// </summary>
internal sealed class DbXmlRepository : IXmlRepository
{
    public const string Prefix = "dataprotection.key:";
    private const int MaxKeyLength = 64;
    private const int MaxValueLength = 2048;
    private readonly Func<RadioDbContext> _db;

    public DbXmlRepository(Func<RadioDbContext> db) => _db = db;

    public IReadOnlyCollection<XElement> GetAllElements()
    {
        using var db = _db();
        return db.ServerSettings.AsNoTracking().Where(s => s.Key.StartsWith(Prefix)).OrderBy(s => s.UpdatedAtUtc).AsEnumerable()
            .Select(s => XElement.Parse(s.Value)).ToList();
    }

    public void StoreElement(XElement element, string friendlyName)
    {
        string key = Prefix + friendlyName;
        if (key.Length > MaxKeyLength) key = key[..MaxKeyLength];
        string value = element.ToString(SaveOptions.DisableFormatting);
        if (value.Length > MaxValueLength) throw new InvalidOperationException($"Clé de protection des données trop longue pour la table ServerSettings ({value.Length} caractères).");
        using var db = _db();
        var row = db.ServerSettings.FirstOrDefault(s => s.Key == key);
        if (row is null) db.ServerSettings.Add(new ServerSettingRow { Key = key, Value = value, UpdatedAtUtc = DateTime.UtcNow });
        else { row.Value = value; row.UpdatedAtUtc = DateTime.UtcNow; }
        db.SaveChanges();
    }
}
