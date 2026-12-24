using System.Security.Cryptography;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>
/// Passage des comptes aux regles (ADR-0059). Chaque compte recoit des regles qui donnent exactement les droits de son ancien role sur ses stations ; un ancien administrateur sans restriction de
/// station devient super administrateur. Rien n'est efface : les colonnes Role et AllowedStations restent, un retour arriere de l'image et le flux de secours les relisent.
/// <para>
/// L'empreinte <see cref="UserRow.IamStamp"/> dit si les regles sont a jour des colonnes historiques. Absente ou differente : une image plus ancienne a cree ou modifie ce compte depuis, et c'est elle qui a raison ;
/// ses regles sont refaites. Identique : les regles sont gardees telles quelles, un refus pose a la main compris. L'operation est idempotente et s'execute a chaque demarrage.
/// </para>
/// </summary>
public static class IamAccounts
{
    /// <summary>Compte inscrit au journal comme auteur de la migration.</summary>
    public const string SystemActor = "système";
    public const string AuditAction = "iam.migration";

    /// <summary>Empreinte des deux colonnes historiques.</summary>
    public static string Stamp(UserRole role, string? allowedStations)
        => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(((int)role).ToString(System.Globalization.CultureInfo.InvariantCulture) + "|" + (allowedStations ?? "")))).ToLowerInvariant()[..32];

    public static bool IsCurrent(UserRow user) => user.IamStamp == Stamp(user.Role, user.AllowedStations);

    public static IReadOnlyList<string> Stations(string? csv) => (csv ?? "").Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);

    public static PermissionRuleDto ToDto(UserPermissionRow row) => new(row.Pattern, row.Station.Length == 0 ? null : row.Station, row.Deny);

    public static UserPermissionRow ToRow(int userId, PermissionRuleDto rule) => new() { UserId = userId, Pattern = rule.Pattern, Station = rule.Station ?? "", Deny = rule.Deny };

    /// <summary>Les droits d'un compte, a partir de sa ligne et de ses regles. Compte absent : aucun droit.</summary>
    public static AccountAccess Access(UserRow? user, IEnumerable<UserPermissionRow> rows)
        => user is null ? AccountAccess.None : new AccountAccess(user.IsEnabled, user.IsSuperAdmin, rows.Select(ToDto).ToList());

    /// <summary>Lit les regles d'un compte (une requete sur un index).</summary>
    public static async Task<List<UserPermissionRow>> RulesAsync(RadioDbContext db, int userId, CancellationToken ct = default)
        => await db.UserPermissions.AsNoTracking().Where(r => r.UserId == userId).OrderBy(r => r.Id).ToListAsync(ct);

    /// <summary>Les regles de tous les comptes, par compte.</summary>
    public static async Task<Dictionary<int, List<UserPermissionRow>>> AllRulesAsync(RadioDbContext db, CancellationToken ct = default)
        => (await db.UserPermissions.AsNoTracking().OrderBy(r => r.Id).ToListAsync(ct)).GroupBy(r => r.UserId).ToDictionary(g => g.Key, g => g.ToList());

    /// <summary>Migre les comptes dont les regles ne sont pas a jour des colonnes historiques ; rend leur nombre. Sans effet sur les autres.</summary>
    public static async Task<int> MigrateAsync(Func<RadioDbContext> factory, ILogger? log = null, CancellationToken ct = default)
    {
        List<int> stale;
        using (var db = factory())
            stale = (await db.Users.AsNoTracking().Select(u => new { u.Id, u.Role, u.AllowedStations, u.IamStamp }).ToListAsync(ct))
                .Where(u => u.IamStamp != Stamp(u.Role, u.AllowedStations)).Select(u => u.Id).ToList();
        int done = 0;
        foreach (int id in stale)
            if (await MigrateOneAsync(factory, id, log, ct)) done++;
        if (done > 0) log?.LogInformation("Droits par compte : {Count} compte(s) repris de leur ancien role", done);
        using (var db = factory())
            if (stale.Count > 0 && !await db.Users.AnyAsync(u => u.IsSuperAdmin && u.IsEnabled, ct))
                log?.LogWarning("Droits par compte : aucun super administrateur actif sur ce serveur. Pour en designer un : radio-server user set <compte> --super");
        return done;
    }

    /// <summary>
    /// Refait les regles d'un compte depuis ses colonnes historiques, en une transaction. Vrai si le compte a ete repris ; deux processus en meme temps : un seul ecrit, l'autre voit l'empreinte a jour.
    /// </summary>
    public static async Task<bool> MigrateOneAsync(Func<RadioDbContext> factory, int userId, ILogger? log = null, CancellationToken ct = default)
    {
        try
        {
            using var db = factory();
            return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
            {
                db.ChangeTracker.Clear();
                await using var tx = await db.Database.BeginTransactionAsync(ct);
                var user = await db.Users.FirstOrDefaultAsync(u => u.Id == userId, ct);
                if (user is null || IsCurrent(user)) return false;
                var stations = Stations(user.AllowedStations);
                bool super = LegacyRoles.IsSuperAdmin(user.Role, stations);
                var rules = super ? Array.Empty<PermissionRuleDto>() : LegacyRoles.Rules(user.Role, stations);
                await db.UserPermissions.Where(r => r.UserId == userId).ExecuteDeleteAsync(ct);
                db.UserPermissions.AddRange(rules.Select(r => ToRow(userId, r)));
                user.IsSuperAdmin = super;
                user.IamStamp = Stamp(user.Role, user.AllowedStations);
                db.Audit.Add(new AuditRow
                {
                    User = SystemActor,
                    Action = AuditAction,
                    Details = $"{user.Username} : ancien rôle {user.Role}, stations {(stations.Count == 0 ? "toutes" : string.Join(",", stations))} → {(super ? "super administrateur" : $"{rules.Count} règle(s)")}",
                });
                await db.SaveChangesAsync(ct);
                await tx.CommitAsync(ct);
                return true;
            });
        }
        catch (DbUpdateException ex)
        {
            // Un autre processus vient de reprendre ce compte (index unique) : il le relira a jour.
            log?.LogDebug("Droits par compte : reprise du compte {User} deja faite ailleurs ({Error})", userId, ex.GetType().Name);
            return false;
        }
    }
}
