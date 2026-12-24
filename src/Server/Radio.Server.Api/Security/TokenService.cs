using System.Security.Claims;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>
/// Jetons porteurs au format JWT (HS256), emis et verifies ici sans dependance externe : en-tete et charge utile en
/// base64url, signature HMAC-SHA256 avec un secret serveur genere au premier demarrage et conserve en base
/// (ServerSettings) pour survivre aux redemarrages et etre partage par plusieurs instances sur la meme base.
/// </summary>
public sealed class TokenService
{
    public const string SettingKey = "api.jwt.secret";
    private readonly byte[] _secret;
    private readonly TimeSpan _lifetime;

    public TokenService(byte[] secret, TimeSpan? lifetime = null)
    {
        if (secret.Length < 32) throw new ArgumentException("Secret de 32 octets minimum.");
        _secret = secret;
        _lifetime = lifetime ?? TimeSpan.FromHours(12);
    }

    /// <summary>Charge (ou cree) le secret en base ; un secret explicite (configuration) est prioritaire.</summary>
    public static async Task<TokenService> CreateAsync(Func<RadioDbContext> db, string? configuredSecret = null, TimeSpan? lifetime = null, CancellationToken ct = default)
    {
        if (!string.IsNullOrWhiteSpace(configuredSecret)) return new TokenService(SHA256.HashData(Encoding.UTF8.GetBytes(configuredSecret)), lifetime);
        using var ctx = db();
        var row = await ctx.ServerSettings.FirstOrDefaultAsync(s => s.Key == SettingKey, ct);
        if (row is null)
        {
            row = new ServerSettingRow { Key = SettingKey, Value = Convert.ToBase64String(RandomNumberGenerator.GetBytes(48)) };
            ctx.ServerSettings.Add(row);
            await ctx.SaveChangesAsync(ct);
        }
        return new TokenService(Convert.FromBase64String(row.Value), lifetime);
    }

    /// <summary>Cle de 32 octets derivee du secret de l'API pour un usage donne (HKDF) : le secret de signature des jetons n'est jamais employe tel quel ailleurs (ADR-0056).</summary>
    public byte[] DeriveKey(string purpose) => HKDF.DeriveKey(HashAlgorithmName.SHA256, _secret, 32, info: Encoding.UTF8.GetBytes(purpose));

    /// <param name="sessionId">Session du poste (contrat 1.23, <see cref="SessionService"/>) : ecrite dans « sid » ; null pour un jeton sans session (tests, outils).</param>
    public string Issue(UserRow user, out DateTime expiresUtc, string? sessionId = null)
    {
        var now = DateTimeOffset.UtcNow;
        expiresUtc = now.Add(_lifetime).UtcDateTime;
        // role et stations ne decident plus de rien ici : une image plus ancienne, apres un retour arriere, les exige pour reconnaitre ce jeton (ADR-0059).
        var payload = new Dictionary<string, object?>
        {
            ["sub"] = user.Id.ToString(),
            ["name"] = user.Username,
            ["display"] = user.DisplayName,
            ["role"] = user.Role.ToString(),
            ["stations"] = user.AllowedStations,
            ["iat"] = now.ToUnixTimeSeconds(),
            ["exp"] = new DateTimeOffset(expiresUtc).ToUnixTimeSeconds(),
            ["contract"] = ContractVersion.Major,
        };
        if (sessionId is not null) payload[SessionService.SessionClaim] = sessionId;
        string header = B64(Encoding.UTF8.GetBytes("{\"alg\":\"HS256\",\"typ\":\"JWT\"}"));
        string body = B64(JsonSerializer.SerializeToUtf8Bytes(payload));
        string signature = B64(HMACSHA256.HashData(_secret, Encoding.ASCII.GetBytes(header + "." + body)));
        return header + "." + body + "." + signature;
    }

    /// <summary>Valide signature et expiration ; retourne le principal ou null.</summary>
    public ClaimsPrincipal? Validate(string token)
    {
        try
        {
            var parts = token.Split('.');
            if (parts.Length != 3) return null;
            var expected = HMACSHA256.HashData(_secret, Encoding.ASCII.GetBytes(parts[0] + "." + parts[1]));
            var actual = FromB64(parts[2]);
            if (!CryptographicOperations.FixedTimeEquals(expected, actual)) return null;
            using var doc = JsonDocument.Parse(FromB64(parts[1]));
            var root = doc.RootElement;
            if (root.GetProperty("exp").GetInt64() < DateTimeOffset.UtcNow.ToUnixTimeSeconds()) return null;
            var claims = new List<Claim>
            {
                new(ClaimTypes.NameIdentifier, root.GetProperty("sub").GetString() ?? ""),
                new(ClaimTypes.Name, root.GetProperty("name").GetString() ?? ""),
                new("display", root.TryGetProperty("display", out var d) ? d.GetString() ?? "" : ""),
            };
            // Session du poste (contrat 1.23) et emission : l'etat de la session (code du telephone attendu, deconnexion) se lit par elles (SessionService).
            if (root.TryGetProperty(SessionService.SessionClaim, out var sid) && sid.ValueKind == JsonValueKind.String) claims.Add(new Claim(SessionService.SessionClaim, sid.GetString() ?? ""));
            if (root.TryGetProperty("iat", out var iat) && iat.ValueKind == JsonValueKind.Number)
                claims.Add(new Claim(SessionService.IssuedClaim, iat.GetInt64().ToString(System.Globalization.CultureInfo.InvariantCulture)));
            return new ClaimsPrincipal(new ClaimsIdentity(claims, "Bearer", ClaimTypes.Name, ClaimTypes.Role));
        }
        catch (Exception) { return null; }
    }

    private static string B64(byte[] bytes) => Convert.ToBase64String(bytes).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    private static byte[] FromB64(string s)
    {
        string p = s.Replace('-', '+').Replace('_', '/');
        switch (p.Length % 4) { case 2: p += "=="; break; case 3: p += "="; break; }
        return Convert.FromBase64String(p);
    }
}

/// <summary>Identite d'un principal. Ses droits ne sont jamais lus dans un jeton : ils viennent d'<see cref="AccessService"/>, pour qu'un droit retire s'applique a une session ouverte (ADR-0059).</summary>
public static class PrincipalExtensions
{
    public static string UserName(this ClaimsPrincipal p) => p.FindFirstValue(ClaimTypes.Name) ?? "?";
    public static string DisplayName(this ClaimsPrincipal p) => p.FindFirstValue("display") is { Length: > 0 } d ? d : p.UserName();
    public static int UserId(this ClaimsPrincipal p) => int.TryParse(p.FindFirstValue(ClaimTypes.NameIdentifier), System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.InvariantCulture, out var id) ? id : 0;
}
