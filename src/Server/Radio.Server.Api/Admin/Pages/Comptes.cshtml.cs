using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Comptes : liste et creation. Memes comptes que le poste et que <c>radio-server user</c> (<see cref="UserService"/> : PBKDF2, garde anti-escalade, regle du dernier super administrateur). Mot de passe initial saisi par
/// celui qui cree le compte (jamais genere puis affiche). Un compte neuf n'a aucun droit : ils se reglent sur sa page, ou se copient d'un autre compte (ADR-0059).
/// </summary>
[Need(Perm.ComptesVoir)]
public sealed class ComptesModel : AdminPageModel
{
    public override string Title => "Comptes";
    public override string Nav => "comptes";

    public List<UserDto> Accounts { get; private set; } = new();
    public List<StationInfo> AllStations { get; private set; } = new();
    public IReadOnlyList<string> StationCodes => AllStations.Select(s => s.Code).ToList();
    /// <summary>Double authentification par compte (ADR-0056) ; absent : rien de commence.</summary>
    public Dictionary<int, TotpAccountState> TotpStates { get; private set; } = new();

    [BindProperty] public string? NewUsername { get; set; }
    [BindProperty] public string? NewDisplayName { get; set; }
    [BindProperty] public string? NewPassword { get; set; }
    [BindProperty] public string? NewConfirm { get; set; }
    [BindProperty] public string? NewCopyFrom { get; set; }

    public async Task OnGetAsync() => await LoadAsync();

    private async Task LoadAsync()
    {
        Accounts = await Users.ListAsync(HttpContext.RequestAborted);
        TotpStates = await Users.TotpStatesAsync(HttpContext.RequestAborted);
        AllStations = await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted);
    }

    /// <summary>Les categories ou le compte a au moins un droit, en clair : ce qu'on lit d'un coup d'oeil dans la liste.</summary>
    public string RightsText(AccountAccess rights)
    {
        var categories = AccessSummary.Lines(rights, StationCodes).Select(l => l.Category).Distinct().ToList();
        return categories.Count == 0 ? (rights.IsEnabled ? "aucun" : "—") : string.Join(", ", categories);
    }

    [Need(Perm.ComptesCreer)]
    public async Task<IActionResult> OnPostCreateAsync()
    {
        await LoadAsync();
        string username = (NewUsername ?? "").Trim();
        if (Accounts.Any(a => a.Username.Equals(username, StringComparison.OrdinalIgnoreCase)))
        {
            Error = $"Le compte « {username} » existe déjà : modifiez-le depuis la liste.";
            return Page();
        }
        if (NewPassword != NewConfirm)
        {
            Error = "Les deux saisies du mot de passe diffèrent.";
            return Page();
        }
        if ((NewPassword ?? "").Length > UserService.MaxPasswordLength)
        {
            Error = $"Mot de passe de {UserService.MaxPasswordLength} caractères au plus.";
            return Page();
        }
        IReadOnlyList<PermissionRuleDto> rules = Array.Empty<PermissionRuleDto>();
        if (!string.IsNullOrWhiteSpace(NewCopyFrom))
        {
            var source = Accounts.FirstOrDefault(a => a.Username.Equals(NewCopyFrom, StringComparison.OrdinalIgnoreCase));
            if (source is null)
            {
                Error = $"Compte à copier inconnu : « {NewCopyFrom} ».";
                return Page();
            }
            rules = source.Rules ?? Array.Empty<PermissionRuleDto>();
        }
        var req = new UserUpsertRequest(username, string.IsNullOrWhiteSpace(NewDisplayName) ? username : NewDisplayName.Trim(), NewPassword, UserRole.Observer, true, null, false, rules);
        try
        {
            var change = await Users.ChangeAsync(req, UserName, HttpContext.RequestAborted);
            await AuditAsync("user.upsert", null, change.Summary + (string.IsNullOrWhiteSpace(NewCopyFrom) ? "" : $" ; droits copiés de {NewCopyFrom}"));
            return Done($"Compte « {change.User.Username} » créé{(rules.Count == 0 ? ", sans aucun droit" : "")}. Réglez ses droits ci-dessous, puis transmettez-lui son mot de passe par un canal sûr.", "/admin/comptes/" + Uri.EscapeDataString(change.User.Username));
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or EscalationException or AccountPermissionException)
        {
            await AuditAsync("user.upsert", null, AdminOperations.UserAuditText(req) + " : " + ex.Message, success: false);
            Error = ex.Message;
            return Page();
        }
    }
}
