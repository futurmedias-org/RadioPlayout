using Microsoft.AspNetCore.Http;

namespace Radio.Server.Api.Admin;

/// <summary>
/// Theme de l'administration web (ADR-0044) : la preference du systeme par defaut, ou clair / sombre force par le navigateur. Le choix tient dans un cookie, lu par le serveur :
/// pas de script (CSP inchangee), pas d'eclair du mauvais theme au chargement, et la page de connexion le connait aussi. Rien de sensible : une preference d'affichage, sans lien
/// avec le compte, d'ou <see cref="SameSiteMode.Lax"/> (un lien ouvert depuis un autre site garde le theme).
/// </summary>
internal static class AdminTheme
{
    public const string CookieName = "radio_theme";
    public const string Light = "light";
    public const string Dark = "dark";

    /// <summary>« light » ou « dark » si le navigateur a force un theme ; null = preference du systeme. Toute autre valeur de cookie est ignoree.</summary>
    public static string? Of(HttpContext ctx) => ctx.Request.Cookies[CookieName] is Light or Dark ? ctx.Request.Cookies[CookieName] : null;

    /// <summary>Attribut de la balise html des pages ecrites a la main (formulaire expire, connexion chiffree requise).</summary>
    public static string HtmlAttribute(HttpContext ctx) => Of(ctx) is { } theme ? $" data-theme=\"{theme}\"" : "";

    /// <summary>Retient le choix un an, ou l'efface pour revenir a la preference du systeme (toute autre valeur).</summary>
    public static void Save(HttpContext ctx, string? mode)
    {
        var options = new CookieOptions { Path = AdminWeb.BasePath, HttpOnly = true, SameSite = SameSiteMode.Lax, Secure = ctx.Request.IsHttps, IsEssential = true };
        if (mode is Light or Dark)
        {
            options.MaxAge = TimeSpan.FromDays(365);
            ctx.Response.Cookies.Append(CookieName, mode, options);
        }
        else ctx.Response.Cookies.Delete(CookieName, options);
    }

    /// <summary>Page a rouvrir apres le choix : celle ou l'on est, sans gestionnaire de formulaire (une page rendue apres un envoi se rouvre en lecture).</summary>
    public static string ReturnPath(HttpContext ctx)
    {
        var query = ctx.Request.Query.Where(q => !q.Key.Equals("handler", StringComparison.OrdinalIgnoreCase)).SelectMany(q => q.Value.Select(v => Uri.EscapeDataString(q.Key) + "=" + Uri.EscapeDataString(v ?? "")));
        string text = string.Join("&", query);
        return ctx.Request.Path + (text.Length == 0 ? "" : "?" + text);
    }

    /// <summary>Retour sur : un chemin de l'administration, jamais un autre site ; le tableau de bord sinon.</summary>
    public static string SafeReturn(string? rd)
    {
        string value = rd?.Trim() ?? "";
        bool ok = (value == AdminWeb.BasePath || value.StartsWith(AdminWeb.BasePath + "/", StringComparison.Ordinal) || value.StartsWith(AdminWeb.BasePath + "?", StringComparison.Ordinal))
            && !value.Contains('\\') && !value.Contains("..", StringComparison.Ordinal) && !value.Any(char.IsControl);
        return ok ? value : AdminWeb.BasePath;
    }
}
