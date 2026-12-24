using System.Security.Cryptography;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>
/// Comptes de l'API : PBKDF2-SHA256 (210 000 iterations), verification a temps constant, regles de droits (ADR-0059). Toute modification d'un compte passe par <see cref="ChangeAsync"/> : garde anti-escalade, regle du dernier
/// super administrateur, verrou qui tient face aux requetes simultanees, y compris sur plusieurs processus, et texte d'audit avant / apres, jamais de secret.
/// </summary>
public sealed class UserService
{
    private const int Iterations = 210_000;
    private readonly Func<RadioDbContext> _db;

    public UserService(Func<RadioDbContext> db) => _db = db;

    /// <summary>Un compte vient de changer : le cache des droits de ce processus l'oublie tout de suite. Les autres processus le voient a l'expiration de leur cache.</summary>
    public event Action<int>? Changed;

    public static string Hash(string password)
    {
        var salt = RandomNumberGenerator.GetBytes(16);
        var key = Rfc2898DeriveBytes.Pbkdf2(password, salt, Iterations, HashAlgorithmName.SHA256, 32);
        return $"pbkdf2$sha256${Iterations}${Convert.ToBase64String(salt)}${Convert.ToBase64String(key)}";
    }

    public static bool Verify(string password, string stored)
    {
        try
        {
            var parts = stored.Split('$');
            if (parts.Length != 5 || parts[0] != "pbkdf2") return false;
            int iterations = int.Parse(parts[2]);
            var salt = Convert.FromBase64String(parts[3]);
            var expected = Convert.FromBase64String(parts[4]);
            var actual = Rfc2898DeriveBytes.Pbkdf2(password, salt, iterations, HashAlgorithmName.SHA256, expected.Length);
            return CryptographicOperations.FixedTimeEquals(actual, expected);
        }
        catch (Exception) { return false; }
    }

    /// <summary>
    /// Mot de passe d'un compte actif, sans rien ecrire : la connexion n'est faite qu'une fois le second facteur franchi (<see cref="TouchLoginAsync"/>). Null si le compte est inconnu,
    /// desactive ou le mot de passe faux.
    /// </summary>
    public async Task<UserRow?> CheckPasswordAsync(string username, string password, CancellationToken ct = default)
    {
        using var db = _db();
        var user = await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Username == username, ct);
        return user is null || !user.IsEnabled || !Verify(password, user.PasswordHash) ? null : user;
    }

    /// <summary>Note la connexion : date de derniere connexion du compte, relue par <paramref name="user"/>.</summary>
    public async Task TouchLoginAsync(UserRow user, CancellationToken ct = default)
    {
        var now = DateTime.UtcNow;
        using var db = _db();
        await db.Users.Where(u => u.Id == user.Id).ExecuteUpdateAsync(s => s.SetProperty(u => u.LastLoginUtc, now), ct);
        user.LastLoginUtc = now;
    }

    /// <summary>
    /// Efface le second facteur d'un compte, codes de secours compris : il s'enrolera de nouveau a sa prochaine connexion par mot de passe (ADR-0056). Ne coupe aucune session ouverte : un
    /// poste a l'antenne continue. Faux si le compte n'avait rien a effacer ; InvalidOperationException si le compte n'existe pas.
    /// </summary>
    public async Task<bool> ResetTotpAsync(string username, CancellationToken ct = default)
    {
        using var db = _db();
        var user = await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Username == username, ct) ?? throw new InvalidOperationException($"Compte inconnu : {username}");
        int removed = await db.UserTotp.Where(t => t.UserId == user.Id).ExecuteDeleteAsync(ct);
        removed += await db.UserRecoveryCodes.Where(r => r.UserId == user.Id).ExecuteDeleteAsync(ct);
        return removed > 0;
    }

    /// <summary>Etat de la double authentification de tous les comptes, par identifiant de compte ; un compte absent n'a rien de commence.</summary>
    public async Task<Dictionary<int, TotpAccountState>> TotpStatesAsync(CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.UserTotp.AsNoTracking().Select(t => new { t.UserId, t.ConfirmedAtUtc }).ToListAsync(ct);
        var left = await db.UserRecoveryCodes.AsNoTracking().Where(r => r.UsedAtUtc == null).GroupBy(r => r.UserId).Select(g => new { UserId = g.Key, Count = g.Count() }).ToDictionaryAsync(g => g.UserId, g => g.Count, ct);
        return rows.ToDictionary(r => r.UserId, r => new TotpAccountState(r.ConfirmedAtUtc is not null, r.ConfirmedAtUtc is null, r.ConfirmedAtUtc, left.GetValueOrDefault(r.UserId)));
    }

    /// <summary>Cle de la ligne qui sert de verrou aux modifications de comptes.</summary>
    private const string LockKey = "iam.verrou";

    /// <summary>Cree ou met a jour un compte (voir <see cref="ChangeAsync"/>).</summary>
    public async Task<UserDto> UpsertAsync(UserUpsertRequest req, string? actor = null, CancellationToken ct = default) => (await ChangeAsync(req, actor, ct)).User;

    /// <summary>
    /// Cree ou met a jour un compte, en une transaction sous verrou. <paramref name="actor"/> = compte qui agit (API, administration web), relu en base : il doit detenir le droit de ce qu'il change
    /// (<see cref="AccountPermissionException"/>), n'accorde que ce qu'il detient (<see cref="EscalationException"/>) et ne touche ni a ses propres droits ni a sa propre activation. Sans acteur (ligne de commande
    /// du serveur), seule la regle du dernier super administrateur s'applique (InvalidOperationException -> 409 cote API).
    /// </summary>
    public async Task<UserChange> ChangeAsync(UserUpsertRequest req, string? actor = null, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(req.Username) || req.Username.Length > 64) throw new ArgumentException("Nom d'utilisateur obligatoire (64 caractères max).");
        var requestedRules = req.Rules is null ? null : PermissionCatalog.Normalize(req.Rules);
        // Compte cree ou change par une image plus ancienne : repris avant toute decision, sinon ses droits sembleraient vides et le drapeau absent.
        await IamAccounts.MigrateAsync(_db, null, ct);
        await EnsureLockRowAsync(ct);
        using var db = _db();
        // MariaDB : la transaction entiere se rejoue sur une erreur passagere (blocage mutuel), comme toutes les transactions du serveur.
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            db.ChangeTracker.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            await TakeLockAsync(db, ct);

            var actorAccess = actor is null ? AccountAccess.Super : await LoadAccessAsync(db, actor, ct);
            var user = await db.Users.FirstOrDefaultAsync(u => u.Username == req.Username, ct);
            bool creating = user is null;
            var beforeRows = creating ? new List<UserPermissionRow>() : await db.UserPermissions.Where(r => r.UserId == user!.Id).OrderBy(r => r.Id).ToListAsync(ct);
            var beforeRules = beforeRows.Select(IamAccounts.ToDto).ToList();
            bool beforeSuper = user?.IsSuperAdmin ?? false, beforeEnabled = user?.IsEnabled ?? false;
            string beforeDisplay = user?.DisplayName ?? "";

            // Droits voulus : les regles demandees ; sinon les anciens role et stations du raccourci, seulement s'ils changent (un poste de moins de 1.21 renvoie toujours ce qu'il a lu).
            IReadOnlyList<PermissionRuleDto> nextRules = beforeRules;
            bool nextSuper = beforeSuper;
            var legacyStations = (req.AllowedStations ?? Array.Empty<string>()).Select(s => s.Trim().ToUpperInvariant()).Where(s => s.Length > 0).ToList();
            if (requestedRules is not null)
            {
                nextRules = requestedRules;
                nextSuper = req.IsSuperAdmin ?? beforeSuper;
            }
            else if (req.IsSuperAdmin is { } onlyFlag) nextSuper = onlyFlag;
            else if (creating || user!.Role != req.Role || !IamAccounts.Stations(user.AllowedStations).SequenceEqual(legacyStations, StringComparer.OrdinalIgnoreCase))
            {
                nextSuper = LegacyRoles.IsSuperAdmin(req.Role, legacyStations);
                nextRules = nextSuper ? Array.Empty<PermissionRuleDto>() : LegacyRoles.Rules(req.Role, legacyStations);
            }
            // Un super administrateur n'a pas besoin de regles, mais les siennes restent si on les lui donne : retirer le drapeau les rend effectives.
            bool rightsChanged = creating ? nextRules.Count > 0 || nextSuper : nextSuper != beforeSuper || !SameRules(beforeRules, nextRules);
            bool profileChanged = !creating && (beforeEnabled != req.IsEnabled || !string.Equals(beforeDisplay, ResolveDisplay(req), StringComparison.Ordinal));
            bool passwordChanged = !string.IsNullOrEmpty(req.Password);
            bool self = actor is not null && string.Equals(actor, req.Username, StringComparison.OrdinalIgnoreCase);

            if (actor is not null)
            {
                if (self && (rightsChanged || !req.IsEnabled))
                    throw new InvalidOperationException(req.IsEnabled ? "Vous ne pouvez pas changer vos propres droits : demandez-le à un autre compte." : "Vous ne pouvez pas désactiver votre propre compte.");
                if (creating) Need(actorAccess, Perm.ComptesCreer);
                if (profileChanged) Need(actorAccess, Perm.ComptesModifier);
                if (rightsChanged) Need(actorAccess, Perm.ComptesDroits);
                if (passwordChanged && !creating) Need(actorAccess, Perm.ComptesSecurite);
                if (!actorAccess.IsSuperAdmin)
                {
                    var stations = await db.Stations.AsNoTracking().Select(s => s.Code).ToListAsync(ct);
                    if (beforeSuper || nextSuper) throw new EscalationException("Seul un super administrateur peut modifier un super administrateur, ou accorder ce drapeau.");
                    // Prendre un compte plus large par son mot de passe reviendrait a s'accorder ses droits.
                    if (passwordChanged && !creating && !self && ForbiddenGrants(actorAccess, AccountAccess.None, new AccountAccess(true, false, beforeRules), stations).Count > 0)
                        throw new EscalationException("Ce compte détient des droits que vous n'avez pas : vous ne pouvez pas réinitialiser son mot de passe.");
                    var forbidden = ForbiddenGrants(actorAccess, new AccountAccess(true, beforeSuper, beforeRules), new AccountAccess(true, nextSuper, nextRules), stations);
                    if (forbidden.Count > 0)
                        throw new EscalationException("Vous ne pouvez accorder que ce que vous détenez. Refusé : " + string.Join(", ", forbidden.Take(12)) + (forbidden.Count > 12 ? $" et {forbidden.Count - 12} autres" : "") + ".");
                }
            }

            // Dernier super administrateur actif : compte sous le verrou, deux requetes simultanees ne peuvent pas retirer les deux derniers.
            if (!creating && beforeSuper && beforeEnabled && (!nextSuper || !req.IsEnabled) && await db.Users.CountAsync(u => u.IsSuperAdmin && u.IsEnabled && u.Id != user!.Id, ct) == 0)
                throw new InvalidOperationException("Impossible de retirer ce drapeau ou de désactiver le dernier super administrateur actif.");

            if (creating)
            {
                if (string.IsNullOrEmpty(req.Password) || req.Password.Length < 8) throw new ArgumentException("Mot de passe de 8 caractères minimum pour un nouveau compte.");
                user = new UserRow { Username = req.Username.Trim() };
                db.Users.Add(user);
            }
            if (!string.IsNullOrEmpty(req.Password))
            {
                if (req.Password.Length < 8) throw new ArgumentException("Mot de passe de 8 caractères minimum.");
                user!.PasswordHash = Hash(req.Password);
            }
            user!.DisplayName = ResolveDisplay(req);
            user.IsEnabled = req.IsEnabled;
            user.IsSuperAdmin = nextSuper;
            await db.SaveChangesAsync(ct);

            if (rightsChanged || creating)
            {
                if (rightsChanged)
                {
                    db.UserPermissions.RemoveRange(beforeRows);
                    await db.SaveChangesAsync(ct);
                    db.UserPermissions.AddRange(nextRules.Select(r => IamAccounts.ToRow(user.Id, r)));
                }
                // Colonnes historiques : ce que relira une image plus ancienne, jamais plus que les regles.
                var (role, stations) = LegacyRoles.Deduce(new AccountAccess(true, nextSuper, nextRules), await db.Stations.AsNoTracking().Select(s => s.Code).ToListAsync(ct));
                user.Role = role;
                user.AllowedStations = string.Join(',', stations);
                user.IamStamp = IamAccounts.Stamp(user.Role, user.AllowedStations);
                await db.SaveChangesAsync(ct);
            }
            await tx.CommitAsync(ct);
            Changed?.Invoke(user.Id);
            var dto = ToDto(user, nextRules);
            return new UserChange(dto, DescribeChange(user.Username, creating, beforeEnabled, user.IsEnabled, beforeDisplay, user.DisplayName, beforeSuper, nextSuper, beforeRules, nextRules, passwordChanged), rightsChanged);
        });
    }

    private static string ResolveDisplay(UserUpsertRequest req) => string.IsNullOrWhiteSpace(req.DisplayName) ? req.Username : req.DisplayName;

    private static void Need(AccountAccess actor, string permission)
    {
        if (!actor.Can(permission)) throw new AccountPermissionException(permission);
    }

    /// <summary>
    /// Ce que ce changement accorderait de neuf et que l'acteur ne detient pas, par libelle. La comparaison porte sur les droits effectifs, pas sur les lignes : retirer un refus accorde autant qu'ajouter une autorisation, et un
    /// joker vaut tout ce qu'il couvre. Un droit donne pour toutes les stations demande de le detenir partout. Ce que le compte avait deja ne compte pas : modifier le reste d'un compte plus large reste possible.
    /// </summary>
    public static IReadOnlyList<string> ForbiddenGrants(AccountAccess actor, AccountAccess before, AccountAccess after, IEnumerable<string> stations)
    {
        var scopes = new List<string?> { null };
        foreach (string station in stations.Concat(before.Rules.Concat(after.Rules).Concat(actor.Rules).Where(r => r.Station is not null).Select(r => r.Station!)).Select(s => s.ToUpperInvariant()).Distinct())
            scopes.Add(station);
        var applications = before.Rules.Concat(after.Rules).Concat(actor.Rules).Select(r => r.Pattern).Where(p => p.StartsWith(PermissionCatalog.ApplicationsPrefix, StringComparison.Ordinal)).Distinct().ToList();
        var forbidden = new List<string>();
        var serverOnly = new List<string?> { null };
        foreach (var (code, serverWide) in PermissionCatalog.All.Select(p => (p.Code, p.Scope == PermissionScope.Server)).Concat(applications.Select(a => (a, true))))
        {
            bool refused = (serverWide ? serverOnly : scopes).Any(scope => after.Can(code, scope) && !before.Can(code, scope) && !actor.HoldsForGrant(code, scope));
            if (refused) forbidden.Add(code.EndsWith(".*", StringComparison.Ordinal) ? "toutes les applications" : PermissionCatalog.LabelOf(code));
        }
        return forbidden;
    }

    /// <summary>Droits d'un compte relus en base, pour une decision : jamais depuis un cache.</summary>
    private static async Task<AccountAccess> LoadAccessAsync(RadioDbContext db, string username, CancellationToken ct)
    {
        string wanted = username.ToLowerInvariant();
        var row = await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Username.ToLower() == wanted, ct);
        return row is null ? AccountAccess.None : IamAccounts.Access(row, await IamAccounts.RulesAsync(db, row.Id, ct));
    }

    /// <summary>Droits d'un compte relus en base, par son nom ; aucun s'il n'existe pas.</summary>
    public async Task<AccountAccess> AccessOfAsync(string username, CancellationToken ct = default)
    {
        using var db = _db();
        return await LoadAccessAsync(db, username, ct);
    }

    private static bool SameRules(IReadOnlyList<PermissionRuleDto> a, IReadOnlyList<PermissionRuleDto> b)
        => a.Select(PermissionCatalog.Text).OrderBy(t => t, StringComparer.Ordinal).SequenceEqual(b.Select(PermissionCatalog.Text).OrderBy(t => t, StringComparer.Ordinal), StringComparer.Ordinal);

    /// <summary>La ligne du verrou existe : creee a part de la transaction, deux processus au tout premier demarrage ne se bloquent pas.</summary>
    private async Task EnsureLockRowAsync(CancellationToken ct)
    {
        using var db = _db();
        if (await db.ServerSettings.AsNoTracking().AnyAsync(s => s.Key == LockKey, ct)) return;
        try
        {
            db.ServerSettings.Add(new ServerSettingRow { Key = LockKey, Value = "" });
            await db.SaveChangesAsync(ct);
        }
        catch (DbUpdateException) { /* un autre processus vient de la creer */ }
    }

    /// <summary>
    /// Prend le verrou des comptes jusqu'a la fin de la transaction : une ecriture sur une ligne fixe. MariaDB pose un verrou de ligne, SQLite le verrou d'ecriture ; le suivant attend. Pas de lecture avant : elle verrait un etat perime.
    /// </summary>
    private static Task TakeLockAsync(RadioDbContext db, CancellationToken ct)
    {
        var now = DateTime.UtcNow;
        return db.ServerSettings.Where(s => s.Key == LockKey).ExecuteUpdateAsync(s => s.SetProperty(x => x.UpdatedAtUtc, now), ct);
    }

    /// <summary>Texte d'audit : ce qui etait avant, ce qui est apres (l'appelant ecrit qui). Jamais de mot de passe, seulement le fait qu'il a change.</summary>
    private static string DescribeChange(string username, bool creating, bool beforeEnabled, bool afterEnabled, string beforeDisplay, string afterDisplay, bool beforeSuper, bool afterSuper,
        IReadOnlyList<PermissionRuleDto> before, IReadOnlyList<PermissionRuleDto> after, bool passwordChanged)
    {
        var parts = new List<string>();
        if (creating) parts.Add("création");
        if (!creating && beforeDisplay != afterDisplay) parts.Add($"nom : « {beforeDisplay} » → « {afterDisplay} »");
        if (!creating && beforeEnabled != afterEnabled) parts.Add(afterEnabled ? "désactivé → actif" : "actif → désactivé");
        if (beforeSuper != afterSuper) parts.Add(afterSuper ? "super administrateur : non → oui" : "super administrateur : oui → non");
        var oldTexts = before.Select(PermissionCatalog.Text).ToHashSet(StringComparer.Ordinal);
        var newTexts = after.Select(PermissionCatalog.Text).ToHashSet(StringComparer.Ordinal);
        var added = newTexts.Except(oldTexts).OrderBy(t => t, StringComparer.Ordinal).ToList();
        var removed = oldTexts.Except(newTexts).OrderBy(t => t, StringComparer.Ordinal).ToList();
        if (added.Count > 0 || removed.Count > 0)
        {
            parts.Add($"règles : {before.Count} → {after.Count}");
            if (added.Count > 0) parts.Add("ajoutées : " + string.Join(", ", added));
            if (removed.Count > 0) parts.Add("retirées : " + string.Join(", ", removed));
        }
        if (passwordChanged) parts.Add("mot de passe modifié");
        return username + (parts.Count == 0 ? " : aucun changement" : " : " + string.Join(" ; ", parts));
    }

    /// <summary>
    /// Change le mot de passe d'un compte apres verification de l'actuel (« Mon compte » de l'administration web, ADR-0044). Mot de passe
    /// actuel faux ou nouveau trop court : ArgumentException ; compte inconnu ou desactive : InvalidOperationException.
    /// </summary>
    public async Task ChangePasswordAsync(int userId, string currentPassword, string newPassword, CancellationToken ct = default)
    {
        if (string.IsNullOrEmpty(newPassword) || newPassword.Length < 8) throw new ArgumentException("Nouveau mot de passe de 8 caractères minimum.");
        if (newPassword.Length > MaxPasswordLength) throw new ArgumentException($"Mot de passe de {MaxPasswordLength} caractères au plus.");
        using var db = _db();
        var user = await db.Users.FirstOrDefaultAsync(u => u.Id == userId, ct) ?? throw new InvalidOperationException("Compte inconnu.");
        if (!user.IsEnabled) throw new InvalidOperationException("Compte désactivé.");
        if (!Verify(currentPassword ?? "", user.PasswordHash)) throw new ArgumentException("Mot de passe actuel incorrect.");
        if (Verify(newPassword, user.PasswordHash)) throw new ArgumentException("Le nouveau mot de passe doit être différent de l'actuel.");
        user.PasswordHash = Hash(newPassword);
        await db.SaveChangesAsync(ct);
    }

    /// <summary>Longueur maximale acceptee par les formulaires de l'administration web (PBKDF2 sur un texte demesure = deni de service).</summary>
    public const int MaxPasswordLength = 256;

    public async Task<List<UserDto>> ListAsync(CancellationToken ct = default)
    {
        using var db = _db();
        var rules = await IamAccounts.AllRulesAsync(db, ct);
        return (await db.Users.AsNoTracking().OrderBy(u => u.Username).ToListAsync(ct))
            .Select(u => ToDto(u, rules.TryGetValue(u.Id, out var mine) ? mine.Select(IamAccounts.ToDto).ToList() : Array.Empty<PermissionRuleDto>())).ToList();
    }

    /// <summary>Le compte tel que le voit un poste : ses regles relues en base.</summary>
    public async Task<UserDto> DtoAsync(UserRow user, CancellationToken ct = default)
    {
        using var db = _db();
        return ToDto(user, (await IamAccounts.RulesAsync(db, user.Id, ct)).Select(IamAccounts.ToDto).ToList());
    }

    /// <summary>Droits d'un compte relus en base, pour une decision : jamais depuis un cache.</summary>
    public async Task<AccountAccess> AccessOfAsync(int userId, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Id == userId, ct);
        return row is null ? AccountAccess.None : IamAccounts.Access(row, await IamAccounts.RulesAsync(db, row.Id, ct));
    }

    public async Task<UserRow?> GetAsync(int id, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Id == id, ct);
    }

    /// <summary>Supprime un compte : ni le sien, ni le dernier super administrateur actif (InvalidOperationException -> 409), ni un super administrateur quand on n'en est pas un, sous le verrou des comptes.</summary>
    public async Task<bool> DeleteAsync(string username, string? actor = null, CancellationToken ct = default)
    {
        await IamAccounts.MigrateAsync(_db, null, ct);
        await EnsureLockRowAsync(ct);
        using var db = _db();
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            db.ChangeTracker.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            await TakeLockAsync(db, ct);
            var user = await db.Users.FirstOrDefaultAsync(u => u.Username == username, ct);
            if (user is null) return false;
            if (actor is not null)
            {
                if (string.Equals(actor, user.Username, StringComparison.OrdinalIgnoreCase)) throw new InvalidOperationException("Vous ne pouvez pas supprimer votre propre compte.");
                var access = await LoadAccessAsync(db, actor, ct);
                Need(access, Perm.ComptesSupprimer);
                if (user.IsSuperAdmin && !access.IsSuperAdmin) throw new EscalationException("Seul un super administrateur peut supprimer un super administrateur.");
            }
            if (user.IsSuperAdmin && user.IsEnabled && await db.Users.CountAsync(u => u.IsSuperAdmin && u.IsEnabled && u.Id != user.Id, ct) == 0)
                throw new InvalidOperationException("Impossible de supprimer le dernier super administrateur actif.");
            db.Users.Remove(user);
            await db.SaveChangesAsync(ct);
            await tx.CommitAsync(ct);
            Changed?.Invoke(user.Id);
            return true;
        });
    }

    public async Task<int> CountAsync(CancellationToken ct = default)
    {
        using var db = _db();
        return await db.Users.CountAsync(ct);
    }

    public static UserDto ToDto(UserRow u, IReadOnlyList<PermissionRuleDto> rules) => new(u.Id, u.Username, u.DisplayName, u.Role, u.IsEnabled, IamAccounts.Stations(u.AllowedStations), u.LastLoginUtc, u.IsSuperAdmin, rules);

    /// <summary>Genere un mot de passe lisible (premier administrateur).</summary>
    public static string GeneratePassword(int length = 14)
    {
        const string alphabet = "abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        var sb = new StringBuilder();
        foreach (var b in RandomNumberGenerator.GetBytes(length)) sb.Append(alphabet[b % alphabet.Length]);
        return sb.ToString();
    }
}

/// <summary>Resultat d'une modification de compte : le compte, le texte d'audit (avant, apres, sans secret), et si ses droits ont change.</summary>
public sealed record UserChange(UserDto User, string Summary, bool RightsChanged);

/// <summary>L'acteur n'a pas le droit de faire cette modification de compte (-> 403 permission_denied).</summary>
public sealed class AccountPermissionException : Exception
{
    public AccountPermissionException(string permission) : base($"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(permission)} ».") => Permission = permission;
    public string Permission { get; }
}

/// <summary>L'acteur accorderait ce qu'il ne detient pas, ou touche a un super administrateur sans en etre un (-> 403).</summary>
public sealed class EscalationException : Exception
{
    public EscalationException(string message) : base(message) { }
}
