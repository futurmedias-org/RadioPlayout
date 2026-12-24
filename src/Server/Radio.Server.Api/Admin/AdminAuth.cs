using System.Globalization;
using System.Security.Claims;
using System.Security.Cryptography;
using System.Text;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Authentication.Cookies;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Data;

namespace Radio.Server.Api.Admin;

/// <summary>
/// Session de l'administration web (ADR-0044) : cookie chiffre (protection des donnees d'ASP.NET Core, cles en base), HttpOnly, SameSite=Strict,
/// Secure des que la requete est chiffree, chemin « / » (l'authentification externe de l'ingress Stereo Tool le recoit aussi), expiration
/// glissante. Memes revendications que le jeton des postes, pour que <see cref="PrincipalExtensions"/> serve aux deux ; les droits n'y sont jamais lus (ADR-0059). 
/// Le cookie n'authentifie jamais <c>/api</c> (schema Bearer par defaut), sauf <c>/api/admin/auth-check</c> qui le lit explicitement.
/// </summary>
public static class AdminAuth
{
    public const string Scheme = "RadioAdmin";
    public const string CookieName = "radio_admin";
    public const string StampClaim = "stamp";
    public const string AuthTimeClaim = "auth_time";

    /// <summary>Toute session ouverte. Les droits de chaque page sont sur la page (<see cref="NeedAttribute"/>, <see cref="PageAccessFilter"/>).</summary>
    public const string PolicySignedIn = "admin-web";

    /// <summary>Inactivite au-dela de laquelle la session expire (renouvelee a chaque page passe la moitie).</summary>
    public static readonly TimeSpan IdleTimeout = TimeSpan.FromHours(2);
    /// <summary>Duree maximale d'une session, meme active : il faut alors se reconnecter.</summary>
    public static readonly TimeSpan MaxSession = TimeSpan.FromHours(12);

    /// <summary>Empreinte du mot de passe : la changer (ou le reinitialiser) ferme toutes les sessions ouvertes du compte.</summary>
    public static string Stamp(UserRow u) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(u.Id.ToString(CultureInfo.InvariantCulture) + "|" + u.PasswordHash)))[..20];

    public static ClaimsPrincipal Principal(UserRow u, DateTime authTimeUtc)
    {
        // Role et stations : une image plus ancienne, apres un retour arriere, relit ce cookie (ADR-0059) ; ici ils ne decident de rien.
        var claims = new List<Claim>
        {
            new(ClaimTypes.NameIdentifier, u.Id.ToString(CultureInfo.InvariantCulture)),
            new(ClaimTypes.Name, u.Username),
            new("display", u.DisplayName),
            new(ClaimTypes.Role, u.Role.ToString()),
            new("stations", u.AllowedStations),
            new(StampClaim, Stamp(u)),
            new(AuthTimeClaim, authTimeUtc.ToString("O", CultureInfo.InvariantCulture)),
        };
        return new ClaimsPrincipal(new ClaimsIdentity(claims, Scheme, ClaimTypes.Name, ClaimTypes.Role));
    }

    /// <summary>
    /// Cookie du jeton de deuxieme etape (ADR-0056), le temps de saisir un code ou de relier son telephone : il n'est lu que par les pages de cette etape (chemin /admin/login) et
    /// n'ouvre aucune session, contrairement a <see cref="CookieName"/>, pose seulement une fois le code accepte.
    /// </summary>
    public const string ChallengeCookie = "radio_2fa";
    private const string ChallengeCookiePath = "/admin/login";

    public static void SetChallenge(HttpContext ctx, string token, TimeSpan lifetime)
        => ctx.Response.Cookies.Append(ChallengeCookie, token, new CookieOptions { HttpOnly = true, SameSite = SameSiteMode.Strict, Secure = ctx.Request.IsHttps, Path = ChallengeCookiePath, MaxAge = lifetime, IsEssential = true });

    public static void ClearChallenge(HttpContext ctx)
        => ctx.Response.Cookies.Delete(ChallengeCookie, new CookieOptions { HttpOnly = true, SameSite = SameSiteMode.Strict, Secure = ctx.Request.IsHttps, Path = ChallengeCookiePath, IsEssential = true });

    /// <summary>
    /// Chemin de retour sur : un chemin local (« /admin/… », « /stereotool/… ») ; une adresse absolue n'est acceptee que vers ce meme hote (l'ingress peut la donner entiere) et
    /// reduite a son chemin. Tout le reste ramene au tableau de bord.
    /// </summary>
    public static string SafeReturn(string? rd, HttpRequest request)
    {
        const string fallback = "/admin";
        if (string.IsNullOrWhiteSpace(rd)) return fallback;
        string value = rd.Trim();
        if (Uri.TryCreate(value, UriKind.Absolute, out var abs) && (abs.Scheme == Uri.UriSchemeHttps || abs.Scheme == Uri.UriSchemeHttp))
        {
            if (!string.Equals(abs.Host, request.Host.Host, StringComparison.OrdinalIgnoreCase)) return fallback;
            value = abs.PathAndQuery;
        }
        bool local = value.StartsWith('/') && !value.StartsWith("//", StringComparison.Ordinal) && !value.StartsWith("/\\", StringComparison.Ordinal)
            && !value.Contains('\\') && !value.Any(char.IsControl);
        if (!local || value.StartsWith("/admin/login", StringComparison.OrdinalIgnoreCase) || value.StartsWith("/admin/logout", StringComparison.OrdinalIgnoreCase)) return fallback;
        return value;
    }

    /// <summary>
    /// Validation a chaque requete : le compte existe, est actif, son mot de passe n'a pas change et la session n'a pas depasse
    /// <see cref="MaxSession"/> ; sinon la session est fermee. Un nom modifie est repris tout de suite (cookie renouvele) ; les droits sont relus par <see cref="AccessService"/>.
    /// </summary>
    public static async Task ValidateAsync(CookieValidatePrincipalContext ctx)
    {
        var principal = ctx.Principal;
        if (principal is null) { ctx.RejectPrincipal(); return; }
        var users = ctx.HttpContext.RequestServices.GetRequiredService<UserService>();
        UserRow? row;
        try { row = await users.GetAsync(principal.UserId(), ctx.HttpContext.RequestAborted); }
        catch (Exception) { row = null; }
        bool expired = !DateTime.TryParse(principal.FindFirstValue(AuthTimeClaim), CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind, out var authTime)
            || DateTime.UtcNow - authTime.ToUniversalTime() > MaxSession;
        if (row is null || !row.IsEnabled || expired || principal.FindFirstValue(StampClaim) != Stamp(row))
        {
            ctx.RejectPrincipal();
            await ctx.HttpContext.SignOutAsync(Scheme);
            return;
        }
        if (principal.FindFirstValue(ClaimTypes.Role) != row.Role.ToString() || principal.FindFirstValue("stations") != row.AllowedStations
            || principal.FindFirstValue("display") != row.DisplayName || principal.UserName() != row.Username)
        {
            ctx.ReplacePrincipal(Principal(row, authTime.ToUniversalTime()));
            ctx.ShouldRenew = true;
        }
    }
}
