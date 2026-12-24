using System.Globalization;
using System.Net;
using System.Security.Claims;
using System.Text;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Http.Features;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Security;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api.Oidc;

/// <summary>
/// Fournisseur OpenID Connect pour les applications declarees : code d'autorisation seulement, et la connexion n'aboutit que si la session de l'administration web est valide. Routes hors de
/// <c>/api</c> (ni contrat, ni jeton des postes), montees seulement s'il y a une declaration.
/// <para>
/// Le cookie de session est SameSite=Strict : sur une navigation venue d'un autre site, il n'arrive pas. <c>authorize</c> sans cookie rend donc une page de relais, dont le rafraichissement part
/// du serveur lui-meme et porte le cookie s'il y en a un. <c>relais=1</c> marque ce second passage : sans cookie cette fois, il faut vraiment se connecter. <c>relais=2</c> marque le retour de la
/// page de connexion : un relais de plus, car Chromium applique le <c>form-action 'self'</c> de cette page a toute la chaine de redirections de son formulaire, et refuserait d'aller jusqu'a
/// l'application. Chaque boucle passe par un formulaire a remplir : rien ne tourne tout seul.
/// </para>
/// </summary>
internal static class OidcEndpoints
{
    public const string BasePath = "/oidc";
    public const string AuthorizePath = BasePath + "/authorize";
    public const string TokenPath = BasePath + "/token";
    public const string UserInfoPath = BasePath + "/userinfo";
    public const string JwksPath = BasePath + "/jwks";
    public const string DiscoveryPath = "/.well-known/openid-configuration";

    private const string RelayParameter = "relais";
    private const string AuditConnection = "oidc.connexion";
    private const string AuditToken = "oidc.jeton";
    private const int MaxFormBytes = 16 * 1024;

    private static readonly string[] SupportedScopes = { "openid", "profile", "email" };

    public static void Map(WebApplication app, OidcProvider provider, ILogger log)
    {
        var options = provider.Options;
        // Une panne de ce module reste une reponse d'erreur et une ligne au journal (le type et le message, sans le contenu de la requete).
        Delegate Guarded(Func<HttpContext, Task<IResult>> body, Func<HttpContext, IResult> failure) => async (HttpContext ctx) =>
        {
            try { return await body(ctx); }
            catch (OperationCanceledException) { return Results.StatusCode(StatusCodes.Status499ClientClosedRequest); }
            catch (Exception ex)
            {
                log.LogError("OIDC : erreur {Type} : {Message}", ex.GetType().Name, ex.Message);
                return failure(ctx);
            }
        };
        app.MapGet(AuthorizePath, Guarded(ctx => AuthorizeAsync(ctx, provider), ctx => Page(ctx, StatusCodes.Status500InternalServerError, "Connexion impossible", "Le serveur n'a pas pu traiter cette demande. Réessayez dans un instant."))).AllowAnonymous().Public("la session de l'administration et applications.<id> sont vérifiées ici, dans le gestionnaire");
        app.MapPost(TokenPath, Guarded(ctx => TokenAsync(ctx, provider), ctx => Failure(ctx, StatusCodes.Status500InternalServerError, "server_error"))).AllowAnonymous().DisableAntiforgery().OwnCredential("secret de l'application et code d'autorisation ; droit relu à l'échange");
        app.MapMethods(UserInfoPath, new[] { HttpMethods.Get, HttpMethods.Post }, Guarded(ctx => UserInfoAsync(ctx, provider), ctx => Failure(ctx, StatusCodes.Status503ServiceUnavailable, "temporarily_unavailable"))).AllowAnonymous().DisableAntiforgery().OwnCredential("jeton d'accès de l'application ; droit relu à chaque appel");
        app.MapGet(JwksPath, Guarded(async ctx =>
        {
            ctx.Response.Headers.CacheControl = "public, max-age=300";
            return Results.Json(await provider.Signer.JwksAsync(ctx.RequestAborted));
        }, ctx => Failure(ctx, StatusCodes.Status503ServiceUnavailable, "temporarily_unavailable"))).AllowAnonymous().Public("clés publiques de signature");
        app.MapGet(DiscoveryPath, (HttpContext ctx) =>
        {
            ctx.Response.Headers.CacheControl = "public, max-age=300";
            return Results.Json(new Dictionary<string, object>
            {
                ["issuer"] = options.Issuer,
                ["authorization_endpoint"] = options.Issuer + AuthorizePath,
                ["token_endpoint"] = options.Issuer + TokenPath,
                ["userinfo_endpoint"] = options.Issuer + UserInfoPath,
                ["jwks_uri"] = options.Issuer + JwksPath,
                ["response_types_supported"] = new[] { "code" },
                ["response_modes_supported"] = new[] { "query" },
                ["grant_types_supported"] = new[] { "authorization_code" },
                ["subject_types_supported"] = new[] { "public" },
                ["id_token_signing_alg_values_supported"] = new[] { "RS256" },
                ["scopes_supported"] = SupportedScopes,
                ["token_endpoint_auth_methods_supported"] = new[] { "client_secret_basic", "client_secret_post" },
                ["claims_supported"] = new[] { "iss", "sub", "aud", "exp", "iat", "auth_time", "nonce", "azp", "name", "preferred_username", "email" },
                ["code_challenge_methods_supported"] = new[] { "S256" },
                ["request_parameter_supported"] = false,
                ["request_uri_parameter_supported"] = false,
            });
        }).AllowAnonymous().Public("description publique du fournisseur");
    }

    // ------------------------------------------------------------------ authorize

    private static async Task<IResult> AuthorizeAsync(HttpContext ctx, OidcProvider provider)
    {
        var audit = ctx.RequestServices.GetRequiredService<AuditService>();
        var q = ctx.Request.Query;
        string? remote = Remote(ctx);

        // D'abord l'application et son adresse de retour : tant qu'elles ne sont pas sures, on ne renvoie personne nulle part.
        var client = provider.Find(One(q, "client_id"));
        if (client is null || !string.Equals(One(q, "redirect_uri"), client.RedirectUri, StringComparison.Ordinal))
        {
            await audit.LogAsync("?", AuditConnection, null, client is null ? "refusée : application inconnue" : $"{client.Id} : refusée, adresse de retour non déclarée", remote, success: false);
            return Page(ctx, StatusCodes.Status400BadRequest, "Demande refusée", "Cette application n'est pas déclarée sur ce serveur, ou l'adresse de retour demandée n'est pas la sienne.");
        }

        string? state = One(q, "state");
        IResult Deny(string error, string description) => RedirectTo(ctx, WithQuery(client.RedirectUri, ("error", error), ("error_description", description), ("state", state)));
        if (q.Any(p => p.Value.Count > 1)) return Deny("invalid_request", "paramètre répété");
        if (One(q, "request") is not null) return Deny("request_not_supported", "paramètre request non pris en charge");
        if (One(q, "request_uri") is not null) return Deny("request_uri_not_supported", "paramètre request_uri non pris en charge");
        if (One(q, "response_type") != "code") return Deny("unsupported_response_type", "seul le code d'autorisation est pris en charge");
        if (One(q, "response_mode") is { } mode && mode != "query") return Deny("invalid_request", "response_mode non pris en charge");
        var asked = (One(q, "scope") ?? "").Split(' ', StringSplitOptions.RemoveEmptyEntries);
        if (!asked.Contains("openid")) return Deny("invalid_scope", "le scope openid est obligatoire");
        string? challenge = One(q, "code_challenge");
        if (challenge is not null && (One(q, "code_challenge_method") != "S256" || challenge.Length is < 43 or > 128)) return Deny("invalid_request", "PKCE : seule la méthode S256 est prise en charge");
        var prompt = (One(q, "prompt") ?? "").Split(' ', StringSplitOptions.RemoveEmptyEntries);

        var session = await ctx.AuthenticateAsync(AdminAuth.Scheme);
        string relay = One(q, RelayParameter) ?? "";
        if (!session.Succeeded || session.Principal is not { } principal)
        {
            // Sans cookie au premier passage : il est peut-etre retenu par SameSite. Le rafraichissement de la page de relais part d'ici et le porte s'il existe.
            if (relay.Length == 0) return RelayPage(ctx, client, q, "1");
            if (prompt.Contains("none")) return Deny("login_required", "aucune session ouverte");
            return RedirectTo(ctx, "/admin/login?rd=" + Uri.EscapeDataString(AuthorizeAddress(q, "2")));
        }
        // Retour du formulaire de connexion : une page de plus avant de quitter le serveur (form-action, voir le resume de la classe).
        if (relay == "2") return RelayPage(ctx, client, q, "1");

        var account = await ctx.RequestServices.GetRequiredService<UserService>().GetAsync(principal.UserId(), ctx.RequestAborted);
        var rights = await ctx.RequestServices.GetRequiredService<AccessService>().FreshAsync(principal, ctx.RequestAborted);
        if (!client.IsOpenTo(rights, account?.Role ?? UserRole.Observer))
        {
            await audit.LogAsync(principal.UserName(), AuditConnection, null, $"{client.Id} : refusée, droit {client.Permission} manquant", remote, success: false);
            return Deny("access_denied", "ce compte n'a pas accès à cette application");
        }
        var authTime = DateTime.TryParse(principal.FindFirstValue(AdminAuth.AuthTimeClaim), CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind, out var at) ? at.ToUniversalTime() : provider.UtcNow;
        bool tooOld = One(q, "max_age") is { } maxAge && (!int.TryParse(maxAge, NumberStyles.None, CultureInfo.InvariantCulture, out int seconds) || (provider.UtcNow - authTime).TotalSeconds > seconds);
        // La session existe mais l'application en demande une neuve : ce fournisseur ne sait pas la refaire sans fermer celle de l'administration.
        if (tooOld || prompt.Contains("login")) return Deny("login_required", "une nouvelle connexion est demandée");

        var grant = new OidcGrant(client.Id, client.RedirectUri, principal.UserId(), principal.FindFirstValue(AdminAuth.StampClaim) ?? "", SupportedScopes.Where(asked.Contains).ToList(), One(q, "nonce"), challenge, authTime);
        if (provider.IssueCode(grant) is not { } code) return Deny("temporarily_unavailable", "serveur saturé, réessayez dans un instant");
        await audit.LogAsync(principal.UserName(), AuditConnection, null, $"{client.Id} : accordée", remote);
        return RedirectTo(ctx, WithQuery(client.RedirectUri, ("code", code), ("state", state)));
    }

    /// <summary>Redirection posee a la main : Results.Redirect ecrit son adresse au journal, et celle-ci porte le code d'autorisation.</summary>
    private static IResult RedirectTo(HttpContext ctx, string address)
    {
        ctx.Response.Redirect(address);
        return Results.Empty;
    }

    /// <summary>Adresse d'authorize avec les memes parametres, reecrits par nos soins, et le marqueur du passage suivant.</summary>
    private static string AuthorizeAddress(IQueryCollection q, string relay)
    {
        var text = new StringBuilder(AuthorizePath).Append('?');
        foreach (var (key, values) in q)
        {
            if (key == RelayParameter) continue;
            foreach (string? value in values) text.Append(Uri.EscapeDataString(key)).Append('=').Append(Uri.EscapeDataString(value ?? "")).Append('&');
        }
        return text.Append(RelayParameter).Append('=').Append(relay).ToString();
    }

    private static IResult RelayPage(HttpContext ctx, OidcClient client, IQueryCollection q, string relay)
    {
        string next = WebUtility.HtmlEncode(AuthorizeAddress(q, relay));
        return Html(ctx, StatusCodes.Status200OK, "Connexion", $"<meta http-equiv=\"refresh\" content=\"0;url={next}\">",
            $"<h1>Connexion à {WebUtility.HtmlEncode(client.DisplayLabel)}</h1><p>Vérification de votre session sur ce serveur…</p><p><a class=\"btn btn-primary\" href=\"{next}\">Continuer</a></p>");
    }

    private static IResult Page(HttpContext ctx, int status, string title, string message)
        => Html(ctx, status, title, "", $"<h1>{WebUtility.HtmlEncode(title)}</h1><p>{WebUtility.HtmlEncode(message)}</p><p><a class=\"btn btn-primary\" href=\"{AdminWeb.BasePath}\">Revenir à l'administration</a></p>");

    private static IResult Html(HttpContext ctx, int status, string title, string head, string body)
        => Results.Content($"<!doctype html><html lang=\"fr\"{AdminTheme.HtmlAttribute(ctx)}><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex, nofollow\">{head}<title>{WebUtility.HtmlEncode(title)} · Radio Playout</title>"
            + $"<link rel=\"stylesheet\" href=\"{AdminAssets.Url("admin.css")}\"></head><body class=\"bare\"><main class=\"bare-card\">{body}</main></body></html>", "text/html; charset=utf-8", Encoding.UTF8, status);

    // ------------------------------------------------------------------ token

    private static async Task<IResult> TokenAsync(HttpContext ctx, OidcProvider provider)
    {
        NoStore(ctx);
        var audit = ctx.RequestServices.GetRequiredService<AuditService>();
        string? remote = Remote(ctx);
        if (!BackchannelAllowed(ctx, provider)) return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_request", "connexion chiffrée requise");
        if (ctx.Features.Get<IHttpMaxRequestBodySizeFeature>() is { IsReadOnly: false } size) size.MaxRequestBodySize = MaxFormBytes;
        if (!ctx.Request.HasFormContentType) return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_request", "formulaire attendu");
        IFormCollection form;
        try { form = await ctx.Request.ReadFormAsync(ctx.RequestAborted); }
        catch (Exception ex) when (ex is InvalidDataException or BadHttpRequestException or IOException) { return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_request", "formulaire illisible"); }

        bool basic = ReadBasic(ctx, out string? basicId, out string? basicSecret);
        if (basic && form.ContainsKey("client_secret")) return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_request", "un seul moyen d'authentifier l'application");
        string? clientId = basic ? basicId : Single(form, "client_id");
        string? secret = basic ? basicSecret : Single(form, "client_secret");
        var client = provider.Find(clientId);
        string who = client?.Id ?? "?";

        // Au-dela du seuil, refus sans regarder le secret.
        if (provider.Throttle.RetryAfter(remote, who) is { } wait)
        {
            await audit.LogAsync(who, AuditToken, null, "refusé : trop de tentatives", remote, success: false);
            ctx.Response.Headers.RetryAfter = ((int)Math.Ceiling(wait.TotalSeconds)).ToString(CultureInfo.InvariantCulture);
            return Failure(ctx, StatusCodes.Status429TooManyRequests, "invalid_request", "trop de tentatives");
        }
        bool secretMatches = provider.SecretMatches(client, secret);
        if (client is null || !secretMatches)
        {
            provider.Throttle.Failure(remote, who);
            await audit.LogAsync(who, AuditToken, null, client is null ? "refusé : application inconnue" : "refusé : mauvais secret", remote, success: false);
            if (basic) ctx.Response.Headers.WWWAuthenticate = "Basic realm=\"oidc\"";
            return Failure(ctx, StatusCodes.Status401Unauthorized, "invalid_client");
        }
        if (Single(form, "grant_type") != "authorization_code") return Failure(ctx, StatusCodes.Status400BadRequest, "unsupported_grant_type");

        string? code = Single(form, "code");
        var outcome = provider.Redeem(code, client.Id, Single(form, "redirect_uri"), Single(form, "code_verifier"), out var grant);
        if (outcome != OidcRedeem.Ok || grant is null)
        {
            provider.Throttle.Failure(remote, who);
            await audit.LogAsync(who, AuditToken, null, $"refusé : {Describe(outcome)}", remote, success: false);
            return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_grant");
        }

        // Le compte est relu : desactive, supprime, mot de passe change ou droit retire depuis la delivrance du code, plus rien.
        var users = ctx.RequestServices.GetRequiredService<UserService>();
        var user = await users.GetAsync(grant.UserId, ctx.RequestAborted);
        if (!StillAllowed(user, await users.AccessOfAsync(grant.UserId, ctx.RequestAborted), grant, client))
        {
            await audit.LogAsync(user?.Username ?? "?", AuditToken, null, $"{client.Id} : refusé, compte modifié depuis l'accord", remote, success: false);
            return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_grant");
        }

        var now = new DateTimeOffset(DateTime.SpecifyKind(provider.UtcNow, DateTimeKind.Utc));
        var lifetime = provider.Options.AccessTokenLifetimeValue;
        var claims = Claims(user!, grant.Scopes, provider);
        claims["iss"] = provider.Options.Issuer;
        claims["aud"] = client.Id;
        claims["azp"] = client.Id;
        claims["iat"] = now.ToUnixTimeSeconds();
        claims["exp"] = now.Add(lifetime).ToUnixTimeSeconds();
        claims["auth_time"] = new DateTimeOffset(DateTime.SpecifyKind(grant.AuthTimeUtc, DateTimeKind.Utc)).ToUnixTimeSeconds();
        if (grant.Nonce is not null) claims["nonce"] = grant.Nonce;
        string idToken = await provider.Signer.SignAsync(claims, ctx.RequestAborted);

        provider.Throttle.Success(remote, who);
        return Results.Json(new Dictionary<string, object>
        {
            ["access_token"] = provider.IssueAccessToken(code!, grant),
            ["token_type"] = "Bearer",
            ["expires_in"] = (long)lifetime.TotalSeconds,
            ["id_token"] = idToken,
            ["scope"] = string.Join(' ', grant.Scopes),
        });
    }

    // ------------------------------------------------------------------ userinfo

    private static async Task<IResult> UserInfoAsync(HttpContext ctx, OidcProvider provider)
    {
        NoStore(ctx);
        if (!BackchannelAllowed(ctx, provider)) return Failure(ctx, StatusCodes.Status400BadRequest, "invalid_request", "connexion chiffrée requise");
        string header = ctx.Request.Headers.Authorization.ToString();
        string? token = header.StartsWith("Bearer ", StringComparison.OrdinalIgnoreCase) ? header[7..].Trim() : null;
        var grant = provider.FindAccessToken(token);
        if (grant is null || provider.Find(grant.ClientId) is not { } client) return InvalidToken(ctx);
        var users = ctx.RequestServices.GetRequiredService<UserService>();
        var user = await users.GetAsync(grant.UserId, ctx.RequestAborted);
        if (!StillAllowed(user, await users.AccessOfAsync(grant.UserId, ctx.RequestAborted), grant, client))
        {
            provider.RevokeAccessToken(token!);
            return InvalidToken(ctx);
        }
        return Results.Json(Claims(user!, grant.Scopes, provider));
    }

    private static IResult InvalidToken(HttpContext ctx)
    {
        ctx.Response.Headers.WWWAuthenticate = "Bearer error=\"invalid_token\"";
        return Failure(ctx, StatusCodes.Status401Unauthorized, "invalid_token");
    }

    // ------------------------------------------------------------------ petits morceaux

    private static bool StillAllowed(UserRow? user, AccountAccess rights, OidcGrant grant, OidcClient client)
        => user is { IsEnabled: true } && AdminAuth.Stamp(user) == grant.Stamp && client.IsOpenTo(rights, user.Role);

    private static Dictionary<string, object?> Claims(UserRow user, IReadOnlyList<string> scopes, OidcProvider provider)
    {
        var claims = new Dictionary<string, object?> { ["sub"] = OidcIdentity.Subject(user) };
        if (scopes.Contains("profile"))
        {
            claims["name"] = OidcIdentity.Name(user);
            claims["preferred_username"] = user.Username;
        }
        if (scopes.Contains("email")) claims["email"] = OidcIdentity.Email(user, provider.Options.EmailDomain);
        return claims;
    }

    private static string Describe(OidcRedeem outcome) => outcome switch
    {
        OidcRedeem.Expired => "code expiré",
        OidcRedeem.Replayed => "code déjà utilisé, jeton retiré",
        OidcRedeem.WrongClient => "code d'une autre application",
        OidcRedeem.WrongRedirect => "adresse de retour différente",
        OidcRedeem.BadVerifier => "preuve PKCE fausse",
        _ => "code inconnu",
    };

    /// <summary>Le secret de l'application et le jeton ne voyagent en clair que si l'exploitant l'a voulu (application voisine dans le cluster) ; la boucle locale est toujours admise.</summary>
    private static bool BackchannelAllowed(HttpContext ctx, OidcProvider provider) => provider.Options.PlainBackchannel || AdminWeb.IsSecureEnough(ctx);

    private static bool ReadBasic(HttpContext ctx, out string? id, out string? secret)
    {
        id = secret = null;
        string header = ctx.Request.Headers.Authorization.ToString();
        if (!header.StartsWith("Basic ", StringComparison.OrdinalIgnoreCase)) return false;
        try
        {
            string decoded = Encoding.UTF8.GetString(Convert.FromBase64String(header[6..].Trim()));
            int colon = decoded.IndexOf(':');
            if (colon < 0) return true;
            // RFC 6749, 2.3.1 : les deux parties sont encodees en application/x-www-form-urlencoded.
            id = WebUtility.UrlDecode(decoded[..colon]);
            secret = WebUtility.UrlDecode(decoded[(colon + 1)..]);
        }
        catch (FormatException) { }
        return true;
    }

    private static string? One(IQueryCollection q, string name) => q.TryGetValue(name, out var v) && v.Count > 0 ? v[0] : null;

    private static string? Single(IFormCollection form, string name) => form.TryGetValue(name, out var v) && v.Count == 1 ? v[0] : null;

    private static string? Remote(HttpContext ctx) => ctx.Connection.RemoteIpAddress?.ToString();

    private static void NoStore(HttpContext ctx)
    {
        ctx.Response.Headers.CacheControl = "no-store";
        ctx.Response.Headers.Pragma = "no-cache";
    }

    private static IResult Failure(HttpContext ctx, int status, string error, string? description = null)
    {
        var body = new Dictionary<string, string> { ["error"] = error };
        if (description is not null) body["error_description"] = description;
        return Results.Json(body, statusCode: status);
    }

    private static string WithQuery(string address, params (string Name, string? Value)[] parameters)
    {
        var text = new StringBuilder(address);
        char separator = address.Contains('?') ? '&' : '?';
        foreach (var (name, value) in parameters)
        {
            if (value is null) continue;
            text.Append(separator).Append(name).Append('=').Append(Uri.EscapeDataString(value));
            separator = '&';
        }
        return text.ToString();
    }
}
