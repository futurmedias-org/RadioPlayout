using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Premiere connexion d'un compte sans appli reliee (ADR-0056) : les instructions pas a pas, le QR code, la cle, puis le premier code. L'enrolement n'est effectif qu'a ce code ; la session
/// s'ouvre alors, et les codes de secours s'affichent dans cette reponse-la, jamais gardes ni reaffiches. Recharger la page avant le code garde le meme QR code (meme cookie d'etape).
/// </summary>
[AllowAnonymous]
[PublicPage("deuxième étape de la connexion : le jeton court fait foi")]
public sealed class LoginEnrolModel : PageModel
{
    [BindProperty] public string? Code { get; set; }
    [BindProperty(SupportsGet = true, Name = "rd")] public string? ReturnPath { get; set; }

    public string? Error { get; private set; }
    public TotpEnrollmentDto? Enrollment { get; private set; }
    /// <summary>Codes de secours, a l'enrolement confirme : la page les montre a la place des instructions.</summary>
    public IReadOnlyList<string>? RecoveryCodes { get; private set; }
    public string NextUrl => AdminAuth.SafeReturn(ReturnPath, Request);

    private TotpService Totp => HttpContext.RequestServices.GetRequiredService<TotpService>();

    private LocalRedirectResult Expired()
    {
        AdminAuth.ClearChallenge(HttpContext);
        return LocalRedirect("/admin/login?expire=true" + (string.IsNullOrEmpty(ReturnPath) ? "" : "&rd=" + Uri.EscapeDataString(ReturnPath)));
    }

    public async Task<IActionResult> OnGetAsync()
    {
        if (Totp.ReadChallenge(Request.Cookies[AdminAuth.ChallengeCookie], TotpStep.Enroll) is not { } challenge || await Totp.ResolveAsync(challenge, HttpContext.RequestAborted) is not { } user) return Expired();
        return await ShowAsync(user, challenge);
    }

    /// <summary>La cle et le QR code de cette etape ; sans cle de chiffrement, seulement le message : rien n'est ecrit, jamais en clair.</summary>
    private async Task<IActionResult> ShowAsync(Data.UserRow user, TotpChallenge challenge)
    {
        try { Enrollment = await Totp.BeginEnrollmentAsync(user, challenge, HttpContext.RequestAborted); }
        catch (TotpKeyUnavailableException)
        {
            Error = TotpGuide.KeyUnavailable;
            return Page();
        }
        return Enrollment is null ? Expired() : Page();
    }

    public async Task<IActionResult> OnPostAsync()
    {
        if (Totp.ReadChallenge(Request.Cookies[AdminAuth.ChallengeCookie], TotpStep.Enroll) is not { } challenge || await Totp.ResolveAsync(challenge, HttpContext.RequestAborted) is not { } user) return Expired();
        string remote = HttpContext.Connection.RemoteIpAddress?.ToString() ?? "?";
        if (string.IsNullOrWhiteSpace(Code)) Error = "Saisissez le code à 6 chiffres de votre appli.";
        else
        {
            var result = await Totp.ConfirmEnrollmentAsync(user, challenge, Code, LoginModel.AuditClient, remote, HttpContext.RequestAborted);
            switch (result.Outcome)
            {
                case TotpOutcome.Accepted:
                    AdminAuth.ClearChallenge(HttpContext);
                    var services = HttpContext.RequestServices;
                    await LoginModel.SignInAsync(HttpContext, user, services.GetRequiredService<UserService>(), services.GetRequiredService<AuditService>(), remote);
                    RecoveryCodes = result.RecoveryCodes;
                    return Page();
                case TotpOutcome.Throttled:
                    Response.StatusCode = StatusCodes.Status429TooManyRequests;
                    Response.Headers.RetryAfter = ((int)Math.Ceiling(result.RetryAfter!.Value.TotalSeconds)).ToString(System.Globalization.CultureInfo.InvariantCulture);
                    Error = $"Trop d'échecs de connexion depuis cette adresse : réessayez dans {LoginThrottle.Describe(result.RetryAfter.Value)}.";
                    break;
                case TotpOutcome.Stale:
                    return Expired();
                default:
                    Error = TotpGuide.EnrollInvalid;
                    break;
            }
        }
        return await ShowAsync(user, challenge);
    }
}
