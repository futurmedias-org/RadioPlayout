namespace Radio.Server.Tests.Security;

/// <summary>Ancien role minimal d'une route (Public : sans compte).</summary>
internal enum OldRole { Public, Observer, Host, Programmer, Admin }

/// <summary>Comment l'ancien code jugeait la station d'une route.</summary>
internal enum OldScope { None, Station, MediaStation, QueryStation, VisibleStations }

internal sealed record OldRoute(string Method, string Path, OldRole Min, OldScope Scope, bool UnrestrictedOnly);

/// <summary>Ancienne politique d'une page ou d'un formulaire de l'administration web.</summary>
internal enum OldPage { Public, SignedIn, Programmer, Admin, ServerAdmin }

/// <summary>
/// Les droits d'avant ADR-0059, figes. La table des routes est extraite par programme du code du commit 4d35f3d (Guard, MediaFor, RequireAuthorization, Unrestricted), pas de la nouvelle table : c'est elle qui sert de reference au test
/// d'equivalence. La retoucher revient a changer ce qui a ete promis a la migration.
/// </summary>
internal static class OldRoleRoutes
{
    public static readonly IReadOnlyList<OldRoute> All = new OldRoute[]
    {
        new("GET", "/api/version", OldRole.Public, OldScope.None, false),
        new("GET", "/api/health", OldRole.Public, OldScope.None, false),
        new("GET", "/healthz/live", OldRole.Public, OldScope.None, false),
        new("GET", "/healthz/ready", OldRole.Public, OldScope.None, false),
        new("POST", "/api/auth/login", OldRole.Public, OldScope.None, false),
        new("POST", "/api/auth/totp/verify", OldRole.Public, OldScope.None, false),
        new("POST", "/api/auth/totp/enroll", OldRole.Public, OldScope.None, false),
        new("POST", "/api/auth/totp/enroll/confirm", OldRole.Public, OldScope.None, false),
        // Ajoutées le 2026-11-07 (contrat 1.23, complément ADR-0056) : reprise « Rester connecté » (le jeton de renouvellement fait foi), déconnexion (le jeton porteur ou celui de
        // renouvellement), code redemandé sur sa propre session (tout compte connecté, comme /refresh).
        new("POST", "/api/auth/resume", OldRole.Public, OldScope.None, false),
        new("POST", "/api/auth/logout", OldRole.Public, OldScope.None, false),
        new("POST", "/api/auth/totp/session", OldRole.Observer, OldScope.None, false),
        new("POST", "/api/auth/refresh", OldRole.Observer, OldScope.None, false),
        new("GET", "/api/auth/me", OldRole.Observer, OldScope.None, false),
        new("GET", "/api/stations", OldRole.Observer, OldScope.None, false),
        new("GET", "/api/hosting", OldRole.Admin, OldScope.VisibleStations, false),
        new("POST", "/api/stations", OldRole.Admin, OldScope.None, true),
        new("PUT", "/api/stations/{code}", OldRole.Admin, OldScope.Station, false),
        new("POST", "/api/stations/{code}/retry", OldRole.Admin, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}", OldRole.Admin, OldScope.None, true),
        new("GET", "/api/stations/{code}/state", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/heartbeat", OldRole.Host, OldScope.Station, false),
        new("POST", "/api/stations/{code}/control/request", OldRole.Host, OldScope.Station, false),
        new("POST", "/api/stations/{code}/control/release", OldRole.Host, OldScope.Station, false),
        new("POST", "/api/stations/{code}/asrun", OldRole.Host, OldScope.Station, false),
        new("POST", "/api/stations/{code}/incidents", OldRole.Host, OldScope.Station, false),
        new("POST", "/api/stations/{code}/air/commands", OldRole.Host, OldScope.Station, false),
        new("POST", "/api/stations/{code}/triggers/{kind}/{key}", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/health", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/encoders/status", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/silence", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/logger", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/airchecks", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/airchecks/settings", OldRole.Host, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/airchecks/settings", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/airchecks/{date}/{hour:int}", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/media/search", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/media/tree", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/categories", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/categories", OldRole.Programmer, OldScope.Station, false),
        // Ajoutée le 2026-11-08 (contrat 1.25) : supprimer une catégorie vide et inutilisée, même garde que la créer.
        new("DELETE", "/api/stations/{code}/categories/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/sync", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/media/page", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/media/upload", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/media/{id:long}", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/media/{id:long}/restore", OldRole.Programmer, OldScope.Station, false),
        // Ajoutée le 2026-11-07 (contrat 1.24, complément ADR-0035) : suppression définitive, même garde que l'ancienne corbeille (DELETE …/media/{id}).
        new("POST", "/api/stations/{code}/media/delete", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/media/move", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/media/move/undo", OldRole.Programmer, OldScope.Station, false),
        // Ajoutée le 2026-11-17 (contrat 1.33) : catégories secondaires, même garde que ranger (POST …/media/move).
        new("POST", "/api/stations/{code}/media/categories", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/media/folders", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/media/folders/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/media/folders/{id:int}/move", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/media/{id:long}", OldRole.Observer, OldScope.MediaStation, false),
        new("GET", "/api/media/{id:long}/detail", OldRole.Observer, OldScope.MediaStation, false),
        new("GET", "/api/media/{id:long}/history", OldRole.Observer, OldScope.MediaStation, false),
        new("PUT", "/api/media/{id:long}", OldRole.Programmer, OldScope.MediaStation, false),
        new("GET", "/api/media/{id:long}/file", OldRole.Observer, OldScope.MediaStation, false),
        new("GET", "/api/media/{id:long}/cues", OldRole.Observer, OldScope.MediaStation, false),
        new("GET", "/api/media/{id:long}/hook", OldRole.Observer, OldScope.MediaStation, false),
        new("PUT", "/api/media/{id:long}/cues", OldRole.Host, OldScope.MediaStation, false),
        new("GET", "/api/stations/{code}/cartwall", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/cartwall", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/hours", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/generate", OldRole.Programmer, OldScope.Station, false),
        // Ajoutées le 2026-11-09 (contrat 1.27) : la même génération, suivie en tâche de fond. La lancer demande le même droit que
        // POST …/log/generate (programmation.generer) ; relire son état ou la dernière génération, celui de voir la programmation (programmation.voir).
        new("POST", "/api/stations/{code}/log/generate/jobs", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/generate/jobs/current", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/generate/jobs/{id}", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/generate/preview", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/hours/{hour}/regenerate", OldRole.Programmer, OldScope.Station, false),
        // Ajoutée le 2026-11-08 (contrat 1.26) : régénérer la suite d'une heure déjà chargée dans la playlist d'antenne (aperçu puis confirmation),
        // deux droits : programmation.generer (c'est une génération) et antenne.heures (le résultat entre dans la playlist d'antenne, comme « Charger une heure »).
        new("POST", "/api/stations/{code}/log/hours/{hour}/regenerate-loaded", OldRole.Programmer, OldScope.Station, false),
        // Ajoutée le 2026-11-17 (contrat 1.34) : recharger une heure déjà chargée d'après son log modifié (aperçu puis confirmation) ;
        // droit antenne.heures, comme « Charger une heure » (la playlist d'antenne change).
        new("POST", "/api/stations/{code}/log/hours/{hour}/reload", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/hours/{hour}/export", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/hours/{hour}/import", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/lists", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/log/lists", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/log/lists/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/entries/{id:long}/replace", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/log/entries/{id:long}", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/entries/{id:long}/move", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/entries/remove", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/hours/{hour}/entries", OldRole.Programmer, OldScope.Station, false),
        // Ajoutées le 2026-11-11 (contrat 1.29) : marquer une heure libre et retirer un écran d'une heure, deux éditions du log
        // comme les autres (programmation.log).
        new("PUT", "/api/stations/{code}/log/hours/{hour}/free", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/log/hours/{hour}/screens/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/log/hours/{hour}/screens/{listId:int}/entries/{entryId:long}", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/hours/{hour}/screens/{listId:int}/move", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/log/hours/{hour}/screens/{listId:int}/move/preview", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/clocks", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/clocks", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/clocks/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/templates", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/templates", OldRole.Programmer, OldScope.Station, false),
        // Ajoutée le 2026-11-11 (contrat 1.28) : supprimer une séquence qui ne sert plus, même garde que l'enregistrer.
        new("DELETE", "/api/stations/{code}/templates/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/grid", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/grid/copy-day", OldRole.Programmer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/grid", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/grid/exceptions", OldRole.Observer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/grid/exceptions/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/grid/exceptions", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/rules/categories", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/rules/categories", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/campaigns", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/campaigns", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/campaigns/{id:int}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/campaigns/{id:int}/report", OldRole.Observer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/rules", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/rules", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/events", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/events", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/events/{name}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/bindings", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/bindings", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/bindings/{id:long}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/actionlists", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/actionlists", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/actionlists/{name}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/events/export", OldRole.Programmer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/events/import", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/encoders", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/encoders", OldRole.Programmer, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/encoders/{name}", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/nowplaying", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/nowplaying", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/outputs", OldRole.Admin, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/outputs", OldRole.Admin, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/outputs/{id:long}", OldRole.Admin, OldScope.Station, false),
        new("POST", "/api/stations/{code}/outputs/test", OldRole.Admin, OldScope.Station, false),
        new("GET", "/api/stations/{code}/stereotool", OldRole.Observer, OldScope.Station, false),
        new("POST", "/api/stations/{code}/stereotool/bypass", OldRole.Admin, OldScope.Station, false),
        new("GET", "/api/stations/{code}/stereotool/sts", OldRole.Admin, OldScope.Station, false),
        new("GET", "/api/stations/{code}/stereotool/sts/history", OldRole.Admin, OldScope.Station, false),
        new("POST", "/api/stations/{code}/stereotool/sts", OldRole.Admin, OldScope.Station, false),
        new("POST", "/api/stations/{code}/stereotool/sts/activate", OldRole.Admin, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/stereotool/licence", OldRole.Admin, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/stereotool/licence", OldRole.Admin, OldScope.Station, false),
        new("POST", "/api/stations/{code}/stereotool/ui-ticket", OldRole.Admin, OldScope.Station, false),
        new("POST", "/api/stations/{code}/voicetracks", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/voicetracks", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/log/entries/{id:long}/overlay", OldRole.Host, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/log/entries/{id:long}/overlay", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/log/voicetracks", OldRole.Observer, OldScope.Station, false),
        new("PUT", "/api/stations/{code}/log/entries/{id:long}/voicetrack", OldRole.Host, OldScope.Station, false),
        new("DELETE", "/api/stations/{code}/log/entries/{id:long}/voicetrack", OldRole.Host, OldScope.Station, false),
        new("GET", "/api/stations/{code}/reports/summary", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/stations/{code}/reports/export", OldRole.Programmer, OldScope.Station, false),
        new("GET", "/api/users", OldRole.Admin, OldScope.None, false),
        new("PUT", "/api/users", OldRole.Admin, OldScope.None, false),
        new("DELETE", "/api/users/{name}", OldRole.Admin, OldScope.None, false),
        new("GET", "/api/audit", OldRole.Admin, OldScope.None, false),
    };

    /// <summary>Politique de chaque page, par nom de classe, relue des attributs du commit 4d35f3d.</summary>
    public static readonly IReadOnlyDictionary<string, OldPage> Pages = new Dictionary<string, OldPage>
    {
        ["AlerteModel"] = OldPage.ServerAdmin,
        ["AlertesModel"] = OldPage.ServerAdmin,
        ["CompteModel"] = OldPage.Admin,
        ["ComptesModel"] = OldPage.Admin,
        ["DiffusionModel"] = OldPage.Admin,
        ["IndexModel"] = OldPage.SignedIn,
        ["JournalModel"] = OldPage.Admin,
        ["LoginModel"] = OldPage.Public,
        ["LoginCodeModel"] = OldPage.Public,
        ["LoginEnrolModel"] = OldPage.Public,
        ["LogoutModel"] = OldPage.SignedIn,
        ["MediathequeModel"] = OldPage.Programmer,
        ["MonCompteModel"] = OldPage.SignedIn,
        ["PigesModel"] = OldPage.Programmer,
        ["PigesS3Model"] = OldPage.ServerAdmin,
        ["PostesModel"] = OldPage.ServerAdmin,
        ["RefusModel"] = OldPage.SignedIn,
        ["SortieModel"] = OldPage.Admin,
        ["StationsModel"] = OldPage.Admin,
        ["StereoToolModel"] = OldPage.Admin,
        ["TelechargerModel"] = OldPage.SignedIn,
        ["ThemeModel"] = OldPage.Public,
        ["VoiceTracksModel"] = OldPage.SignedIn,
    };

    /// <summary>Formulaires de la page Stations reserves a l'ancien administrateur sans restriction de station (CanCreate).</summary>
    public static readonly IReadOnlyDictionary<string, OldPage> PageHandlers = new Dictionary<string, OldPage>
    {
        ["StationsModel.OnPostCreateAsync"] = OldPage.ServerAdmin,
        ["StationsModel.OnPostDeleteAsync"] = OldPage.ServerAdmin,
    };

    /// <summary>Adresse GET de chaque page, pour le test en conditions reelles.</summary>
    public static readonly IReadOnlyDictionary<string, string> PageUrls = new Dictionary<string, string>
    {
        ["AlerteModel"] = "/admin/alertes/webhook",
        ["AlertesModel"] = "/admin/alertes",
        ["CompteModel"] = "/admin/comptes/admin",
        ["ComptesModel"] = "/admin/comptes",
        ["DiffusionModel"] = "/admin/diffusion",
        ["IndexModel"] = "/admin",
        ["JournalModel"] = "/admin/journal",
        ["MediathequeModel"] = "/admin/mediatheque",
        ["MonCompteModel"] = "/admin/mon-compte",
        ["PigesModel"] = "/admin/piges",
        ["PigesS3Model"] = "/admin/piges/s3",
        ["PostesModel"] = "/admin/postes",
        ["SortieModel"] = "/admin/diffusion/sortie",
        ["StationsModel"] = "/admin/stations",
        ["StereoToolModel"] = "/admin/stereotool",
        ["TelechargerModel"] = "/admin/telecharger",
        ["VoiceTracksModel"] = "/admin/voicetracks",
    };

    /// <summary>Commandes d'antenne : celles qui demandaient plus que l'ancien animateur (commit 4d35f3d, ApiServer : ClearPending, LoadHour, RemoveHour).</summary>
    public static readonly IReadOnlySet<string> ProgrammerCommands = new HashSet<string> { "ClearPending", "LoadHour", "RemoveHour" };
}
