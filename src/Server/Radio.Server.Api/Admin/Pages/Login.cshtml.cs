using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Connexion a l'administration web : memes comptes que le poste, meme limitation des tentatives que <c>/api/auth/login</c>, meme audit
/// (action « login », detail « administration web »). <c>rd</c> = page a rouvrir ensuite (chemin local seulement : jamais un autre site). Un mot de passe bon ne suffit pas
/// quand la double authentification est exigee (ADR-0056) : la suite passe par <see cref="LoginCodeModel"/> ou <see cref="LoginEnrolModel"/>, sans session avant le code.
/// </summary>
[AllowAnonymous]
[PublicPage("connexion par mot de passe")]
public sealed class LoginModel : PageModel
{
    public const string AuditClient = "administration web";

    [BindProperty] public string? Username { get; set; }
    [BindProperty] public string? Password { get; set; }
    [BindProperty(SupportsGet = true, Name = "rd")] public string? ReturnPath { get; set; }

    public string? Error { get; private set; }
    public string? Notice { get; private set; }

    public async Task<IActionResult> OnGetAsync(bool? sortie, bool? expire)
    {
        var current = await HttpContext.AuthenticateAsync(AdminAuth.Scheme);
        if (current.Succeeded) return LocalRedirect(SafeReturn(ReturnPath));
        if (sortie == true) Notice = "Vous êtes déconnecté.";
        else if (expire == true) Notice = TotpGuide.ChallengeExpired;
        return Page();
    }

    public async Task<IActionResult> OnPostAsync()
    {
        var services = HttpContext.RequestServices;
        var throttle = services.GetRequiredService<LoginThrottle>();
        var users = services.GetRequiredService<UserService>();
        var audit = services.GetRequiredService<AuditService>();
        var totp = services.GetRequiredService<TotpService>();
        string remote = HttpContext.Connection.RemoteIpAddress?.ToString() ?? "?";
        string name = (Username ?? "").Trim();
        if (name.Length == 0 || string.IsNullOrEmpty(Password))
        {
            Error = "Indiquez votre identifiant et votre mot de passe.";
            return Page();
        }
        if (name.Length > 64 || Password.Length > UserService.MaxPasswordLength)
        {
            Error = "Identifiants refusés.";
            return Page();
        }
        if (throttle.RetryAfter(remote, name) is { } wait)
        {
            await audit.LogAsync(name, "login", null, $"{AuditClient} : refusé, trop de tentatives", remote, success: false);
            Response.StatusCode = StatusCodes.Status429TooManyRequests;
            Response.Headers.RetryAfter = ((int)Math.Ceiling(wait.TotalSeconds)).ToString(System.Globalization.CultureInfo.InvariantCulture);
            Error = $"Trop d'échecs de connexion depuis cette adresse : réessayez dans {LoginThrottle.Describe(wait)}.";
            return Page();
        }
        var user = await users.CheckPasswordAsync(name, Password, HttpContext.RequestAborted);
        if (user is null)
        {
            throttle.Failure(remote, name);
            await audit.LogAsync(name, "login", null, AuditClient, remote, success: false);
            await Task.Delay(400); // freine la force brute, comme /api/auth/login
            Error = "Identifiants refusés.";
            return Page();
        }
        // Second facteur (ADR-0056) : ni session, ni remise a zero des echecs avant le code ; seulement le jeton court de cette etape.
        var step = await totp.NextStepAsync(user, HttpContext.RequestAborted);
        if (step != TotpStep.None)
        {
            AdminAuth.SetChallenge(HttpContext, totp.IssueChallenge(user, step), step == TotpStep.Enroll ? TotpService.EnrollLifetime : TotpService.VerifyLifetime);
            string page = step == TotpStep.Enroll ? "/admin/login/enrolement" : "/admin/login/code";
            return LocalRedirect(string.IsNullOrEmpty(ReturnPath) ? page : page + "?rd=" + Uri.EscapeDataString(ReturnPath));
        }
        throttle.Success(remote, name);
        await SignInAsync(HttpContext, user, users, audit, remote);
        return LocalRedirect(SafeReturn(ReturnPath));
    }

    /// <summary>Ouvre la session et note la connexion : dernier geste d'une connexion, avec ou sans code.</summary>
    internal static async Task SignInAsync(HttpContext ctx, Data.UserRow user, UserService users, AuditService audit, string remote)
    {
        await users.TouchLoginAsync(user, ctx.RequestAborted);
        await ctx.SignInAsync(AdminAuth.Scheme, AdminAuth.Principal(user, DateTime.UtcNow), new AuthenticationProperties { IsPersistent = false, AllowRefresh = true });
        await audit.LogAsync(user.Username, "login", null, AuditClient, remote);
    }

    public string SafeReturn(string? rd) => AdminAuth.SafeReturn(rd, Request);
}
