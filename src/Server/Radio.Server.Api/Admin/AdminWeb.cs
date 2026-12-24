using System.Net;
using System.Text.Encodings.Web;
using System.Text.Unicode;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Authentication.Cookies;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.DataProtection;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc.ApplicationParts;
using Microsoft.AspNetCore.Mvc.Razor.Compilation;
using Microsoft.AspNetCore.Routing;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.WebEncoders;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Admin;

/// <summary>
/// Administration web (ADR-0044), servie par le processus radio-server lui-meme sous <c>/admin</c>, sur les memes ecouteurs que l'API :
/// Razor Pages en rendu serveur, aucun JavaScript, aucun CDN. Memes comptes que le poste (<see cref="UserService"/>), session par cookie
/// (<see cref="AdminAuth"/>), antiforgery sur chaque formulaire, limitation des tentatives partagee avec <c>/api/auth/login</c>, audit de
/// chaque action, en-tetes de securite stricts. Point d'entree <c>/api/admin/auth-check</c> pour l'authentification externe d'un ingress.
/// </summary>
internal static class AdminWeb
{
    public const string BasePath = "/admin";
    public const string AuthCheckPath = "/api/admin/auth-check";

    /// <summary>CSP des pages : rien d'autre que la feuille de style et les polices du serveur ; ni script, ni cadre, ni formulaire ailleurs.</summary>
    public const string ContentSecurityPolicy = "default-src 'none'; style-src 'self'; font-src 'self'; img-src 'self' data:; media-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";

    public static void AddServices(IServiceCollection services, AuthenticationBuilder auth, ApiContext context)
    {
        // Cles de la protection des donnees en base : les sessions survivent au redemarrage et au remplacement du pod.
        services.AddDataProtection().SetApplicationName("radio-server")
            .AddKeyManagementOptions(o => o.XmlRepository = new DbXmlRepository(context.Db));

        auth.AddCookie(AdminAuth.Scheme, o =>
        {
            o.Cookie.Name = AdminAuth.CookieName;
            o.Cookie.HttpOnly = true;
            o.Cookie.SameSite = SameSiteMode.Strict;
            // Secure des que la requete est chiffree (https direct, ou ingress declare dans RADIO_TRUSTED_PROXIES) ; seul l'http local s'en passe.
            o.Cookie.SecurePolicy = CookieSecurePolicy.SameAsRequest;
            // « / » : l'authentification externe de l'ingress Stereo Tool (/stereotool/ du meme hote) doit le recevoir.
            o.Cookie.Path = "/";
            o.Cookie.IsEssential = true;
            o.ExpireTimeSpan = AdminAuth.IdleTimeout;
            o.SlidingExpiration = true;
            o.LoginPath = BasePath + "/login";
            o.LogoutPath = BasePath + "/logout";
            o.AccessDeniedPath = BasePath + "/refus";
            o.ReturnUrlParameter = "rd";
            o.Events.OnValidatePrincipal = AdminAuth.ValidateAsync;
            // Hors pages (auth-check), pas de redirection : 401 / 403 nus.
            o.Events.OnRedirectToLogin = c => Redirect(c, StatusCodes.Status401Unauthorized);
            o.Events.OnRedirectToAccessDenied = c => Redirect(c, StatusCodes.Status403Forbidden);
        });

        services.AddAuthorization(o =>
        {
            o.AddPolicy(AdminAuth.PolicySignedIn, p => p.AddAuthenticationSchemes(AdminAuth.Scheme).RequireAuthenticatedUser());
        });

        services.AddAntiforgery(o =>
        {
            o.Cookie.Name = "radio_af";
            o.Cookie.Path = BasePath;
            o.Cookie.HttpOnly = true;
            o.Cookie.SameSite = SameSiteMode.Strict;
            o.Cookie.SecurePolicy = CookieSecurePolicy.SameAsRequest;
            o.FormFieldName = "__af";
            o.SuppressXFrameOptionsHeader = true; // pose par Headers (DENY)
        });

        // Seules les pages de cet assemblage : la decouverte par defaut chercherait l'assemblage « radio-server » (absent des tests).
        var parts = new ApplicationPartManager();
        var assembly = typeof(AdminWeb).Assembly;
        parts.ApplicationParts.Add(new AssemblyPart(assembly));
        parts.ApplicationParts.Add(new CompiledRazorAssemblyPart(assembly));
        services.AddSingleton(parts);
        services.AddRazorPages(o =>
            {
                o.RootDirectory = "/Admin/Pages";
                o.Conventions.ConfigureFilter(new ExpiredFormFilter());
                // Les droits de chaque page et de chaque formulaire (ADR-0059) : meme service que l'API.
                o.Conventions.ConfigureFilter(new PageAccessFilter());
            })
            .AddCookieTempDataProvider(o =>
            {
                o.Cookie.Name = "radio_flash";
                o.Cookie.Path = BasePath;
                o.Cookie.HttpOnly = true;
                o.Cookie.SameSite = SameSiteMode.Strict;
                o.Cookie.SecurePolicy = CookieSecurePolicy.SameAsRequest;
                o.Cookie.IsEssential = true;
            });

        // Pages en francais : les lettres accentuees sortent telles quelles (UTF-8) ; <, >, &, guillemets et apostrophes restent encodes.
        services.Configure<WebEncoderOptions>(o => o.TextEncoderSettings = new TextEncoderSettings(UnicodeRanges.All));

        services.AddSingleton(sp => new ScanJobs(context.Db, context.Analyzer, sp.GetService<ILoggerFactory>()?.CreateLogger<ScanJobs>(), context.BeforeScanForTests));
    }

    /// <summary>
    /// Redirection relative (« /admin/login?rd=… ») : jamais un hote ou un schema reconstruit depuis la requete, qui peuvent differer derriere un
    /// mandataire ; hors des pages, 401 / 403 nus.
    /// </summary>
    private static Task Redirect(RedirectContext<CookieAuthenticationOptions> c, int apiStatus)
    {
        if (c.Request.Path.StartsWithSegments(BasePath))
            c.Response.Redirect(Uri.TryCreate(c.RedirectUri, UriKind.Absolute, out var abs) && abs.Scheme.StartsWith("http", StringComparison.Ordinal) ? abs.PathAndQuery : c.RedirectUri);
        else c.Response.StatusCode = apiStatus;
        return Task.CompletedTask;
    }

    /// <summary>
    /// Jeton antiforgery absent, faux, d'une autre session ou d'avant une reconnexion : 400 comme le veut ASP.NET Core, mais avec une page
    /// lisible plutot qu'une reponse vide (rien n'a ete fait, il suffit de recharger le formulaire).
    /// </summary>
    private sealed class ExpiredFormFilter : Microsoft.AspNetCore.Mvc.Filters.IAlwaysRunResultFilter
    {
        public void OnResultExecuting(Microsoft.AspNetCore.Mvc.Filters.ResultExecutingContext context)
        {
            if (context.Result is not Microsoft.AspNetCore.Mvc.Core.Infrastructure.IAntiforgeryValidationFailedResult) return;
            context.Result = new Microsoft.AspNetCore.Mvc.ContentResult
            {
                StatusCode = StatusCodes.Status400BadRequest,
                ContentType = "text/html; charset=utf-8",
                Content = $"<!doctype html><html lang=\"fr\"{AdminTheme.HtmlAttribute(context.HttpContext)}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Formulaire expiré</title>"
                    + $"<link rel=\"stylesheet\" href=\"{AdminAssets.Url("admin.css")}\"></head><body class=\"bare\"><main class=\"bare-card\"><h1>Formulaire expiré</h1>"
                    + "<p>Ce formulaire n'est plus valable (session renouvelée, ouvert dans un autre onglet, ou envoyé depuis une autre page) : rien n'a été modifié.</p>"
                    + "<p><a class=\"btn btn-primary\" href=\"/admin\">Revenir à l'administration</a></p></main></body></html>",
            };
        }

        public void OnResultExecuted(Microsoft.AspNetCore.Mvc.Filters.ResultExecutedContext context) { }
    }

    /// <summary>Vrai pour une requete chiffree, ou venue de la boucle locale (essais sur le serveur lui-meme).</summary>
    public static bool IsSecureEnough(HttpContext ctx) => ctx.Request.IsHttps || (ctx.Connection.RemoteIpAddress is { } ip && IPAddress.IsLoopback(ip));

    /// <summary>
    /// Pour tout <c>/admin</c> : en-tetes de securite (CSP stricte, nosniff, aucun cadre, pas de referent, pas de cache) et transport chiffre
    /// exige — un mot de passe ne traverse jamais le reseau en clair. HTTP en clair hors boucle locale : page d'explication (403), avec le lien
    /// https quand le serveur ecoute en TLS.
    /// </summary>
    public static async Task HeadersAndTransport(HttpContext ctx, Func<Task> next, TlsMaterial? tls)
    {
        var h = ctx.Response.Headers;
        h.ContentSecurityPolicy = ContentSecurityPolicy;
        h.XContentTypeOptions = "nosniff";
        h.XFrameOptions = "DENY";
        h["Referrer-Policy"] = "no-referrer";
        h["Cross-Origin-Opener-Policy"] = "same-origin";
        h["Cross-Origin-Resource-Policy"] = "same-origin";
        h["Permissions-Policy"] = "camera=(), microphone=(), geolocation=(), interest-cohort=()";
        bool asset = ctx.Request.Path.StartsWithSegments(AdminAssets.RequestPath);
        // Pages jamais en cache : pose au dernier moment, seulement si rien ne l'a fait (l'antiforgery pose deja « no-cache, no-store » sur
        // une page a formulaire, et avertit au journal s'il trouve une autre valeur).
        if (!asset) ctx.Response.OnStarting(() => { if (!ctx.Response.Headers.ContainsKey("Cache-Control")) ctx.Response.Headers.CacheControl = "no-store"; return Task.CompletedTask; });
        if (!asset && !IsSecureEnough(ctx))
        {
            ctx.Response.StatusCode = StatusCodes.Status403Forbidden;
            ctx.Response.ContentType = "text/html; charset=utf-8";
            string? https = tls is null ? null : $"https://{ctx.Request.Host.Host}:{tls.Port}{BasePath}/";
            await ctx.Response.WriteAsync(InsecurePage(https, AdminTheme.HtmlAttribute(ctx)));
            return;
        }
        await next();
    }

    private static string InsecurePage(string? httpsUrl, string themeAttribute)
    {
        string link = httpsUrl is null
            ? "<p>Ce serveur n'écoute pas en HTTPS : passez par l'ingress (ou le mandataire) qui chiffre la connexion, et déclarez-le dans <code>RADIO_TRUSTED_PROXIES</code>.</p>"
            : $"<p><a href=\"{WebUtility.HtmlEncode(httpsUrl)}\">{WebUtility.HtmlEncode(httpsUrl)}</a></p><p>Derrière un ingress qui chiffre la connexion, déclarez-le dans <code>RADIO_TRUSTED_PROXIES</code>.</p>";
        return $"<!doctype html><html lang=\"fr\"{themeAttribute}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Connexion chiffrée requise</title>"
            + $"<link rel=\"stylesheet\" href=\"{AdminAssets.Url("admin.css")}\"></head><body class=\"bare\"><main class=\"bare-card\"><h1>Connexion chiffrée requise</h1>"
            + "<p>L'administration du serveur ne s'ouvre que par une connexion chiffrée (HTTPS) : un mot de passe ne doit jamais traverser le réseau en clair.</p>"
            + link + "</main></body></html>";
    }

    public static void Map(WebApplication app, ApiContext context)
    {
        app.MapRazorPages();
        app.MapGet(AdminAssets.RequestPath + "/{name}", (string name, HttpContext ctx) => AdminAssets.Serve(name, ctx)).AllowAnonymous().Public("feuille de style et polices, pour la page de connexion aussi");
        // Authentification externe d'un ingress (auth-url d'ingress-nginx, chart Helm : stereoToolIngress) : 200 pour une session
        // valide qui a le droit traitement.regler (compte actif, mot de passe inchange, sur la station tenue), 401 sinon. Sans en-tete de contrat (un
        // ingress ne l'envoie pas), sans corps, jamais mis en cache ; le cookie de session est le seul moyen d'authentification accepte.
        app.MapMethods(AuthCheckPath, new[] { HttpMethods.Get, HttpMethods.Head }, async (HttpContext ctx) =>
        {
            ctx.Response.Headers.CacheControl = "no-store";
            var result = await ctx.AuthenticateAsync(AdminAuth.Scheme);
            // Plusieurs stations (ADR-0049) : l'interface Stereo Tool publiee directement n'est pas celle d'une station precise, seul qui a ce droit
            // sur toutes les stations y entre (les autres passent par le mandataire de chaque station, /admin/stereotool).
            bool ok = false;
            if (result.Succeeded && result.Principal is { } p)
            {
                var access = await ctx.RequestServices.GetRequiredService<AccessService>().ForAsync(p, ctx.RequestAborted);
                ok = context.Hosting.Mode == "single" && context.Runtime is { } single ? access.Can(Perm.TraitementRegler, single.StationCode) : access.CanEverywhere(Perm.TraitementRegler);
            }
            return Results.StatusCode(ok ? StatusCodes.Status200OK : StatusCodes.Status401Unauthorized);
        }).AllowAnonymous().OwnCredential("cookie de session lu ici : traitement.regler sur la station tenue, ou partout avec plusieurs stations", Perm.TraitementRegler);
    }
}
