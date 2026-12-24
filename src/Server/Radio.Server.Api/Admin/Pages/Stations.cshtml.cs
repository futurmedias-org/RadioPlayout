using Microsoft.AspNetCore.Mvc;
using Radio.Contracts;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Stations (administrateur) : etat d'hebergement de chacune (a l'antenne, arretee, en attente, en erreur) avec la raison, adresse du flux,
/// encodeurs et derniers incidents ; creation (administrateur de tout le serveur seulement), nom, fuseau, activation, nouvel essai, suppression
/// avec le code tape en confirmation. Memes regles que <c>radio-server station add</c> et que l'API (<see cref="StationAdminService"/>,
/// contrat 1.15). En mode plusieurs stations (ADR-0049), une station creee ou activee demarre a chaud, desactivee elle s'arrete proprement ; en
/// mode une station, ce serveur ne tient que la sienne et les autres attendent le serveur qui les tient.
/// </summary>
[Need(Perm.StationsVoir)]
public sealed class StationsModel : AdminPageModel
{
    public override string Title => "Stations";
    public override string Nav => "stations";
    /// <summary>
    /// Un rechargement automatique efface ce qui est en train d'etre saisi : cette page, qui porte des formulaires, ne se recharge jamais seule. Le suivi (?suivi=..., ouvert apres une
    /// action qui demarre ou arrete une station) n'en montre aucun : lui seul se recharge, et la page complete revient d'elle-meme quand plus rien ne bouge.
    /// </summary>
    public override int? RefreshSeconds => Following ? 3 : null;

    /// <summary>?suivi=&lt;secondes Unix de l'action&gt; : juste apres elle, le gestionnaire n'a pas encore vu le changement ; la page attend un peu avant de conclure que rien ne bouge.</summary>
    [BindProperty(SupportsGet = true, Name = "suivi")] public long? FollowSince { get; set; }
    private const int FollowGraceSeconds = 10;
    public bool Transitioning => Hostings.Any(h => h.State is StationHostingStates.Starting or StationHostingStates.Stopping);
    public bool Following => FollowSince is { } since && (Transitioning || DateTimeOffset.UtcNow.ToUnixTimeSeconds() - since < FollowGraceSeconds);
    private static string FollowUrl => "/admin/stations?suivi=" + DateTimeOffset.UtcNow.ToUnixTimeSeconds();

    public List<StationInfo> Stations { get; private set; } = new();
    public HostingDto? Overview { get; private set; }
    public IReadOnlyList<StationHostingDto> Hostings => Overview?.Stations ?? (IReadOnlyList<StationHostingDto>)Array.Empty<StationHostingDto>();
    /// <summary>Creer une station demande son propre droit, sans station : elle n'existe pas encore.</summary>
    public bool CanCreate => Access.Can(Perm.StationsCreer);
    /// <summary>Ce compte voit l'hebergement de toutes les stations : le total et la limite du serveur le concernent.</summary>
    public bool SeesWholeServer => Access.CanEverywhere(Perm.StationsVoir);

    [BindProperty] public string? Code { get; set; }
    [BindProperty] public string? Name { get; set; }
    [BindProperty] public string? TimeZone { get; set; }
    [BindProperty] public bool Enabled { get; set; }
    [BindProperty] public string? ConfirmCode { get; set; }

    /// <summary>Stations a l'antenne ici : celles de ce compte quand il est limite, jamais le total du serveur.</summary>
    public int HostedHere => SeesWholeServer ? Overview?.HostedCount ?? 0 : Hostings.Count(h => h.Hosted);

    /// <summary>Refus de la creation : ecrit a cote du formulaire, tout en bas de la page, pas en haut ou personne ne le voit.</summary>
    public string? CreateError { get; private set; }

    public StationHostingDto? HostingOf(StationInfo s) => Hostings.FirstOrDefault(h => h.Id == s.Id);

    private async Task LoadAsync()
    {
        Stations = (await AccessibleStationsAsync()).Where(s => Can(Perm.StationsVoir, s.Code)).ToList();
        Overview = await AdminOperations.HostingAsync(Api, Stations, HttpContext.RequestAborted);
    }

    public async Task OnGetAsync() => await LoadAsync();

    [Need(Perm.StationsCreer)]
    public async Task<IActionResult> OnPostCreateAsync()
    {
        try
        {
            var (st, _) = await new StationAdminService(Api.Db).CreateAsync(Code ?? "", Name, TimeZone, ct: HttpContext.RequestAborted);
            await AuditAsync("station.create", st.Id, $"{st.Code} « {st.Name} » ({st.TimeZone})");
            Hosting.Refresh();
            return MultiStation
                ? Done($"Station {st.Code} créée : elle démarre sur ce serveur dans quelques secondes.", FollowUrl)
                : Done($"Station {st.Code} créée. Pour la mettre à l'antenne, lancez un serveur qui la tient (radio-server run {st.Code}, ou RADIO_STATION / station.code du chart), ou passez ce serveur en mode plusieurs stations (run --all, station.mode: all).", "/admin/stations");
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("station.create", null, $"{Code} : {ex.Message}", success: false);
            CreateError = ex.Message;
            await LoadAsync();
            return Page();
        }
    }

    [Need(Perm.StationsModifier)]
    public async Task<IActionResult> OnPostUpdateAsync()
    {
        var stations = await AccessibleStationsAsync();
        var before = stations.FirstOrDefault(s => s.Code.Equals(Code, StringComparison.OrdinalIgnoreCase));
        if (before is null || !Can(Perm.StationsModifier, before.Code)) return PageAccessFilter.Refuse(new[] { Perm.StationsModifier });
        // Le formulaire de la fiche porte aussi l'activation : la changer demande son propre droit.
        if (Enabled != before.IsEnabled && !Can(Perm.StationsActiver, before.Code)) return PageAccessFilter.Refuse(new[] { Perm.StationsActiver });
        return await SaveAsync(before, Name, TimeZone ?? "", Enabled);
    }

    /// <summary>Activer ou desactiver d'un clic (bouton de la carte) ; le nom et le fuseau ne changent pas.</summary>
    [Need(Perm.StationsActiver)]
    public async Task<IActionResult> OnPostToggleAsync()
    {
        var stations = await AccessibleStationsAsync();
        var before = stations.FirstOrDefault(s => s.Code.Equals(Code, StringComparison.OrdinalIgnoreCase));
        if (before is null || !Can(Perm.StationsActiver, before.Code)) return PageAccessFilter.Refuse(new[] { Perm.StationsActiver });
        return await SaveAsync(before, before.Name, before.TimeZone, Enabled);
    }

    private async Task<IActionResult> SaveAsync(StationInfo before, string? name, string timeZone, bool enabled)
    {
        try
        {
            var after = await new StationAdminService(Api.Db).UpdateAsync(before.Code, name, timeZone, enabled, HttpContext.RequestAborted);
            await AuditAsync("station.update", after.Id, $"{after.Code} : {AdminOperations.StationChangesText(before, after)}");
            Hosting.Refresh();
            string note = "";
            if (after.IsEnabled != before.IsEnabled && MultiStation)
                note = after.IsEnabled ? " Elle démarre sur ce serveur dans quelques secondes." : " Son antenne s'arrête : verrou rendu, sorties fermées.";
            else if (after.TimeZone != before.TimeZone && IsHosted(after.Code))
                note = MultiStation ? " Le nouveau fuseau s'appliquera au prochain démarrage de la station (désactivez-la puis réactivez-la)." : " Le nouveau fuseau s'appliquera au prochain redémarrage du serveur.";
            return Done($"Station {after.Code} enregistrée.{note}", after.IsEnabled != before.IsEnabled && MultiStation ? FollowUrl : "/admin/stations");
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("station.update", before.Id, $"{before.Code} : {ex.Message}", success: false);
            return Fail(ex.Message);
        }
    }

    [Need(Perm.StationsActiver)]
    public async Task<IActionResult> OnPostRetryAsync()
    {
        var stations = await AccessibleStationsAsync();
        var st = stations.FirstOrDefault(s => s.Code.Equals(Code, StringComparison.OrdinalIgnoreCase));
        if (st is null || !Can(Perm.StationsActiver, st.Code)) return PageAccessFilter.Refuse(new[] { Perm.StationsActiver });
        try
        {
            var h = await Hosting.RetryAsync(st.Code, HttpContext.RequestAborted);
            bool ok = h.State != StationHostingStates.Error;
            await AuditAsync("station.retry", st.Id, $"{st.Code} : {Endpoints.StateLabel(h.State)}{(h.Reason is null ? "" : " — " + h.Reason)}", ok);
            return ok ? Done($"Station {st.Code} : {Endpoints.StateLabel(h.State)}.") : Fail($"Station {st.Code} toujours en erreur : {h.Reason}");
        }
        catch (InvalidOperationException ex)
        {
            await AuditAsync("station.retry", st.Id, $"{st.Code} : {ex.Message}", success: false);
            return Fail(ex.Message);
        }
    }

    [Need(Perm.StationsSupprimer)]
    public async Task<IActionResult> OnPostDeleteAsync()
    {
        var stations = await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted);
        var st = stations.FirstOrDefault(s => s.Code.Equals(Code, StringComparison.OrdinalIgnoreCase));
        if (st is null) return NotFound();
        if (!string.Equals(ConfirmCode?.Trim(), st.Code, StringComparison.Ordinal))
            return Fail($"Tapez exactement le code « {st.Code} » pour confirmer la suppression : rien n'a été supprimé.");
        try
        {
            await using (await Hosting.SuspendAsync(st.Code, HttpContext.RequestAborted))
                await new StationAdminService(Api.Db).DeleteAsync(st.Code, HttpContext.RequestAborted);
            await AuditAsync("station.delete", null, $"{st.Code} « {st.Name} » ({st.MediaCount} élément(s) en médiathèque)");
            return Done($"Station {st.Code} supprimée : ses données ont quitté la base ; ses fichiers (audio, piges, voice tracks) restent sur le disque.");
        }
        catch (InvalidOperationException ex)
        {
            await AuditAsync("station.delete", st.Id, $"{st.Code} : {ex.Message}", success: false);
            return Fail(ex.Message);
        }
    }

    /// <summary>Pastille de l'etat d'hebergement (texte toujours ecrit).</summary>
    public static Microsoft.AspNetCore.Html.IHtmlContent StatePill(string state) => state switch
    {
        StationHostingStates.OnAir => Ui.Pill("À L'ANTENNE", "onair"),
        StationHostingStates.Starting => Ui.Pill("DÉMARRAGE", "info"),
        StationHostingStates.Stopping => Ui.Pill("ARRÊT EN COURS", "info"),
        StationHostingStates.Pending => Ui.Pill("EN ATTENTE", "warning"),
        StationHostingStates.Error => Ui.Pill("EN ERREUR", "error"),
        _ => Ui.Pill("ARRÊTÉE", "neutral"),
    };

    public static string ReasonTone(string state) => state switch
    {
        StationHostingStates.Error => "error",
        StationHostingStates.Pending => "warning",
        _ => "info",
    };
}
