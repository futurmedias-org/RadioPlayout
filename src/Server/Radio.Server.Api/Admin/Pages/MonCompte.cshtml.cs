using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Mvc;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// « Mon compte » (tout role) : le compte connecte et le changement de son propre mot de passe (l'actuel est redemande). Le changement ferme
/// les autres sessions ouvertes du compte (empreinte du mot de passe dans le cookie) et garde celle-ci ; les jetons des postes restent valables
/// jusqu'a leur fin.
/// </summary>
[SignedInPage("son propre compte")]
public sealed class MonCompteModel : AdminPageModel
{
    public override string Title => "Mon compte";
    public override string Nav => "compte";

    public UserDto? Account { get; private set; }

    [BindProperty] public string? Current { get; set; }
    [BindProperty] public string? NewPassword { get; set; }
    [BindProperty] public string? Confirm { get; set; }

    /// <summary>Double authentification de ce compte (ADR-0056) ; null : rien de commence.</summary>
    public TotpAccountState? TotpState { get; private set; }
    /// <summary>Nouveaux codes de secours : affiches dans cette reponse-la seulement, jamais gardes.</summary>
    public IReadOnlyList<string>? NewRecoveryCodes { get; private set; }

    [BindProperty] public string? TotpCode { get; set; }

    public async Task OnGetAsync() => await LoadAsync();

    /// <summary>Codes de toutes les stations ; le resume les nomme quand une regle s'y limite.</summary>
    public IReadOnlyList<string> StationCodes { get; private set; } = Array.Empty<string>();
    public IReadOnlyList<AccessSummaryLine> SummaryLines { get; private set; } = Array.Empty<AccessSummaryLine>();
    public string ChangeNote => "Si un droit vient d'être modifié, il s'applique à vos sessions ouvertes en moins d'une minute.";

    private async Task LoadAsync()
    {
        StationCodes = (await new Radio.Server.Core.Administration.StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted)).Select(s => s.Code).ToList();
        SummaryLines = AccessSummary.Lines(Access, StationCodes);
        var row = await Users.GetAsync(User.UserId(), HttpContext.RequestAborted);
        Account = row is null ? null : await Users.DtoAsync(row, HttpContext.RequestAborted);
        TotpState = row is null ? null : (await Users.TotpStatesAsync(HttpContext.RequestAborted)).GetValueOrDefault(row.Id);
    }

    /// <summary>Nouveaux codes de secours, sur presentation d'un code frais de l'appli : les anciens ne valent plus. Pas de redirection : les codes s'affichent une seule fois, ici.</summary>
    public async Task<IActionResult> OnPostRecoveryAsync()
    {
        var totp = HttpContext.RequestServices.GetRequiredService<TotpService>();
        if (await Users.GetAsync(User.UserId(), HttpContext.RequestAborted) is not { } row) return Forbid();
        if (string.IsNullOrWhiteSpace(TotpCode))
        {
            Error = "Saisissez le code à 6 chiffres de votre appli.";
            await LoadAsync();
            return Page();
        }
        var result = await totp.RegenerateRecoveryCodesAsync(row, TotpCode, Remote, HttpContext.RequestAborted);
        if (result.Ok) NewRecoveryCodes = result.RecoveryCodes;
        else
        {
            Error = result.Outcome switch
            {
                TotpOutcome.Throttled => $"Trop d'échecs depuis cette adresse : réessayez dans {LoginThrottle.Describe(result.RetryAfter!.Value)}.",
                TotpOutcome.Replayed => TotpGuide.CodeReplayed,
                TotpOutcome.Unreadable => TotpGuide.Unreadable,
                _ => "Ce code n'est pas le bon. Recopiez celui affiché en ce moment par votre appli.",
            };
        }
        await LoadAsync();
        return Page();
    }

    public async Task<IActionResult> OnPostAsync()
    {
        if (NewPassword != Confirm)
        {
            Error = "Les deux saisies du nouveau mot de passe diffèrent.";
            await LoadAsync();
            return Page();
        }
        try
        {
            await Users.ChangePasswordAsync(User.UserId(), Current ?? "", NewPassword ?? "", HttpContext.RequestAborted);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("password.change", null, ex.Message, success: false);
            Error = ex.Message;
            await LoadAsync();
            return Page();
        }
        await AuditAsync("password.change", null, "mot de passe changé (administration web)");
        // Nouvelle empreinte : cette session est reemise, les autres sessions du compte ne passent plus la validation.
        if (await Users.GetAsync(User.UserId(), HttpContext.RequestAborted) is { } row)
            await HttpContext.SignInAsync(AdminAuth.Scheme, AdminAuth.Principal(row, DateTime.UtcNow));
        return Done("Mot de passe changé. Les autres sessions de ce compte dans l'administration web sont fermées.");
    }
}
