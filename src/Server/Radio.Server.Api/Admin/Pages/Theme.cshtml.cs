using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Mvc.RazorPages;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Choix du theme (POST, jeton antiforgery comme tout formulaire) : systeme, clair ou sombre, retenu par ce navigateur (<see cref="AdminTheme"/>). Ouvert sans session : la page de
/// connexion le propose. La politique reste posee pour lire la session quand il y en a une : le jeton d'une page ouverte en session est lie au compte.
/// </summary>
[PublicPage("le thème de son propre navigateur, proposé aussi sur la page de connexion")]
[Authorize(Policy = AdminAuth.PolicySignedIn)]
[AllowAnonymous]
public sealed class ThemeModel : PageModel
{
    public IActionResult OnGet() => Redirect(AdminWeb.BasePath);

    public IActionResult OnPost(string? mode, string? rd)
    {
        AdminTheme.Save(HttpContext, mode);
        return Redirect(AdminTheme.SafeReturn(rd));
    }
}
