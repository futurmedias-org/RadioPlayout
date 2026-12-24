using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>Page de refus (droit manquant, sur cette page ou sur cette station), rendue avec le statut 403 ; elle dit quel droit manque.</summary>
[SignedInPage("dire quel droit manque")]
public sealed class RefusModel : AdminPageModel
{
    public override string Title => "Accès refusé";

    /// <summary>Libelle du droit manquant, seulement s'il est du catalogue : le parametre vient de l'adresse.</summary>
    public string? MissingLabel { get; private set; }

    public void OnGet(string? droit) => MissingLabel = droit is not null && PermissionCatalog.Find(droit) is { } known ? known.Label : null;
}
