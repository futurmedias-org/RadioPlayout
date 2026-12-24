using Microsoft.AspNetCore.Authorization;
using Microsoft.AspNetCore.Mvc;
using Microsoft.AspNetCore.Mvc.RazorPages;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Api.Security;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin;

/// <summary>
/// Base des pages de l'administration web : session exigee (politique <see cref="AdminAuth.PolicySignedIn"/>), droits de la page et de ses formulaires (<see cref="NeedAttribute"/>, verifies par <see cref="PageAccessFilter"/>),
/// acces aux services du serveur, audit, messages flash (apres redirection : un rafraichissement ne rejoue jamais un formulaire).
/// </summary>
[Authorize(Policy = AdminAuth.PolicySignedIn)]
public abstract class AdminPageModel : PageModel
{
    protected ApiContext Api => HttpContext.RequestServices.GetRequiredService<ApiContext>();
    protected AuditService Audit => HttpContext.RequestServices.GetRequiredService<AuditService>();
    protected UserService Users => HttpContext.RequestServices.GetRequiredService<UserService>();

    /// <summary>Titre de la page (onglet et en-tete).</summary>
    public abstract string Title { get; }
    /// <summary>Entree du menu a mettre en avant.</summary>
    public virtual string Nav => "";
    /// <summary>Rafraichissement automatique de la page, en secondes (balise meta, sans JavaScript) ; null = jamais.</summary>
    public virtual int? RefreshSeconds => null;
    /// <summary>Grand titre de la page quand la page l'ecrit elle-meme ; null : le titre, avec le lien de retour et la station, sont poses par la mise en page.</summary>
    public virtual string? Heading => null;
    /// <summary>Lien de retour au-dessus du titre (fiche d'une liste).</summary>
    public virtual (string Url, string Label)? BackLink => null;
    /// <summary>Touche allumee sur le pont : la station sur laquelle porte la page ; null pour une page de tout le serveur.</summary>
    public virtual string? CurrentStationCode => null;

    /// <summary>Touche du pont : une page de tout le serveur ouvre la fiche de la station au tableau de bord.</summary>
    public virtual string StationLink(string code) => AdminWeb.BasePath + "?station=" + Uri.EscapeDataString(code);

    /// <summary>Lien du menu vers une page par station : garde la station choisie explicitement, pour ne pas revenir a la premiere a chaque ecran.</summary>
    public virtual string NavHref(string path) => path;

    private IReadOnlyList<StationSignal>? _signals;

    /// <summary>Stations de ce compte, si la page les a deja lues.</summary>
    protected virtual IReadOnlyList<StationInfo>? KnownStations => null;

    /// <summary>Etat de chaque station de ce compte, pour le pont (une lecture de la base au plus, le reste en memoire).</summary>
    public async Task<IReadOnlyList<StationSignal>> StationSignalsAsync()
    {
        if (_signals is not null) return _signals;
        var stations = KnownStations is { Count: > 0 } known ? known : await AccessibleStationsAsync();
        // Sans station couverte, pas de requete de plus. Une station desactivee est arretee, son secours aussi : rien a en dire.
        var secours = await Api.Secours.ReadAsync(stations.Where(s => s.IsEnabled).Select(s => (s.Id, s.Code)), HttpContext.RequestAborted);
        return _signals = stations.Select(s => StationSignal.Read(s, Hosting, secours.GetValueOrDefault(s.Code))).ToList();
    }

    public string UserName => User.UserName();
    public string DisplayName => User.DisplayName();

    /// <summary>Droits de ce compte, relus par <see cref="AccessService"/> ; poses par <see cref="PageAccessFilter"/> avant la page.</summary>
    public AccountAccess Access { get; internal set; } = AccountAccess.None;
    /// <summary>Les droits dont l'un ouvre cette page ou ce formulaire ; vide : tout compte connecte (<see cref="NeedAttribute"/>).</summary>
    public IReadOnlyList<string> Required { get; internal set; } = Array.Empty<string>();

    /// <summary>Le compte a ce droit, sur cette station, ou pour tout le serveur.</summary>
    public bool Can(string permission, string? station) => Access.Can(permission, station);
    /// <summary>Le compte a ce droit quelque part : entrees du menu, liens.</summary>
    public bool Can(string permission) => Access.CanAnywhere(permission);
    /// <summary>Texte d'un compte vu dans l'en-tete : la mention du drapeau, rien pour les autres.</summary>
    public string AccountBadge => Access.IsSuperAdmin ? "Super administrateur" : "";
    public string ServerVersion => Api.ServerVersion;
    /// <summary>Station unique tenue par ce processus (mode une station) ; null avec plusieurs stations : voir <see cref="Hosting"/>.</summary>
    public StationRuntime? Runtime => Api.Runtime;
    /// <summary>Stations a l'antenne dans ce processus (ADR-0049).</summary>
    public Hosting.IStationHosting Hosting => Api.Hosting;
    /// <summary>Codes des stations a l'antenne ici (onglets « TENUE ICI »).</summary>
    public IReadOnlyCollection<string> HostedCodes => Hosting.Runtimes.Select(r => r.StationCode).ToList();
    /// <summary>Vrai si ce processus heberge plusieurs stations (« run --all », RADIO_STATIONS).</summary>
    public bool MultiStation => Hosting.Mode != "single";
    protected string? Remote => HttpContext.Connection.RemoteIpAddress?.ToString();
    /// <summary>Applications declarees que ce compte peut ouvrir (menu).</summary>
    public IReadOnlyList<Oidc.OidcMenuEntry> Applications => HttpContext.RequestServices.GetService<Oidc.OidcProvider>()?.MenuFor(Access) ?? Array.Empty<Oidc.OidcMenuEntry>();

    [TempData] public string? Flash { get; set; }
    [TempData] public string? FlashKind { get; set; }

    /// <summary>Erreur de saisie a afficher sur la page rendue (sans redirection : la saisie est gardee).</summary>
    public string? Error { get; set; }

    public bool IsHosted(string code) => Hosting.Get(code) is not null;

    /// <summary>La station existe pour ce compte : il y a au moins un droit.</summary>
    public bool CanAccess(string code) => Access.CanSeeStation(code);

    /// <summary>Stations ou ce compte a au moins un droit, actives ou non.</summary>
    protected async Task<List<StationInfo>> AccessibleStationsAsync()
        => (await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted)).Where(s => CanAccess(s.Code)).ToList();

    protected Task AuditAsync(string action, int? stationId, string? details, bool success = true)
        => Audit.LogAsync(UserName, action, stationId, details, Remote, success);

    /// <summary>Succes : message flash puis retour a <paramref name="url"/> (la page courante par defaut).</summary>
    protected IActionResult Done(string message, string? url = null)
    {
        Flash = message;
        FlashKind = "ok";
        return Redirect(url ?? Request.Path + Request.QueryString);
    }

    /// <summary>Refus : message flash d'erreur puis retour a <paramref name="url"/>.</summary>
    protected IActionResult Fail(string message, string? url = null)
    {
        Flash = message;
        FlashKind = "error";
        return Redirect(url ?? Request.Path + Request.QueryString);
    }
}

/// <summary>
/// Page qui porte sur une station (<c>?station=CODE</c>) : la station tenue par ce serveur par defaut quand ce compte y a le droit de cette page, sinon la
/// premiere ou il l'a. Une station ou il ne l'a pas donne 403, une station inconnue 404. <see cref="PageAccessFilter"/> charge la station avant le gestionnaire : aucun formulaire ne passe sans ce controle.
/// </summary>
public abstract class StationPageModel : AdminPageModel
{
    [BindProperty(SupportsGet = true, Name = "station")]
    public string? StationCode { get; set; }

    public List<StationInfo> Stations { get; private set; } = new();
    public StationInfo? Station { get; private set; }

    private bool _stationLoaded;
    private IActionResult? _stationResult;

    /// <summary>Le compte a l'un des droits de cette page sur cette station ; une page ouverte a tout compte connecte demande seulement d'y avoir un droit.</summary>
    private bool HasPageRight(string code)
    {
        if (Required.Count == 0) return Access.CanSeeStation(code);
        foreach (string permission in Required)
            if (Access.Can(permission, code)) return true;
        return false;
    }

    /// <summary>Charge la station demandee (une fois, au passage de <see cref="PageAccessFilter"/>) ; rend une reponse d'erreur a renvoyer telle quelle, ou null si la page peut continuer.</summary>
    protected internal async Task<IActionResult?> LoadStationAsync()
    {
        if (_stationLoaded) return _stationResult;
        _stationLoaded = true;
        var all = await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted);
        Stations = all.Where(s => HasPageRight(s.Code)).ToList();
        if (!string.IsNullOrWhiteSpace(StationCode))
        {
            var asked = all.FirstOrDefault(s => s.Code.Equals(StationCode.Trim(), StringComparison.OrdinalIgnoreCase));
            if (asked is null) return _stationResult = NotFound();
            if (!HasPageRight(asked.Code)) return _stationResult = PageAccessFilter.Refuse(Required);
            Station = asked;
        }
        else Station = Stations.FirstOrDefault(s => IsHosted(s.Code)) ?? Stations.FirstOrDefault();
        StationCode = Station?.Code;
        return null;
    }

    protected override IReadOnlyList<StationInfo>? KnownStations => Stations;
    public override string? CurrentStationCode => Station?.Code;

    /// <summary>Page ouverte par une touche du pont : celle-ci pour une autre station ; une fiche propre a une station (une sortie) revient a sa liste.</summary>
    protected virtual string StationSwitchPath => Request.Path;

    public override string StationLink(string code) => StationSwitchPath + "?station=" + Uri.EscapeDataString(code);

    public override string NavHref(string path) => Station is not null && Request.Query.ContainsKey("station") ? path + "?station=" + Uri.EscapeDataString(Station.Code) : path;

    /// <summary>Etat de la station courante, parmi ceux du pont ; la mise en page l'ecrit sous le titre.</summary>
    public async Task<StationSignal?> CurrentSignalAsync() => Station is null ? null : (await StationSignalsAsync()).FirstOrDefault(s => s.Station.Id == Station.Id);

    /// <summary>Adresse de cette page pour la station courante (retour apres un formulaire).</summary>
    protected string Here => Request.Path + (Station is null ? "" : "?station=" + Uri.EscapeDataString(Station.Code));

    /// <summary>Runtime de la station courante si ce processus la tient.</summary>
    public StationRuntime? HostedRuntime => Station is null ? null : Hosting.Get(Station.Code);
}
