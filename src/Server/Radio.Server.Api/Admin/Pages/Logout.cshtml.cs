using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Mvc;

using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>Deconnexion (POST seulement, jeton antiforgery) : le cookie de session est efface, l'action est auditee.</summary>
[SignedInPage("fermer sa propre session")]
public sealed class LogoutModel : AdminPageModel
{
    public override string Title => "Déconnexion";

    public IActionResult OnGet() => Redirect("/admin");

    public async Task<IActionResult> OnPostAsync()
    {
        await AuditAsync("logout", null, LoginModel.AuditClient);
        await HttpContext.SignOutAsync(AdminAuth.Scheme);
        return Redirect("/admin/login?sortie=true");
    }
}
