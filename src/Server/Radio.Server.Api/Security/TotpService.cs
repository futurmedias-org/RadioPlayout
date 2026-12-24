using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Api.Admin;
using Radio.Server.Core.Security;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>Ce qui reste a faire apres un mot de passe accepte.</summary>
public enum TotpStep
{
    /// <summary>Rien : exigence eteinte (RADIO_TOTP=off), la session s'ouvre.</summary>
    None,
    /// <summary>Le compte a une appli reliee : code a 6 chiffres, ou code de secours.</summary>
    Verify,
    /// <summary>Pas d'appli reliee : enrolement avant d'entrer.</summary>
    Enroll,
}

/// <summary>Etat de la double authentification d'un compte (pages Comptes, Mon compte, ligne de commande).</summary>
public sealed record TotpAccountState(bool Confirmed, bool Pending, DateTime? ConfirmedAtUtc, int RecoveryCodesLeft);

/// <summary>Jeton de deuxieme etape lu et verifie : compte, etape, empreinte du mot de passe a son emission, nonce.</summary>
public sealed record TotpChallenge(int UserId, TotpStep Step, string Stamp, string Nonce, DateTime ExpiresUtc);

public enum TotpOutcome
{
    /// <summary>Code accepte ; enrolement confirme le cas echeant.</summary>
    Accepted,
    /// <summary>Code de secours accepte, il ne resservira plus.</summary>
    AcceptedRecovery,
    /// <summary>Code faux.</summary>
    Invalid,
    /// <summary>Code exact, mais de ce pas ou d'un pas anterieur deja accepte pour ce compte.</summary>
    Replayed,
    /// <summary>Secret illisible : la cle de chiffrement a ete perdue ou a change.</summary>
    Unreadable,
    /// <summary>Trop d'echecs : refuse sans rien verifier.</summary>
    Throttled,
    /// <summary>Le jeton ne correspond plus a l'enrolement en cours.</summary>
    Stale,
}

public sealed record TotpResult(TotpOutcome Outcome, int RecoveryCodesLeft = 0, IReadOnlyList<string>? RecoveryCodes = null, TimeSpan? RetryAfter = null)
{
    public bool Ok => Outcome is TotpOutcome.Accepted or TotpOutcome.AcceptedRecovery;
}

/// <summary>Aucune cle de chiffrement disponible : un secret de telephone ne s'ecrit jamais en clair, l'enrolement est refuse et l'appelant le dit.</summary>
public sealed class TotpKeyUnavailableException : InvalidOperationException
{
    public TotpKeyUnavailableException(string? problem) : base(problem ?? "Aucune clé de chiffrement.") { }
}

/// <summary>
/// Double authentification (ADR-0056), partagee par l'API des postes et l'administration web : jetons de deuxieme etape, enrolement, verification des codes, anti-rejeu, codes de secours,
/// limitation (<see cref="LoginThrottle"/>) et audit. Ni secret, ni code, ni code de secours n'atteint un journal ou une ligne d'audit. Ne concerne que les connexions par mot de passe : les
/// jetons de session, leur reprise et leur renouvellement ne passent jamais par ici (un poste a l'antenne n'est pas coupe).
/// </summary>
public sealed class TotpService
{
    /// <summary>Duree de la saisie du code : le temps de sortir son telephone.</summary>
    public static readonly TimeSpan VerifyLifetime = TimeSpan.FromMinutes(5);
    /// <summary>Duree de l'enrolement : le temps d'installer une appli depuis le magasin de son telephone.</summary>
    public static readonly TimeSpan EnrollLifetime = TimeSpan.FromMinutes(20);

    private readonly Func<RadioDbContext> _db;
    private readonly ServerSecretBox _secrets;
    private readonly byte[] _challengeKey;
    private readonly LoginThrottle _throttle;
    private readonly AuditService _audit;
    private readonly ILogger _log;
    private readonly Func<DateTime> _now;

    /// <param name="keys">Signature des jetons de deuxieme etape : une cle derivee du secret de l'API, a part de celle des jetons de session.</param>
    /// <param name="secrets">Chiffrement au repos des secrets (ADR-0057) : la cle est hors de la base. Null : aucune cle, personne ne peut relier de telephone.</param>
    /// <param name="required">Vrai sauf RADIO_TOTP=off : l'exigence s'applique a tout le serveur.</param>
    public TotpService(Func<RadioDbContext> db, TokenService keys, ServerSecretBox? secrets, bool required, LoginThrottle throttle, AuditService audit, ILogger? log = null, Func<DateTime>? utcNow = null)
    {
        _db = db;
        _secrets = secrets ?? ServerSecretBox.Unavailable("Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY.");
        _challengeKey = keys.DeriveKey("radio-totp-challenge-v1");
        Required = required;
        _throttle = throttle;
        _audit = audit;
        _log = log ?? NullLogger.Instance;
        _now = utcNow ?? (() => DateTime.UtcNow);
    }

    public bool Required { get; }

    /// <summary>Pourquoi aucune cle n'est disponible pour le secret des telephones (journal, jamais a l'ecran) ; null quand tout va bien.</summary>
    public string? KeyProblem => _secrets.IsAvailable ? null : _secrets.Problem;

    /// <summary>
    /// Valeur de RADIO_TOTP : vide ou « on » : exigence active ; « off » : eteinte pour tout le serveur. Autre valeur : le demarrage s'arrete, une faute de frappe ne doit pas ouvrir le
    /// serveur en silence, ni bloquer quelqu'un qui croyait l'avoir fermee.
    /// </summary>
    public static bool ParseRequired(string? value)
    {
        string v = (value ?? "").Trim().ToLowerInvariant();
        return v switch
        {
            "" or "on" => true,
            "off" => false,
            _ => throw new ArgumentException($"RADIO_TOTP : valeur inconnue « {value} » (on ou off)"),
        };
    }

    // ------------------------------------------------------------------ jeton de deuxieme etape

    /// <summary>Le poste qui annonce ce contrat sait-il franchir ces etapes ? En dessous de 1.20, ou illisible : non.</summary>
    public static bool ClientUnderstands(string? contractHeader)
    {
        if (string.IsNullOrWhiteSpace(contractHeader)) return false;
        var parts = contractHeader.Trim().Split('.');
        return parts.Length >= 2 && int.TryParse(parts[0], NumberStyles.None, CultureInfo.InvariantCulture, out int major) && int.TryParse(parts[1], NumberStyles.None, CultureInfo.InvariantCulture, out int minor)
            && (major > ContractVersion.Major || (major == ContractVersion.Major && minor >= TotpGuide.FirstContractMinor));
    }

    /// <summary>Etape suivante d'un mot de passe accepte.</summary>
    public async Task<TotpStep> NextStepAsync(UserRow user, CancellationToken ct = default)
    {
        if (!Required) return TotpStep.None;
        using var db = _db();
        bool confirmed = await db.UserTotp.AsNoTracking().AnyAsync(t => t.UserId == user.Id && t.ConfirmedAtUtc != null, ct);
        return confirmed ? TotpStep.Verify : TotpStep.Enroll;
    }

    /// <summary>
    /// Jeton court de deuxieme etape : deux segments et une cle derivee a part, il ne peut donc jamais passer pour un jeton porteur, ni l'inverse. Ne donne acces a rien d'autre qu'a
    /// la suite de cette connexion.
    /// </summary>
    public string IssueChallenge(UserRow user, TotpStep step)
    {
        if (step == TotpStep.None) throw new ArgumentException("Pas d'étape à franchir.", nameof(step));
        var now = _now();
        var expires = now + (step == TotpStep.Enroll ? EnrollLifetime : VerifyLifetime);
        var payload = new Dictionary<string, object>
        {
            ["p"] = step == TotpStep.Enroll ? "enroll" : "verify",
            ["sub"] = user.Id,
            ["st"] = AdminAuth.Stamp(user),
            ["n"] = B64(RandomNumberGenerator.GetBytes(16)),
            ["exp"] = new DateTimeOffset(DateTime.SpecifyKind(expires, DateTimeKind.Utc)).ToUnixTimeSeconds(),
        };
        string body = B64(JsonSerializer.SerializeToUtf8Bytes(payload));
        return body + "." + B64(HMACSHA256.HashData(_challengeKey, Encoding.ASCII.GetBytes(body)));
    }

    /// <summary>Jeton valide pour cette etape, pas encore expire ; null sinon (exigence eteinte comprise : il n'y a plus d'etape a franchir).</summary>
    public TotpChallenge? ReadChallenge(string? token, TotpStep expected)
    {
        if (!Required || string.IsNullOrEmpty(token) || token.Length > 1024) return null;
        try
        {
            var parts = token.Split('.');
            if (parts.Length != 2) return null;
            var mac = HMACSHA256.HashData(_challengeKey, Encoding.ASCII.GetBytes(parts[0]));
            if (!CryptographicOperations.FixedTimeEquals(mac, FromB64(parts[1]))) return null;
            using var doc = JsonDocument.Parse(FromB64(parts[0]));
            var root = doc.RootElement;
            var step = root.GetProperty("p").GetString() switch { "enroll" => TotpStep.Enroll, "verify" => TotpStep.Verify, _ => TotpStep.None };
            var expires = DateTimeOffset.FromUnixTimeSeconds(root.GetProperty("exp").GetInt64()).UtcDateTime;
            if (step != expected || expires <= _now()) return null;
            return new TotpChallenge(root.GetProperty("sub").GetInt32(), step, root.GetProperty("st").GetString() ?? "", root.GetProperty("n").GetString() ?? "", expires);
        }
        catch (Exception ex) when (ex is FormatException or JsonException or KeyNotFoundException or InvalidOperationException or ArgumentOutOfRangeException) { return null; }
    }

    /// <summary>Compte d'un jeton : existe toujours, actif, mot de passe inchange depuis l'emission ; null sinon.</summary>
    public async Task<UserRow?> ResolveAsync(TotpChallenge challenge, CancellationToken ct = default)
    {
        using var db = _db();
        var user = await db.Users.AsNoTracking().FirstOrDefaultAsync(u => u.Id == challenge.UserId, ct);
        return user is { IsEnabled: true } && CryptographicOperations.FixedTimeEquals(Encoding.ASCII.GetBytes(AdminAuth.Stamp(user)), Encoding.ASCII.GetBytes(challenge.Stamp)) ? user : null;
    }

    // ------------------------------------------------------------------ enrolement

    /// <summary>
    /// Cle et QR code de l'enrolement. Le meme jeton rend toujours le meme secret (recharger la page, rouvrir l'ecran) ; un autre jeton, donc une autre connexion par mot de passe, en
    /// tire un nouveau : quelqu'un qui connaitrait le mot de passe et aurait lance un enrolement avant le titulaire ne connait pas le secret que celui-ci va confirmer. Null si le compte
    /// a deja une appli reliee : le secret ne ressort jamais d'un enrolement confirme. Sans cle de chiffrement : <see cref="TotpKeyUnavailableException"/>, rien n'est ecrit, jamais en clair.
    /// </summary>
    public Task<TotpEnrollmentDto?> BeginEnrollmentAsync(UserRow user, TotpChallenge challenge, CancellationToken ct = default) => BeginEnrollmentAsync(user, challenge, ct, retried: false);

    private async Task<TotpEnrollmentDto?> BeginEnrollmentAsync(UserRow user, TotpChallenge challenge, CancellationToken ct, bool retried)
    {
        using var db = _db();
        var row = await db.UserTotp.FirstOrDefaultAsync(t => t.UserId == user.Id, ct);
        if (row?.ConfirmedAtUtc is not null) return null;
        if (!_secrets.IsAvailable)
        {
            _log.LogError("Double authentification de {User} : enrolement impossible, {Problem}", user.Username, _secrets.Problem);
            await _audit.LogAsync(user.Username, "totp.enroll", null, "refusé : clé de chiffrement indisponible", null, success: false, ct: ct);
            throw new TotpKeyUnavailableException(_secrets.Problem);
        }
        byte[]? secret = row?.EnrollNonce == challenge.Nonce && row is not null ? Unprotect(row.SecretProtected, user.Id) : null;
        if (secret is null)
        {
            secret = Totp.NewSecret();
            if (row is null)
            {
                row = new UserTotpRow { UserId = user.Id };
                db.UserTotp.Add(row);
            }
            row.SecretProtected = Protect(secret, user.Id);
            row.EnrollNonce = challenge.Nonce;
            row.LastStep = 0;
            row.CreatedAtUtc = _now();
            // Deux premieres demandes simultanees (double clic, page rouverte) : la seconde relit ce que la premiere vient d'ecrire, une seule fois.
            try { await db.SaveChangesAsync(ct); }
            catch (DbUpdateException) when (!retried) { return await BeginEnrollmentAsync(user, challenge, ct, retried: true); }
        }
        string key = Totp.ToBase32(secret);
        string uri = Totp.OtpAuthUri(user.Username, key);
        return new TotpEnrollmentDto(TotpGuide.Issuer, user.Username, key, uri, Totp.QrRows(uri), Totp.Digits, Totp.PeriodSeconds);
    }

    /// <summary>
    /// Premier code de l'appli : l'enrolement devient effectif et ses dix codes de secours sont tires, rendus cette seule fois. Le pas de ce code est deja consomme : il ne rouvrira
    /// pas une seconde session. Echec : compte dans la limitation des tentatives.
    /// </summary>
    public async Task<TotpResult> ConfirmEnrollmentAsync(UserRow user, TotpChallenge challenge, string? code, string? client, string? remote, CancellationToken ct = default)
    {
        if (await ThrottledAsync(user, client, remote, ct) is { } refused) return refused;
        using var db = _db();
        var row = await db.UserTotp.AsNoTracking().FirstOrDefaultAsync(t => t.UserId == user.Id, ct);
        if (row is null || row.ConfirmedAtUtc is not null || row.EnrollNonce != challenge.Nonce) return new TotpResult(TotpOutcome.Stale);
        var secret = Unprotect(row.SecretProtected, user.Id);
        if (secret is null) return new TotpResult(TotpOutcome.Stale);
        long? step = Totp.Match(secret, DigitsOnly(code), _now());
        if (step is null) return await FailedAsync(user, TotpOutcome.Invalid, client, remote, "enrôlement : code refusé", ct);
        var now = _now();
        long matched = step.Value;
        // Conditionnel : deux envois simultanes du meme formulaire ne tirent pas deux jeux de codes.
        int updated = await db.UserTotp.Where(t => t.UserId == user.Id && t.ConfirmedAtUtc == null && t.EnrollNonce == challenge.Nonce)
            .ExecuteUpdateAsync(s => s.SetProperty(t => t.ConfirmedAtUtc, now).SetProperty(t => t.LastStep, matched).SetProperty(t => t.EnrollNonce, (string?)null), ct);
        if (updated != 1) return new TotpResult(TotpOutcome.Stale);
        var codes = await ReplaceRecoveryCodesAsync(db, user.Id, ct);
        _throttle.Success(remote, user.Username);
        await _audit.LogAsync(user.Username, "totp.enroll", null, $"{client} : appli reliée, {codes.Count} codes de secours tirés", remote, ct: ct);
        return new TotpResult(TotpOutcome.Accepted, codes.Count, codes);
    }

    // ------------------------------------------------------------------ connexion

    /// <summary>
    /// Code a 6 chiffres ou code de secours, selon sa forme. Refus (compte dans la limitation), rejeu (refuse), secret illisible (refuse : jamais d'entree sans verification ; un code de
    /// secours passe encore, il ne depend pas de la cle de chiffrement).
    /// </summary>
    public async Task<TotpResult> VerifyAsync(UserRow user, string? code, string? client, string? remote, CancellationToken ct = default)
    {
        if (await ThrottledAsync(user, client, remote, ct) is { } refused) return refused;
        string digits = DigitsOnly(code);
        if (digits.Length != Totp.Digits)
        {
            string normalized = RecoveryCodes.Normalize(code is { Length: <= MaxCodeLength } ? code : "");
            return await TryRecoveryAsync(user, normalized, client, remote, ct);
        }
        using var db = _db();
        var row = await db.UserTotp.AsNoTracking().FirstOrDefaultAsync(t => t.UserId == user.Id && t.ConfirmedAtUtc != null, ct);
        if (row is null) return new TotpResult(TotpOutcome.Stale);
        var secret = Unprotect(row.SecretProtected, user.Id);
        if (secret is null)
        {
            _log.LogWarning("Double authentification de {User} : secret illisible (cle de chiffrement perdue ou changee ?) ; reinitialisez ce compte : page du compte, ou radio-server user totp-reset", user.Username);
            await _audit.LogAsync(user.Username, "login.totp", null, $"{client} : secret illisible, clé de chiffrement perdue ou changée ?", remote, success: false, ct: ct);
            return new TotpResult(TotpOutcome.Unreadable);
        }
        long? step = Totp.Match(secret, digits, _now());
        if (step is null) return await FailedAsync(user, TotpOutcome.Invalid, client, remote, "code refusé", ct);
        long matched = step.Value;
        // Atomique : de deux requetes simultanees avec le meme code, une seule passe, y compris sur deux processus.
        int updated = await db.UserTotp.Where(t => t.UserId == user.Id && t.LastStep < matched).ExecuteUpdateAsync(s => s.SetProperty(t => t.LastStep, matched), ct);
        if (updated != 1) return await FailedAsync(user, TotpOutcome.Replayed, client, remote, "code déjà utilisé", ct);
        _throttle.Success(remote, user.Username);
        return new TotpResult(TotpOutcome.Accepted);
    }

    private async Task<TotpResult> TryRecoveryAsync(UserRow user, string normalized, string? client, string? remote, CancellationToken ct)
    {
        if (!RecoveryCodes.LooksLikeRecoveryCode(normalized)) return await FailedAsync(user, TotpOutcome.Invalid, client, remote, "code refusé", ct);
        var hash = Encoding.ASCII.GetBytes(RecoveryCodes.Hash(user.Id, normalized));
        using var db = _db();
        var rows = await db.UserRecoveryCodes.AsNoTracking().Where(r => r.UserId == user.Id && r.UsedAtUtc == null).Select(r => new { r.Id, r.CodeHash }).ToListAsync(ct);
        int? match = null;
        foreach (var r in rows)
            if (CryptographicOperations.FixedTimeEquals(hash, Encoding.ASCII.GetBytes(r.CodeHash))) match = r.Id;
        if (match is not { } id) return await FailedAsync(user, TotpOutcome.Invalid, client, remote, "code de secours refusé", ct);
        var now = _now();
        // Atomique : un code de secours ne sert qu'une fois, meme envoye deux fois en meme temps.
        int updated = await db.UserRecoveryCodes.Where(r => r.Id == id && r.UsedAtUtc == null).ExecuteUpdateAsync(s => s.SetProperty(r => r.UsedAtUtc, now), ct);
        if (updated != 1) return await FailedAsync(user, TotpOutcome.Invalid, client, remote, "code de secours déjà utilisé", ct);
        int left = rows.Count - 1;
        _throttle.Success(remote, user.Username);
        await _audit.LogAsync(user.Username, "login.recovery", null, $"{client} : code de secours utilisé, {left} restant(s)", remote, ct: ct);
        return new TotpResult(TotpOutcome.AcceptedRecovery, left);
    }

    /// <summary>
    /// Nouveaux codes de secours, sur presentation d'un code a 6 chiffres frais (« Mon compte ») : les anciens ne valent plus rien. Meme limitation et meme anti-rejeu qu'une connexion.
    /// </summary>
    public async Task<TotpResult> RegenerateRecoveryCodesAsync(UserRow user, string? code, string? remote, CancellationToken ct = default)
    {
        if (await ThrottledAsync(user, LoginClient, remote, ct) is { } refused) return refused;
        string digits = DigitsOnly(code);
        if (digits.Length != Totp.Digits) return await FailedAsync(user, TotpOutcome.Invalid, LoginClient, remote, "nouveaux codes de secours : code refusé", ct);
        var check = await VerifyAsync(user, digits, LoginClient, remote, ct);
        if (!check.Ok) return check;
        using var db = _db();
        var codes = await ReplaceRecoveryCodesAsync(db, user.Id, ct);
        await _audit.LogAsync(user.Username, "totp.recovery-codes", null, $"{LoginClient} : {codes.Count} nouveaux codes de secours, les anciens ne valent plus", remote, ct: ct);
        return new TotpResult(TotpOutcome.Accepted, codes.Count, codes);
    }

    private const string LoginClient = "administration web";

    private async Task<IReadOnlyList<string>> ReplaceRecoveryCodesAsync(RadioDbContext db, int userId, CancellationToken ct)
    {
        // Un seul SaveChanges, une seule transaction : jamais un compte avec moitie d'anciens et moitie de nouveaux codes.
        db.UserRecoveryCodes.RemoveRange(await db.UserRecoveryCodes.Where(r => r.UserId == userId).ToListAsync(ct));
        var codes = RecoveryCodes.New();
        foreach (var code in codes) db.UserRecoveryCodes.Add(new UserRecoveryCodeRow { UserId = userId, CodeHash = RecoveryCodes.Hash(userId, RecoveryCodes.Normalize(code)) });
        await db.SaveChangesAsync(ct);
        return codes;
    }

    // ------------------------------------------------------------------ limitation et audit

    private async Task<TotpResult?> ThrottledAsync(UserRow user, string? client, string? remote, CancellationToken ct)
    {
        if (_throttle.RetryAfter(remote, user.Username) is not { } wait) return null;
        await _audit.LogAsync(user.Username, "login.totp", null, $"{client} : refusé, trop de tentatives", remote, success: false, ct: ct);
        return new TotpResult(TotpOutcome.Throttled, RetryAfter: wait);
    }

    private async Task<TotpResult> FailedAsync(UserRow user, TotpOutcome outcome, string? client, string? remote, string what, CancellationToken ct)
    {
        bool locked = _throttle.Failure(remote, user.Username);
        await _audit.LogAsync(user.Username, "login.totp", null, $"{client} : {what}", remote, success: false, ct: ct);
        if (locked) await _audit.LogAsync(user.Username, "login.totp", null, $"{client} : trop d'échecs de code, essais bloqués depuis cette adresse", remote, success: false, ct: ct);
        await Task.Delay(400, CancellationToken.None); // freine la force brute, comme un mot de passe faux
        return new TotpResult(outcome);
    }

    /// <summary>Au-dela, ce n'est ni un code ni un code de secours : pas de travail sur une saisie demesuree.</summary>
    private const int MaxCodeLength = 64;

    /// <summary>Saisie reduite a ses chiffres si elle n'est faite que de chiffres et d'espaces (« 123 456 ») ; sinon vide, jamais un code par accident.</summary>
    private static string DigitsOnly(string? code)
    {
        if (code is not { Length: <= MaxCodeLength }) return "";
        string compact = code.Replace(" ", "", StringComparison.Ordinal).Replace(" ", "", StringComparison.Ordinal).Trim();
        return compact.All(char.IsAsciiDigit) ? compact : "";
    }

    // ------------------------------------------------------------------ secret au repos

    /// <summary>Le compte entre dans le but du chiffrement : une ligne copiee sur un autre compte ne se dechiffre pas.</summary>
    private static string SecretPurpose(int userId) => "totp|" + userId.ToString(CultureInfo.InvariantCulture);

    /// <summary>Chiffre avec <see cref="ServerSecretBox"/> (ADR-0057), cle hors de la base : une copie de la base seule ne donne pas les secrets.</summary>
    private string Protect(byte[] secret, int userId) => _secrets.Protect(Totp.ToBase32(secret), SecretPurpose(userId));

    /// <summary>Null si le secret ne se dechiffre pas : aucune cle, cle perdue ou changee, ligne alteree ou d'un autre compte.</summary>
    private byte[]? Unprotect(string stored, int userId) => _secrets.TryUnprotect(stored, SecretPurpose(userId), out string key) ? Totp.FromBase32(key) : null;

    private static string B64(byte[] bytes) => Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    private static byte[] FromB64(string s)
    {
        string p = s.Replace('-', '+').Replace('_', '/');
        switch (p.Length % 4) { case 2: p += "=="; break; case 3: p += "="; break; }
        return Convert.FromBase64String(p);
    }
}
