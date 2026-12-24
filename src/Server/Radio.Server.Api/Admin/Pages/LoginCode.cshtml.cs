using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Deuxieme etape de la connexion (ADR-0056) : le mot de passe a ete accepte, il reste le code a 6 chiffres de l'appli ou un code de secours. Sans le cookie de cette etape, retour a la
/// connexion ; aucune session avant le code accepte. Memes limitation et audit que le mot de passe, partages avec le poste.
/// </summary>
[AllowAnonymous]
[PublicPage("deuxième étape de la connexion : le jeton court fait foi")]
public sealed class LoginCodeModel : PageModel
{
    [BindProperty] public string? Code { get; set; }
    [BindProperty(SupportsGet = true, Name = "rd")] public string? ReturnPath { get; set; }

    public string? Error { get; private set; }

    private TotpService Totp => HttpContext.RequestServices.GetRequiredService<TotpService>();

    private async Task<Data.UserRow?> ChallengeUserAsync()
        => Totp.ReadChallenge(Request.Cookies[AdminAuth.ChallengeCookie], TotpStep.Verify) is { } challenge ? await Totp.ResolveAsync(challenge, HttpContext.RequestAborted) : null;

    private LocalRedirectResult Expired()
    {
        AdminAuth.ClearChallenge(HttpContext);
        return LocalRedirect("/admin/login?expire=true" + (string.IsNullOrEmpty(ReturnPath) ? "" : "&rd=" + Uri.EscapeDataString(ReturnPath)));
    }

    public async Task<IActionResult> OnGetAsync() => await ChallengeUserAsync() is null ? Expired() : Page();

    public async Task<IActionResult> OnPostAsync()
    {
        if (await ChallengeUserAsync() is not { } user) return Expired();
        if (string.IsNullOrWhiteSpace(Code))
        {
            Error = "Saisissez le code à 6 chiffres de votre appli.";
            return Page();
        }
        var services = HttpContext.RequestServices;
        string remote = HttpContext.Connection.RemoteIpAddress?.ToString() ?? "?";
        var result = await Totp.VerifyAsync(user, Code, LoginModel.AuditClient, remote, HttpContext.RequestAborted);
        switch (result.Outcome)
        {
            case TotpOutcome.Accepted:
            case TotpOutcome.AcceptedRecovery:
                AdminAuth.ClearChallenge(HttpContext);
                await LoginModel.SignInAsync(HttpContext, user, services.GetRequiredService<UserService>(), services.GetRequiredService<AuditService>(), remote);
                if (result.Outcome == TotpOutcome.AcceptedRecovery)
                {
                    // Lu par la mise en page au premier ecran apres la connexion.
                    TempData["Flash"] = TotpGuide.RecoveryLeft(result.RecoveryCodesLeft);
                    TempData["FlashKind"] = "warning";
                }
                return LocalRedirect(AdminAuth.SafeReturn(ReturnPath, Request));
            case TotpOutcome.Throttled:
                Response.StatusCode = StatusCodes.Status429TooManyRequests;
                Response.Headers.RetryAfter = ((int)Math.Ceiling(result.RetryAfter!.Value.TotalSeconds)).ToString(System.Globalization.CultureInfo.InvariantCulture);
                Error = $"Trop d'échecs de connexion depuis cette adresse : réessayez dans {LoginThrottle.Describe(result.RetryAfter.Value)}.";
                return Page();
            case TotpOutcome.Replayed:
                Error = TotpGuide.CodeReplayed;
                return Page();
            case TotpOutcome.Unreadable:
                Error = TotpGuide.Unreadable;
                return Page();
            case TotpOutcome.Stale:
                return Expired();
            default:
                Error = TotpGuide.CodeInvalid;
                return Page();
        }
    }
}
