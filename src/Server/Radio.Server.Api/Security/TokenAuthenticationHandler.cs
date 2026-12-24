using System.Text.Encodings.Web;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Options;

namespace Radio.Server.Api.Security;

/// <summary>Schema « Bearer » : jeton dans l'en-tete Authorization ou, pour les WebSockets (pas d'en-tetes cote navigateur), dans ?access_token=.</summary>
public sealed class TokenAuthenticationHandler : AuthenticationHandler<AuthenticationSchemeOptions>
{
    public const string SchemeName = "Bearer";
    private readonly TokenService _tokens;

    public TokenAuthenticationHandler(IOptionsMonitor<AuthenticationSchemeOptions> options, ILoggerFactory logger, UrlEncoder encoder, TokenService tokens)
        : base(options, logger, encoder) => _tokens = tokens;

    protected override Task<AuthenticateResult> HandleAuthenticateAsync()
    {
        string? token = null;
        string auth = Request.Headers.Authorization.ToString();
        if (auth.StartsWith("Bearer ", StringComparison.OrdinalIgnoreCase)) token = auth[7..].Trim();
        else if (Request.Query.TryGetValue("access_token", out var q)) token = q.ToString();
        if (string.IsNullOrEmpty(token)) return Task.FromResult(AuthenticateResult.NoResult());
        var principal = _tokens.Validate(token);
        return Task.FromResult(principal is null
            ? AuthenticateResult.Fail("jeton invalide ou expiré")
            : AuthenticateResult.Success(new AuthenticationTicket(principal, SchemeName)));
    }

    protected override Task HandleChallengeAsync(AuthenticationProperties properties)
    {
        Response.StatusCode = StatusCodes.Status401Unauthorized;
        Response.Headers.WWWAuthenticate = "Bearer realm=\"radio\"";
        return Response.WriteAsJsonAsync(new Radio.Contracts.ApiErrorDto("non authentifié", "jeton absent, invalide ou expiré"));
    }

    protected override Task HandleForbiddenAsync(AuthenticationProperties properties)
    {
        Response.StatusCode = StatusCodes.Status403Forbidden;
        return Response.WriteAsJsonAsync(new Radio.Contracts.ApiErrorDto("accès refusé", "votre compte n'a pas ce droit", null, Radio.Contracts.ApiErrorCodes.PermissionDenied));
    }
}
