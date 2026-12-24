using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Data;

namespace Radio.Server.Api.Oidc;

/// <summary>Ce qu'un code d'autorisation a accorde : a qui, pour quelle application, et l'empreinte du mot de passe du compte a cet instant.</summary>
internal sealed record OidcGrant(string ClientId, string RedirectUri, int UserId, string Stamp, IReadOnlyList<string> Scopes, string? Nonce, string? CodeChallenge, DateTime AuthTimeUtc);

/// <summary>Issue de l'echange d'un code. Tout refus devient <c>invalid_grant</c> pour l'application ; le detail ne va qu'a l'audit.</summary>
internal enum OidcRedeem
{
    Ok,
    Unknown,
    Expired,
    Replayed,
    WrongClient,
    WrongRedirect,
    BadVerifier,
}

/// <summary>
/// Le fournisseur de connexion : applications declarees, codes et jetons d'acces en memoire (un redemarrage les perd, l'application refait la connexion), limitation des essais,
/// comparaison des secrets. Aucune tache de fond, rien ne s'execute hors d'une requete : rien ici ne peut toucher l'antenne.
/// </summary>
internal sealed class OidcProvider
{
    /// <summary>Un code vaut 60 secondes et une seule fois.</summary>
    public static readonly TimeSpan CodeLifetime = TimeSpan.FromSeconds(60);
    private const int MaxEntries = 20_000;
    private const int MinSecretLength = 16;

    private readonly object _gate = new();
    private readonly Dictionary<string, CodeEntry> _codes = new(StringComparer.Ordinal);
    private readonly Dictionary<string, TokenEntry> _tokens = new(StringComparer.Ordinal);
    private readonly Func<DateTime> _now;
    private readonly ILogger _log;
    private DateTime _lastPurgeUtc = DateTime.MinValue;

    private sealed class CodeEntry
    {
        public required OidcGrant Grant;
        public required DateTime ExpiresUtc;
        public bool Used;
        public string? TokenKey;
    }

    private sealed record TokenEntry(OidcGrant Grant, DateTime ExpiresUtc);

    public OidcProvider(OidcOptions options, Func<RadioDbContext> db, ILogger log)
    {
        Options = options;
        _log = log;
        _now = options.UtcNow ?? (() => DateTime.UtcNow);
        Throttle = new LoginThrottle(options.Throttle ?? new LoginThrottleOptions(MaxFailuresPerAccount: 10, MaxFailuresPerAddress: 30), _now);
        Signer = new OidcSigner(db);
    }

    public OidcOptions Options { get; }
    public LoginThrottle Throttle { get; }
    public OidcSigner Signer { get; }
    public DateTime UtcNow => _now();

    public OidcClient? Find(string? clientId) => clientId is null ? null : Options.Clients.FirstOrDefault(c => c.Id == clientId);

    /// <summary>Applications a montrer dans le menu a ce compte. Le « minRole » encore declare s'evalue sur ses droits, sans lecture de plus.</summary>
    public IReadOnlyList<OidcMenuEntry> MenuFor(AccountAccess access)
        => Options.Clients.Where(c => c.Url is not null && c.IsOpenTo(access, c.LegacyMinRole is null ? UserRole.Observer : LegacyRoles.Deduce(access, Array.Empty<string>()).Role)).Select(c => new OidcMenuEntry(c.DisplayLabel, c.Url!)).ToList();

    /// <summary>Le catalogue des droits de ce serveur : avec une entree par application declaree.</summary>
    public IReadOnlyList<PermissionCategory> Catalog => PermissionCatalog.WithApplications(Options.Clients.Select(c => (c.Id, c.DisplayLabel)));

    /// <summary>
    /// Compare le secret a temps constant (empreintes de meme longueur), relu a chaque fois : un Secret change s'applique sans relancer le serveur. Illisible ou trop court : personne
    /// n'entre, une ligne au journal (le chemin, jamais le contenu).
    /// </summary>
    public bool SecretMatches(OidcClient? client, string? provided)
    {
        string expected = "";
        if (client is not null)
        {
            try { expected = File.ReadAllText(client.SecretFile).Trim(); }
            catch (Exception ex) { _log.LogError("OIDC : secret de l'application {Client} illisible dans {File} ({Error})", client.Id, client.SecretFile, ex.GetType().Name); }
            if (expected.Length is > 0 and < MinSecretLength)
            {
                _log.LogError("OIDC : secret de l'application {Client} trop court ({Min} caracteres au moins), refuse", client.Id, MinSecretLength);
                expected = "";
            }
        }
        // Meme travail avec ou sans application connue : la reponse ne dit pas si l'identifiant existe.
        byte[] a = SHA256.HashData(Encoding.UTF8.GetBytes(provided ?? ""));
        byte[] b = SHA256.HashData(Encoding.UTF8.GetBytes(expected));
        return CryptographicOperations.FixedTimeEquals(a, b) && expected.Length > 0;
    }

    /// <summary>Code a usage unique ; null quand la memoire reservee est pleine (l'application recevra <c>temporarily_unavailable</c>).</summary>
    public string? IssueCode(OidcGrant grant)
    {
        string code = NewSecret();
        lock (_gate)
        {
            PurgeIfDue();
            if (_codes.Count >= MaxEntries) return null;
            _codes[Key(code)] = new CodeEntry { Grant = grant, ExpiresUtc = _now() + CodeLifetime };
        }
        return code;
    }

    /// <summary>
    /// Echange d'un code contre son accord. Un second usage echoue et retire le jeton deja delivre (RFC 6749, 4.1.2) ; une adresse de retour, une application ou une preuve PKCE fausses
    /// brulent le code : il a fuite.
    /// </summary>
    public OidcRedeem Redeem(string? code, string clientId, string? redirectUri, string? verifier, out OidcGrant? grant)
    {
        grant = null;
        if (string.IsNullOrEmpty(code)) return OidcRedeem.Unknown;
        lock (_gate)
        {
            if (!_codes.TryGetValue(Key(code), out var entry)) return OidcRedeem.Unknown;
            if (entry.Used)
            {
                if (entry.TokenKey is not null) _tokens.Remove(entry.TokenKey);
                return OidcRedeem.Replayed;
            }
            entry.Used = true;
            if (_now() >= entry.ExpiresUtc) return OidcRedeem.Expired;
            if (entry.Grant.ClientId != clientId) return OidcRedeem.WrongClient;
            if (!string.Equals(entry.Grant.RedirectUri, redirectUri, StringComparison.Ordinal)) return OidcRedeem.WrongRedirect;
            if (!VerifierMatches(entry.Grant.CodeChallenge, verifier)) return OidcRedeem.BadVerifier;
            grant = entry.Grant;
            return OidcRedeem.Ok;
        }
    }

    /// <summary>Jeton d'acces opaque (rien dedans), garde en memoire par son empreinte, rattache au code qui l'a obtenu.</summary>
    public string IssueAccessToken(string code, OidcGrant grant)
    {
        string token = NewSecret();
        string key = Key(token);
        lock (_gate)
        {
            PurgeIfDue();
            // Toujours plein apres la purge : le jeton qui expire le plus tot laisse sa place, jamais plus de jetons que le plafond.
            if (_tokens.Count >= MaxEntries) _tokens.Remove(_tokens.MinBy(e => e.Value.ExpiresUtc).Key);
            _tokens[key] = new TokenEntry(grant, _now() + Options.AccessTokenLifetimeValue);
            if (_codes.TryGetValue(Key(code), out var entry)) entry.TokenKey = key;
        }
        return token;
    }

    public OidcGrant? FindAccessToken(string? token)
    {
        if (string.IsNullOrEmpty(token)) return null;
        lock (_gate)
        {
            string key = Key(token);
            if (!_tokens.TryGetValue(key, out var entry)) return null;
            if (_now() < entry.ExpiresUtc) return entry.Grant;
            _tokens.Remove(key);
            return null;
        }
    }

    public void RevokeAccessToken(string token)
    {
        lock (_gate) _tokens.Remove(Key(token));
    }

    /// <summary>Le menage se fait a la delivrance (aucune tache de fond), au plus une fois par minute, ou quand c'est plein. Un code reste connu aussi longtemps que son jeton : un rejeu tardif le retire encore.</summary>
    private void PurgeIfDue()
    {
        var now = _now();
        if (now - _lastPurgeUtc < TimeSpan.FromMinutes(1) && _codes.Count < MaxEntries && _tokens.Count < MaxEntries) return;
        _lastPurgeUtc = now;
        foreach (var (key, _) in _codes.Where(e => now >= e.Value.ExpiresUtc + Options.AccessTokenLifetimeValue).ToList()) _codes.Remove(key);
        foreach (var (key, _) in _tokens.Where(e => now >= e.Value.ExpiresUtc).ToList()) _tokens.Remove(key);
    }

    private static bool VerifierMatches(string? challenge, string? verifier)
    {
        if (challenge is null) return string.IsNullOrEmpty(verifier);
        if (string.IsNullOrEmpty(verifier)) return false;
        string actual = Base64Url(SHA256.HashData(Encoding.ASCII.GetBytes(verifier)));
        return CryptographicOperations.FixedTimeEquals(Encoding.ASCII.GetBytes(actual), Encoding.ASCII.GetBytes(challenge));
    }

    private static string NewSecret() => Base64Url(RandomNumberGenerator.GetBytes(32));

    private static string Key(string secret) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(secret)));

    public static string Base64Url(byte[] bytes) => Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');
}

/// <summary>
/// Signature des <c>id_token</c> (RS256, l'algorithme que tout client OIDC doit connaitre). La cle est creee a la premiere demande et gardee en base (ServerSettings), non chiffree, comme
/// le secret des jetons des postes : la base est deja le coffre du serveur. Jamais lue au demarrage : une base coupee n'empeche rien d'autre.
/// </summary>
internal sealed class OidcSigner
{
    public const string SettingKey = "oidc.signing.rsa";
    private readonly Func<RadioDbContext> _db;
    private readonly SemaphoreSlim _load = new(1, 1);
    private (RSA Rsa, string KeyId)? _key;

    public OidcSigner(Func<RadioDbContext> db) => _db = db;

    private async Task<(RSA Rsa, string KeyId)> KeyAsync(CancellationToken ct)
    {
        if (_key is { } known) return known;
        await _load.WaitAsync(ct);
        try
        {
            if (_key is { } again) return again;
            byte[] der = await ReadOrCreateAsync(ct);
            var rsa = RSA.Create();
            rsa.ImportPkcs8PrivateKey(der, out _);
            var loaded = (rsa, Thumbprint(rsa));
            _key = loaded;
            return loaded;
        }
        finally { _load.Release(); }
    }

    private async Task<byte[]> ReadOrCreateAsync(CancellationToken ct)
    {
        using (var ctx = _db())
        {
            var row = await ctx.ServerSettings.AsNoTracking().FirstOrDefaultAsync(s => s.Key == SettingKey, ct);
            if (row is not null) return Convert.FromBase64String(row.Value);
        }
        using var rsa = RSA.Create(2048);
        byte[] created = rsa.ExportPkcs8PrivateKey();
        try
        {
            using var ctx = _db();
            ctx.ServerSettings.Add(new ServerSettingRow { Key = SettingKey, Value = Convert.ToBase64String(created) });
            await ctx.SaveChangesAsync(ct);
            return created;
        }
        catch (DbUpdateException)
        {
            // Un autre processus sur la meme base l'a creee en meme temps : la sienne fait foi.
            using var ctx = _db();
            var row = await ctx.ServerSettings.AsNoTracking().FirstAsync(s => s.Key == SettingKey, ct);
            return Convert.FromBase64String(row.Value);
        }
    }

    /// <summary>JWT signe ; <paramref name="claims"/> en est la charge utile telle quelle.</summary>
    public async Task<string> SignAsync(Dictionary<string, object?> claims, CancellationToken ct)
    {
        var (rsa, keyId) = await KeyAsync(ct);
        string header = OidcProvider.Base64Url(JsonSerializer.SerializeToUtf8Bytes(new Dictionary<string, string> { ["alg"] = "RS256", ["typ"] = "JWT", ["kid"] = keyId }));
        string body = OidcProvider.Base64Url(JsonSerializer.SerializeToUtf8Bytes(claims));
        byte[] signature = rsa.SignData(Encoding.ASCII.GetBytes(header + "." + body), HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
        return header + "." + body + "." + OidcProvider.Base64Url(signature);
    }

    /// <summary>Partie publique de la cle, pour <c>/oidc/jwks</c>.</summary>
    public async Task<Dictionary<string, object>> JwksAsync(CancellationToken ct)
    {
        var (rsa, keyId) = await KeyAsync(ct);
        var p = rsa.ExportParameters(includePrivateParameters: false);
        var jwk = new Dictionary<string, string>
        {
            ["kty"] = "RSA",
            ["use"] = "sig",
            ["alg"] = "RS256",
            ["kid"] = keyId,
            ["n"] = OidcProvider.Base64Url(p.Modulus!),
            ["e"] = OidcProvider.Base64Url(p.Exponent!),
        };
        return new Dictionary<string, object> { ["keys"] = new[] { jwk } };
    }

    /// <summary>Identifiant de cle : empreinte RFC 7638.</summary>
    private static string Thumbprint(RSA rsa)
    {
        var p = rsa.ExportParameters(includePrivateParameters: false);
        string canonical = "{\"e\":\"" + OidcProvider.Base64Url(p.Exponent!) + "\",\"kty\":\"RSA\",\"n\":\"" + OidcProvider.Base64Url(p.Modulus!) + "\"}";
        return OidcProvider.Base64Url(SHA256.HashData(Encoding.ASCII.GetBytes(canonical)));
    }
}

/// <summary>
/// L'identite que voit une application. <c>sub</c> : le numero du compte, jamais reattribue. Les comptes n'ont pas d'adresse de courriel dans ce produit : celle-ci est synthetique, stable,
/// sans valeur de messagerie, et <c>email_verified</c> n'est donc jamais affirme.
/// </summary>
internal static class OidcIdentity
{
    public static string Subject(UserRow user) => user.Id.ToString(CultureInfo.InvariantCulture);

    public static string Name(UserRow user) => string.IsNullOrWhiteSpace(user.DisplayName) ? user.Username : user.DisplayName;

    public static string Email(UserRow user, string domain) => LocalPart(user.Username, user.Id) + "@" + domain;

    /// <summary>
    /// Identifiant en minuscules si c'est deja une partie locale correcte (« julie »). Sinon lettres sans accent, le reste en tirets, suivi de « +numero du compte » : deux identifiants
    /// qui se ramenent au meme texte (« Éric », « Eric ») ne se confondent pas, et le signe + ne vient jamais du premier cas.
    /// </summary>
    public static string LocalPart(string username, int id)
    {
        string lowered = username.Trim().ToLowerInvariant();
        var text = new StringBuilder(lowered.Length);
        foreach (char c in lowered.Normalize(NormalizationForm.FormD))
        {
            if (CharUnicodeInfo.GetUnicodeCategory(c) == UnicodeCategory.NonSpacingMark) continue;
            text.Append(char.IsAsciiLetterOrDigit(c) || c is '.' or '_' or '-' ? c : '-');
        }
        string clean = text.ToString();
        while (clean.Contains("..", StringComparison.Ordinal)) clean = clean.Replace("..", ".", StringComparison.Ordinal);
        clean = clean.Trim('.', '-');
        if (clean == lowered && clean.Length is > 0 and <= 64) return clean;
        string suffix = "+" + id.ToString(CultureInfo.InvariantCulture);
        if (clean.Length == 0) clean = "compte";
        if (clean.Length > 64 - suffix.Length) clean = clean[..(64 - suffix.Length)].TrimEnd('.', '-');
        return clean + suffix;
    }
}
