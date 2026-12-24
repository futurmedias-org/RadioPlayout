using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Mvc;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Un compte : profil et activation ; droits par categorie, permission par permission, avec des exceptions par station ; copie depuis un autre compte ; resume de ce qu'il peut faire reellement ; reinitialisation du
/// mot de passe et du telephone ; suppression. Chaque formulaire demande son droit, et les regles sont celles de <see cref="UserService"/> : on n'accorde que ce qu'on detient, jamais ses propres droits ni sa propre
/// desactivation, jamais le dernier super administrateur actif, et un super administrateur ne se touche que par un autre. Une reinitialisation ferme les sessions web du compte (empreinte du mot de passe).
/// </summary>
[Need(Perm.ComptesVoir)]
[RequestFormLimits(ValueCountLimit = 20000)]
public sealed class CompteModel : AdminPageModel
{
    public override string Title => Account is null ? "Compte" : $"Compte « {Account.Username} »";
    public override string Nav => "comptes";
    public override (string Url, string Label)? BackLink => ("/admin/comptes", "Tous les comptes");

    [BindProperty(SupportsGet = true)] public string Username { get; set; } = "";

    public UserDto? Account { get; private set; }
    public List<StationInfo> AllStations { get; private set; } = new();
    public bool IsSelf => Account is not null && Account.Username.Equals(UserName, StringComparison.OrdinalIgnoreCase);

    /// <summary>Droits du compte affiche.</summary>
    public AccountAccess AccountRights => Account?.Access() ?? AccountAccess.None;
    public IReadOnlyList<AccessSummaryLine> SummaryLines { get; private set; } = Array.Empty<AccessSummaryLine>();
    public IReadOnlyList<PermissionBlockView> Blocks { get; private set; } = Array.Empty<PermissionBlockView>();
    public IReadOnlyList<UserDto> CopySources { get; private set; } = Array.Empty<UserDto>();

    /// <summary>Le compte qui regarde peut changer le profil de ce compte.</summary>
    public bool CanEditProfile => Can(Perm.ComptesModifier) && (Access.IsSuperAdmin || !AccountRights.IsSuperAdmin);

    /// <summary>Pourquoi les droits ne se changent pas d'ici ; null : ils se changent.</summary>
    public string? RightsLocked
        => !Can(Perm.ComptesDroits) ? "Votre compte n'a pas le droit de changer les droits des comptes."
            : IsSelf ? "Ce sont vos propres droits : demandez à un autre compte de les changer."
            : AccountRights.IsSuperAdmin && !Access.IsSuperAdmin ? "Seul un super administrateur peut modifier un super administrateur."
            : null;

    [BindProperty] public string? DisplayNameInput { get; set; }
    [BindProperty] public bool EnabledInput { get; set; }
    [BindProperty] public bool SuperInput { get; set; }
    [BindProperty] public string? CopyFrom { get; set; }
    [BindProperty] public string? ResetPassword { get; set; }
    [BindProperty] public string? ResetConfirm { get; set; }
    [BindProperty] public bool ConfirmDelete { get; set; }
    [BindProperty] public bool ConfirmTotpReset { get; set; }
    /// <summary>Double authentification du compte (ADR-0056) ; null : rien de commence.</summary>
    public TotpAccountState? TotpState { get; private set; }

    private string Back => "/admin/comptes/" + Uri.EscapeDataString(Username);

    /// <summary>Le catalogue de ce serveur : avec une entree par application declaree.</summary>
    private IReadOnlyList<PermissionCategory> Catalog => HttpContext.RequestServices.GetService<OidcProvider>()?.Catalog ?? PermissionCatalog.Categories;

    private IReadOnlyList<(string Code, string Name)> StationList => AllStations.Select(s => (s.Code, s.Name)).ToList();

    private async Task<bool> LoadAsync()
    {
        var accounts = await Users.ListAsync(HttpContext.RequestAborted);
        Account = accounts.FirstOrDefault(u => u.Username.Equals(Username, StringComparison.OrdinalIgnoreCase));
        AllStations = await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted);
        if (Account is null) return false;
        Username = Account.Username;
        TotpState = (await Users.TotpStatesAsync(HttpContext.RequestAborted)).GetValueOrDefault(Account.Id);
        SummaryLines = AccessSummary.Lines(AccountRights, AllStations.Select(s => s.Code).ToList(), Catalog);
        Blocks = PermissionForm.Build(Account.Rules ?? Array.Empty<PermissionRuleDto>(), Catalog, StationList, Access);
        CopySources = accounts.Where(a => a.Id != Account.Id && a.IsSuperAdmin != true).ToList();
        return true;
    }

    public async Task<IActionResult> OnGetAsync()
    {
        if (!await LoadAsync()) return NotFound();
        DisplayNameInput = Account!.DisplayName;
        EnabledInput = Account.IsEnabled;
        return Page();
    }

    /// <summary>Le profil seul : nom et activation. Les droits ont leur formulaire.</summary>
    [Need(Perm.ComptesModifier)]
    public async Task<IActionResult> OnPostSaveAsync()
    {
        if (!await LoadAsync()) return NotFound();
        var a = Account!;
        var req = new UserUpsertRequest(a.Username, string.IsNullOrWhiteSpace(DisplayNameInput) ? a.Username : DisplayNameInput.Trim(), null, a.Role, IsSelf || EnabledInput, null, a.IsSuperAdmin, a.Rules);
        return await ApplyAsync(req, $"Compte « {a.Username} » enregistré.");
    }

    /// <summary>Les droits : le formulaire dit toutes les regles du compte. Les champs desactives (ce que l'acteur ne detient pas) gardent l'etat precedent.</summary>
    [Need(Perm.ComptesDroits)]
    public async Task<IActionResult> OnPostRightsAsync()
    {
        if (!await LoadAsync()) return NotFound();
        if (RightsLocked is { } locked)
        {
            await AuditAsync("user.upsert", null, $"{Account!.Username} : droits refusés ({locked})", success: false);
            return Fail(locked, Back);
        }
        var a = Account!;
        var rules = PermissionForm.Parse(key => Request.Form.TryGetValue(key, out var v) ? v.ToString() : null, a.Rules ?? Array.Empty<PermissionRuleDto>(), Catalog, StationList);
        var req = new UserUpsertRequest(a.Username, a.DisplayName, null, a.Role, a.IsEnabled, null, Access.IsSuperAdmin ? SuperInput : a.IsSuperAdmin, rules);
        return await ApplyAsync(req, $"Droits de « {a.Username} » enregistrés : ils s'appliquent à ses sessions ouvertes en moins d'une minute.");
    }

    /// <summary>Copie les regles d'un autre compte, sans son drapeau : la garde vaut comme pour une saisie.</summary>
    [Need(Perm.ComptesDroits)]
    public async Task<IActionResult> OnPostCopyAsync()
    {
        if (!await LoadAsync()) return NotFound();
        if (RightsLocked is { } locked)
        {
            await AuditAsync("user.upsert", null, $"{Account!.Username} : droits refusés ({locked})", success: false);
            return Fail(locked, Back);
        }
        var source = CopySources.FirstOrDefault(s => s.Username.Equals(CopyFrom, StringComparison.OrdinalIgnoreCase));
        if (source is null) return Fail("Choisissez le compte à copier.", Back);
        var a = Account!;
        var req = new UserUpsertRequest(a.Username, a.DisplayName, null, a.Role, a.IsEnabled, null, a.IsSuperAdmin, source.Rules ?? Array.Empty<PermissionRuleDto>());
        return await ApplyAsync(req, $"Droits de « {source.Username} » copiés sur « {a.Username} ».", $" ; copie de {source.Username}");
    }

    private async Task<IActionResult> ApplyAsync(UserUpsertRequest req, string done, string note = "")
    {
        try
        {
            var change = await Users.ChangeAsync(req, UserName, HttpContext.RequestAborted);
            await AuditAsync("user.upsert", null, change.Summary + note);
            return Done(done, Back);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or EscalationException or AccountPermissionException)
        {
            await AuditAsync("user.upsert", null, $"{AdminOperations.UserAuditText(req)} : {ex.Message}", success: false);
            return Fail(ex.Message, Back);
        }
    }

    [Need(Perm.ComptesSecurite)]
    public async Task<IActionResult> OnPostPasswordAsync()
    {
        if (!await LoadAsync()) return NotFound();
        if (ResetPassword != ResetConfirm) return Fail("Les deux saisies du mot de passe diffèrent.", Back);
        if ((ResetPassword ?? "").Length > UserService.MaxPasswordLength) return Fail($"Mot de passe de {UserService.MaxPasswordLength} caractères au plus.", Back);
        if (string.IsNullOrEmpty(ResetPassword)) return Fail("Saisissez le nouveau mot de passe.", Back);
        var a = Account!;
        var req = new UserUpsertRequest(a.Username, a.DisplayName, ResetPassword, a.Role, a.IsEnabled, null, a.IsSuperAdmin, a.Rules);
        try
        {
            var change = await Users.ChangeAsync(req, UserName, HttpContext.RequestAborted);
            await AuditAsync("user.upsert", null, change.Summary + " (réinitialisation)");
            // Son propre mot de passe reinitialise ici : la session courante est reemise avec la nouvelle empreinte.
            if (IsSelf && await Users.GetAsync(User.UserId(), HttpContext.RequestAborted) is { } row)
                await HttpContext.SignInAsync(AdminAuth.Scheme, AdminAuth.Principal(row, DateTime.UtcNow));
            return Done($"Mot de passe de « {a.Username} » réinitialisé : ses sessions de l'administration web sont fermées. Transmettez-le par un canal sûr.", Back);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or EscalationException or AccountPermissionException)
        {
            await AuditAsync("user.upsert", null, $"{a.Username} : réinitialisation refusée ({ex.Message})", success: false);
            return Fail(ex.Message, Back);
        }
    }

    /// <summary>
    /// Telephone perdu (ADR-0056) : efface le second facteur et les codes de secours ; le compte s'enrolera a sa prochaine connexion par mot de passe. Aucune session n'est coupee : un
    /// poste a l'antenne continue. Reinitialiser celui d'un super administrateur reviendrait a le prendre : seul un autre super administrateur le fait.
    /// </summary>
    [Need(Perm.ComptesSecurite)]
    public async Task<IActionResult> OnPostTotpResetAsync()
    {
        if (!await LoadAsync()) return NotFound();
        if (!ConfirmTotpReset) return Fail("Cochez la case de confirmation pour réinitialiser le téléphone de ce compte.", Back);
        if (AccountRights.IsSuperAdmin && !Access.IsSuperAdmin) return Fail("Seul un super administrateur peut réinitialiser le téléphone d'un super administrateur.", Back);
        bool removed = await Users.ResetTotpAsync(Account!.Username, HttpContext.RequestAborted);
        await AuditAsync("totp.reset", null, $"{Account.Username} : {(removed ? "téléphone et codes de secours effacés" : "rien à effacer")} (administration web)");
        return Done(removed
            ? $"Téléphone de « {Account.Username} » réinitialisé : il reliera une appli à sa prochaine connexion par mot de passe. Ses postes ouverts continuent."
            : $"« {Account.Username} » n'avait pas de téléphone relié.", Back);
    }

    [Need(Perm.ComptesSupprimer)]
    public async Task<IActionResult> OnPostDeleteAsync()
    {
        if (!await LoadAsync()) return NotFound();
        if (!ConfirmDelete) return Fail("Cochez la case de confirmation pour supprimer le compte.", Back);
        try
        {
            await Users.DeleteAsync(Account!.Username, UserName, HttpContext.RequestAborted);
            await AuditAsync("user.delete", null, Account.Username);
            return Done($"Compte « {Account.Username} » supprimé.", "/admin/comptes");
        }
        catch (Exception ex) when (ex is InvalidOperationException or EscalationException or AccountPermissionException)
        {
            await AuditAsync("user.delete", null, $"{Account!.Username} : {ex.Message}", success: false);
            return Fail(ex.Message, Back);
        }
    }
}
