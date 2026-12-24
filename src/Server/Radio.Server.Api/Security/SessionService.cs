using System.Collections.Concurrent;
using System.Globalization;
using System.Security.Claims;
using System.Security.Cryptography;
using System.Text;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Server.Api.Admin;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>Etat de la session d'un jeton porteur, vu par une requete (contrat 1.23).</summary>
public enum SessionState
{
    /// <summary>Pas un jeton de poste (session de l'administration web, ticket) : rien a appliquer.</summary>
    None,
    /// <summary>Session vivante, code du telephone a jour (ou pas exige).</summary>
    Active,
    /// <summary>Le code du telephone est redemande : la session ne garde que ses lectures et l'antenne qu'elle tient.</summary>
    CodeDue,
    /// <summary>Session terminee (« Se déconnecter ») : plus aucun droit.</summary>
    Ended,
}

/// <summary>Reprise d'une session « Rester connecté » (POST /api/auth/resume).</summary>
public enum ResumeOutcome
{
    /// <summary>La session reprend.</summary>
    Resumed,
    /// <summary>Le code du telephone est du : la session ne reprend qu'avec lui.</summary>
    CodeRequired,
    /// <summary>Jeton inconnu, illisible ou expire, session terminee, compte desactive, mot de passe change : il faut le mot de passe.</summary>
    Ended,
}

/// <summary>Ce que donne un jeton de renouvellement presente : la session et son compte quand il reste valable, la raison sinon (audit, jamais le jeton).</summary>
public sealed record ResumeCheck(ResumeOutcome Outcome, ApiSessionRow? Session, UserRow? User, string Why);

/// <summary>
/// Sessions des postes (contrat 1.23, complement ADR-0056 du 2026-11-07). Chaque connexion ouvre une session nommee dans ses jetons porteurs (« sid ») ; elle porte l'instant du dernier code du
/// telephone, le jeton de renouvellement d'une session « Rester connecté » (son empreinte seulement) et sa fin. Le jeton porteur reste sans etat : l'etat d'une session se relit en base au plus
/// une fois par <see cref="CacheTtl"/> et par session, et tout de suite dans ce processus apres un code ou une deconnexion. Base injoignable : le dernier etat connu vaut, sinon la session
/// est vivante ; l'antenne ne depend jamais de la base.
/// <para>
/// Code redemande (<see cref="Reverify"/>, RADIO_TOTP_REVERIFY) : passe l'echeance, la session n'est ni coupee ni expiree ; ses droits se reduisent aux lectures (<see cref="Radio.Contracts.Perm.KeptWhileCodeDue"/>)
/// et l'antenne qu'elle tient continue par son bail (<see cref="AccessService"/>). Le code la rend entiere (POST /api/auth/totp/session).
/// </para>
/// </summary>
public sealed class SessionService
{
    /// <summary>Champ du jeton porteur qui nomme la session.</summary>
    public const string SessionClaim = "sid";
    /// <summary>Emission du jeton porteur (secondes Unix) : l'echeance du code d'un jeton sans session (serveur precedent) se compte depuis elle.</summary>
    public const string IssuedClaim = "iat";

    /// <summary>Code redemande toutes les 2 heures par defaut (« radio-server run », RADIO_TOTP_REVERIFY).</summary>
    public static readonly TimeSpan DefaultReverify = TimeSpan.FromHours(2);
    public static readonly TimeSpan MinReverify = TimeSpan.FromMinutes(5);
    public static readonly TimeSpan MaxReverify = TimeSpan.FromDays(7);
    /// <summary>Un poste « Rester connecté » arrete plus de 30 jours redemande le mot de passe (RADIO_SESSION_REMEMBER) ; chaque reprise repousse l'echeance.</summary>
    public static readonly TimeSpan DefaultRemember = TimeSpan.FromDays(30);
    public static readonly TimeSpan MinRemember = TimeSpan.FromHours(1);
    public static readonly TimeSpan MaxRemember = TimeSpan.FromDays(366);
    /// <summary>Un etat de session lu en base vaut ce temps dans un autre processus que celui qui l'a change.</summary>
    public static readonly TimeSpan CacheTtl = TimeSpan.FromSeconds(30);
    /// <summary>Une session terminee, ou sans renouvellement et inutilisee, quitte la base passe ce delai : ses jetons porteurs sont expires depuis longtemps.</summary>
    public static readonly TimeSpan Retention = TimeSpan.FromDays(14);

    private const string RenewalPrefix = "rs1";
    private readonly Func<RadioDbContext> _db;
    private readonly Func<bool> _codeRequired;
    private readonly Func<DateTime> _now;
    private readonly ILogger _log;
    private readonly ConcurrentDictionary<string, Entry> _cache = new(StringComparer.Ordinal);

    /// <summary>Etat d'une session lu en base : <see cref="Exists"/> faux pour un « sid » inconnu (base restauree, ligne nettoyee).</summary>
    private sealed record Entry(bool Exists, bool Ended, DateTime? CodeSinceUtc, DateTime ReadAtUtc);

    /// <param name="codeRequired">La double authentification est exigee (RADIO_TOTP) : sans elle, aucun code n'est redemande.</param>
    /// <param name="reverify">Intervalle du code redemande ; null : jamais (le code ne se donne qu'a la connexion, comme en 1.20).</param>
    /// <param name="remember">Duree d'une session « Rester connecté » sans reprise ; null : refusee sur ce serveur (aucun jeton de renouvellement, ceux qui existent ne valent plus).</param>
    public SessionService(Func<RadioDbContext> db, Func<bool> codeRequired, TimeSpan? reverify, TimeSpan? remember, Func<DateTime>? utcNow = null, ILogger? log = null)
    {
        _db = db;
        _codeRequired = codeRequired;
        Reverify = reverify;
        Remember = remember;
        _now = utcNow ?? (() => DateTime.UtcNow);
        _log = log ?? NullLogger.Instance;
    }

    public TimeSpan? Reverify { get; }
    public TimeSpan? Remember { get; }

    /// <summary>Le code est redemande sur ce serveur : double authentification exigee et intervalle fixe.</summary>
    public bool ReverifyApplies => Reverify is not null && _codeRequired();

    /// <summary>Intervalle en minutes, pour l'ecran du poste ; null quand rien n'est redemande.</summary>
    public int? ReverifyMinutes => ReverifyApplies ? (int)Math.Round(Reverify!.Value.TotalMinutes) : null;

    /// <summary>
    /// Duree d'un reglage : « 2h », « 90m », « 30d » (ou « 30j ») ; vide : <paramref name="default"/> ; « off » ou « 0 » : null (eteint). Hors des bornes ou illisible : le demarrage
    /// s'arrete, une faute de frappe ne doit ni ouvrir ni fermer un serveur en silence.
    /// </summary>
    public static TimeSpan? ParseDuration(string? value, TimeSpan @default, TimeSpan min, TimeSpan max, string name)
    {
        string v = (value ?? "").Trim().ToLowerInvariant();
        if (v.Length == 0) return @default;
        if (v is "off" or "0") return null;
        if (v.Length >= 2 && int.TryParse(v[..^1].Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out int n) && n > 0)
        {
            TimeSpan? d = v[^1] switch { 'm' => TimeSpan.FromMinutes(n), 'h' => TimeSpan.FromHours(n), 'd' or 'j' => TimeSpan.FromDays(n), _ => null };
            if (d is { } span)
            {
                if (span < min || span > max) throw new ArgumentException($"{name} : « {value} » hors des bornes ({Describe(min)} à {Describe(max)}), ou « off »");
                return span;
            }
        }
        throw new ArgumentException($"{name} : valeur illisible « {value} » (exemples : 2h, 90m, 30d, off)");
    }

    /// <summary>« 2 h », « 90 min », « 30 j ».</summary>
    public static string Describe(TimeSpan d) => d.TotalDays >= 1 && d.TotalDays == Math.Floor(d.TotalDays) ? $"{d.TotalDays:0} j"
        : d.TotalHours >= 1 && d.TotalHours == Math.Floor(d.TotalHours) ? $"{d.TotalHours:0} h" : $"{d.TotalMinutes:0} min";

    // ------------------------------------------------------------------ ouverture, renouvellement, fin

    /// <summary>
    /// Nouvelle session, a chaque connexion aboutie. <paramref name="afterCode"/> : le code du telephone vient d'etre accepte, l'echeance part d'ici. <paramref name="remember"/> : un jeton de
    /// renouvellement est tire (rendu cette seule fois ; seule son empreinte est gardee), sauf si ce serveur refuse « Rester connecté ».
    /// </summary>
    public async Task<(ApiSessionRow Session, string? RenewalToken)> OpenAsync(UserRow user, string? client, bool afterCode, bool remember, CancellationToken ct = default)
    {
        var now = _now();
        var row = new ApiSessionRow
        {
            Id = B64(RandomNumberGenerator.GetBytes(16)),
            UserId = user.Id,
            ClientName = Clip(client),
            CreatedAtUtc = now,
            LastSeenUtc = now,
            SecondFactorAtUtc = afterCode ? now : null,
            PasswordStamp = AdminAuth.Stamp(user),
        };
        string? renewal = null;
        if (remember && Remember is { } keep)
        {
            byte[] secret = RandomNumberGenerator.GetBytes(32);
            renewal = $"{RenewalPrefix}.{row.Id}.{B64(secret)}";
            row.RenewalHash = Hash(secret);
            row.RenewalExpiresUtc = now + keep;
        }
        using var db = _db();
        db.ApiSessions.Add(row);
        await db.SaveChangesAsync(ct);
        Note(row, now);
        await PruneAsync(db, user.Id, now, ct);
        return (row, renewal);
    }

    /// <summary>
    /// Session d'un jeton porteur qui se renouvelle : vivante, elle est notee vue ; terminee, null. Un jeton sans session (serveur precedent, base restauree) en recoit une, dont le code se
    /// compte depuis l'emission de ce jeton : un poste ouvert pendant la mise a jour garde son echeance, sans en gagner une neuve.
    /// </summary>
    public async Task<ApiSessionRow?> RenewAsync(ClaimsPrincipal principal, UserRow user, CancellationToken ct = default)
    {
        var now = _now();
        string? sid = principal.FindFirstValue(SessionClaim);
        using var db = _db();
        if (sid is { Length: > 0 } && await db.ApiSessions.FirstOrDefaultAsync(s => s.Id == sid, ct) is { } row)
        {
            if (row.EndedAtUtc is not null || row.UserId != user.Id) return null;
            row.LastSeenUtc = now;
            await db.SaveChangesAsync(ct);
            Note(row, now);
            return row;
        }
        var adopted = new ApiSessionRow
        {
            Id = B64(RandomNumberGenerator.GetBytes(16)),
            UserId = user.Id,
            ClientName = null,
            CreatedAtUtc = IssuedAt(principal) ?? now,
            LastSeenUtc = now,
            SecondFactorAtUtc = null,
            PasswordStamp = AdminAuth.Stamp(user),
        };
        db.ApiSessions.Add(adopted);
        await db.SaveChangesAsync(ct);
        Note(adopted, now);
        return adopted;
    }

    /// <summary>Le code du telephone vient d'etre accepte pour cette session : l'echeance repart d'ici, tout de suite dans ce processus.</summary>
    public async Task<ApiSessionRow?> CodeAcceptedAsync(string sid, string? client, CancellationToken ct = default)
    {
        var now = _now();
        using var db = _db();
        var row = await db.ApiSessions.FirstOrDefaultAsync(s => s.Id == sid, ct);
        if (row is null || row.EndedAtUtc is not null) return null;
        row.SecondFactorAtUtc = now;
        row.LastSeenUtc = now;
        if (Clip(client) is { } name) row.ClientName = name;
        await db.SaveChangesAsync(ct);
        Note(row, now);
        return row;
    }

    /// <summary>Termine une session (« Se déconnecter ») : son jeton de renouvellement est oublie, ses jetons porteurs n'ont plus aucun droit. Vrai si elle vivait.</summary>
    public async Task<bool> EndAsync(string sid, CancellationToken ct = default)
    {
        var now = _now();
        using var db = _db();
        int ended = await db.ApiSessions.Where(s => s.Id == sid && s.EndedAtUtc == null)
            .ExecuteUpdateAsync(u => u.SetProperty(s => s.EndedAtUtc, now).SetProperty(s => s.RenewalHash, (string?)null).SetProperty(s => s.RenewalExpiresUtc, (DateTime?)null), ct);
        _cache[sid] = new Entry(true, true, null, now);
        return ended == 1;
    }

    // ------------------------------------------------------------------ reprise « Rester connecté »

    /// <summary>
    /// Jeton de renouvellement presente au demarrage du poste. Valable : session vivante, jeton a l'empreinte gardee et pas expire, compte actif, mot de passe inchange depuis l'ouverture,
    /// « Rester connecté » permis sur ce serveur. Le code du telephone est du : <see cref="ResumeOutcome.CodeRequired"/>.
    /// </summary>
    public async Task<ResumeCheck> CheckRenewalAsync(string? renewalToken, CancellationToken ct = default)
    {
        if (!TryReadRenewal(renewalToken, out string sid, out byte[] secret)) return new ResumeCheck(ResumeOutcome.Ended, null, null, "jeton de renouvellement illisible");
        var now = _now();
        using var db = _db();
        var row = await db.ApiSessions.AsNoTracking().FirstOrDefaultAsync(s => s.Id == sid, ct);
        if (row?.RenewalHash is not { } stored || !CryptographicOperations.FixedTimeEquals(Encoding.ASCII.GetBytes(Hash(secret)), Encoding.ASCII.GetBytes(stored)))
            return new ResumeCheck(ResumeOutcome.Ended, null, null, row?.EndedAtUtc is not null ? "session terminée" : "jeton de renouvellement inconnu");
        var user = await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Id == row.UserId, ct);
        if (row.EndedAtUtc is not null) return new ResumeCheck(ResumeOutcome.Ended, row, user, "session terminée");
        if (Remember is null) return new ResumeCheck(ResumeOutcome.Ended, row, user, "« Rester connecté » est désactivé sur ce serveur");
        if (row.RenewalExpiresUtc is not { } expires || expires <= now) return new ResumeCheck(ResumeOutcome.Ended, row, user, "jeton de renouvellement expiré");
        if (user is null) return new ResumeCheck(ResumeOutcome.Ended, row, null, "compte supprimé");
        if (!user.IsEnabled) return new ResumeCheck(ResumeOutcome.Ended, row, user, "compte désactivé");
        if (!CryptographicOperations.FixedTimeEquals(Encoding.ASCII.GetBytes(AdminAuth.Stamp(user)), Encoding.ASCII.GetBytes(row.PasswordStamp)))
            return new ResumeCheck(ResumeOutcome.Ended, row, user, "mot de passe changé depuis l'ouverture");
        return new ResumeCheck(IsDue(row, now) ? ResumeOutcome.CodeRequired : ResumeOutcome.Resumed, row, user, "");
    }

    /// <summary>Reprise acceptee : la session est vue, son jeton de renouvellement repousse d'une duree pleine (le meme jeton : il n'est jamais rendu deux fois).</summary>
    public async Task<ApiSessionRow> ResumedAsync(string sid, string? client, bool afterCode, CancellationToken ct = default)
    {
        var now = _now();
        using var db = _db();
        var row = await db.ApiSessions.FirstAsync(s => s.Id == sid, ct);
        row.LastSeenUtc = now;
        if (afterCode) row.SecondFactorAtUtc = now;
        if (Remember is { } keep && row.RenewalHash is not null) row.RenewalExpiresUtc = now + keep;
        if (Clip(client) is { } name) row.ClientName = name;
        await db.SaveChangesAsync(ct);
        Note(row, now);
        return row;
    }

    // ------------------------------------------------------------------ etat vu par une requete

    /// <summary>Echeance du code de cette session ; null quand rien n'est redemande. Toujours en UTC explicite : relue de la base, une date n'a pas de fuseau, et le poste la lirait en heure locale.</summary>
    public DateTime? DueUtc(ApiSessionRow row) => ReverifyApplies ? DateTime.SpecifyKind((row.SecondFactorAtUtc ?? row.CreatedAtUtc) + Reverify!.Value, DateTimeKind.Utc) : null;

    private bool IsDue(ApiSessionRow row, DateTime now) => DueUtc(row) is { } due && now >= due;

    /// <summary>
    /// Etat de la session de ce principal. Seuls les jetons porteurs des postes sont concernes. Un jeton sans session connue (serveur precedent, base restauree) compte son echeance depuis son
    /// emission. Base injoignable : le dernier etat connu, sinon vivante.
    /// </summary>
    public async Task<SessionState> StateAsync(ClaimsPrincipal principal, CancellationToken ct = default)
    {
        if (principal.Identity is not { IsAuthenticated: true, AuthenticationType: TokenAuthenticationHandler.SchemeName }) return SessionState.None;
        var now = _now();
        DateTime? since = null;
        if (principal.FindFirstValue(SessionClaim) is { Length: > 0 } sid && await EntryAsync(sid, now, ct) is { Exists: true } entry)
        {
            if (entry.Ended) return SessionState.Ended;
            since = entry.CodeSinceUtc;
        }
        if (!ReverifyApplies) return SessionState.Active;
        since ??= IssuedAt(principal);
        return since is { } s && now >= s + Reverify!.Value ? SessionState.CodeDue : SessionState.Active;
    }

    private async Task<Entry?> EntryAsync(string sid, DateTime now, CancellationToken ct)
    {
        if (_cache.TryGetValue(sid, out var known) && now - known.ReadAtUtc < CacheTtl && now >= known.ReadAtUtc) return known;
        try
        {
            using var db = _db();
            var row = await db.ApiSessions.AsNoTracking().Where(s => s.Id == sid)
                .Select(s => new { s.EndedAtUtc, s.SecondFactorAtUtc, s.CreatedAtUtc }).FirstOrDefaultAsync(ct);
            var entry = row is null ? new Entry(false, false, null, now) : new Entry(true, row.EndedAtUtc is not null, row.SecondFactorAtUtc ?? row.CreatedAtUtc, now);
            _cache[sid] = entry;
            if (_cache.Count > 10_000) Trim(now);
            return entry;
        }
        catch (Exception ex) when (ex is not OperationCanceledException)
        {
            // Base injoignable : l'etat connu continue de valoir ; sans etat connu, la session vit. Jamais une coupure parce que la base ne repond pas.
            _log.LogWarning("Session {Session} non relue ({Error}) : le dernier etat connu reste valable", sid[..Math.Min(6, sid.Length)], ex.GetType().Name);
            return known;
        }
    }

    private void Note(ApiSessionRow row, DateTime now) => _cache[row.Id] = new Entry(true, row.EndedAtUtc is not null, row.SecondFactorAtUtc ?? row.CreatedAtUtc, now);

    private void Trim(DateTime now)
    {
        foreach (var (key, entry) in _cache)
            if (now - entry.ReadAtUtc >= CacheTtl) _cache.TryRemove(key, out _);
    }

    /// <summary>Sessions de ce compte terminees, expirees ou abandonnees depuis <see cref="Retention"/> : elles quittent la base.</summary>
    private async Task PruneAsync(RadioDbContext db, int userId, DateTime now, CancellationToken ct)
    {
        var cutoff = now - Retention;
        try
        {
            await db.ApiSessions.Where(s => s.UserId == userId && ((s.EndedAtUtc != null && s.EndedAtUtc < cutoff)
                    || (s.RenewalHash == null && s.LastSeenUtc < cutoff) || (s.RenewalExpiresUtc != null && s.RenewalExpiresUtc < cutoff)))
                .ExecuteDeleteAsync(ct);
        }
        catch (Exception ex) when (ex is not OperationCanceledException) { _log.LogWarning("Nettoyage des sessions du compte {User} : {Error}", userId, ex.GetType().Name); }
    }

    private static DateTime? IssuedAt(ClaimsPrincipal principal)
        => long.TryParse(principal.FindFirstValue(IssuedClaim), NumberStyles.Integer, CultureInfo.InvariantCulture, out long iat) ? DateTimeOffset.FromUnixTimeSeconds(iat).UtcDateTime : null;

    // ------------------------------------------------------------------ jeton de renouvellement

    /// <summary>« rs1.&lt;session&gt;.&lt;secret&gt; » : la session pour trouver la ligne, 256 bits de secret dont seule l'empreinte est gardee.</summary>
    private static bool TryReadRenewal(string? token, out string sid, out byte[] secret)
    {
        sid = "";
        secret = Array.Empty<byte>();
        if (token is not { Length: > 0 and <= 256 }) return false;
        var parts = token.Trim().Split('.');
        if (parts.Length != 3 || parts[0] != RenewalPrefix || parts[1].Length is 0 or > 32) return false;
        try { secret = FromB64(parts[2]); }
        catch (FormatException) { return false; }
        if (secret.Length != 32) return false;
        sid = parts[1];
        return true;
    }

    private static string Hash(byte[] secret) => Convert.ToHexString(SHA256.HashData(secret));

    private static string? Clip(string? client) => string.IsNullOrWhiteSpace(client) ? null : client.Trim().Length > 128 ? client.Trim()[..128] : client.Trim();

    private static string B64(byte[] bytes) => Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    private static byte[] FromB64(string s)
    {
        string p = s.Replace('-', '+').Replace('_', '/');
        switch (p.Length % 4) { case 2: p += "=="; break; case 3: p += "="; break; case 1: throw new FormatException(); }
        return Convert.FromBase64String(p);
    }
}
