namespace Radio.Contracts;

/// <summary>Ou vaut un droit : par station (une regle peut viser une station), ou pour tout le serveur (une regle ne porte jamais sur une station).</summary>
public enum PermissionScope { Station = 0, Server = 1 }

/// <summary>Un droit du catalogue : code stable, libelle et explication en francais courant, portee ; <see cref="Sensitive"/> le signale a l'ecran.</summary>
public sealed record PermissionInfo(string Code, string Label, string Help, PermissionScope Scope = PermissionScope.Station, bool Sensitive = false);

/// <summary>Une categorie de fonctions : les droits s'accordent un par un, ou d'un coup par le joker de la categorie (« antenne.* »).</summary>
public sealed record PermissionCategory(string Code, string Label, string Help, IReadOnlyList<PermissionInfo> Permissions);

/// <summary>
/// Regle d'un compte (contrat 1.21, ADR-0059) : motif (code exact, joker de categorie « antenne.* » ou « * »), station visee (null : toutes les stations), refus ou autorisation.
/// Refuse par defaut ; un refus qui s'applique gagne toujours, quelle que soit sa portee.
/// </summary>
public sealed record PermissionRuleDto(string Pattern, string? Station = null, bool Deny = false);

/// <summary>Les codes des droits, tires des routes et des pages du serveur. Un code ne change jamais : il est ecrit dans les regles en base et dans les valeurs de deploiement.</summary>
public static class Perm
{
    public const string AntenneVoir = "antenne.voir";
    public const string AntennePiloter = "antenne.piloter";
    public const string AntennePlaylist = "antenne.playlist";
    public const string AntenneHeures = "antenne.heures";
    public const string AntenneStudio = "antenne.studio";
    public const string AntenneForcer = "antenne.forcer";
    public const string AntenneDeclencher = "antenne.declencher";

    public const string MediathequeVoir = "mediatheque.voir";
    public const string MediathequeEcouter = "mediatheque.ecouter";
    public const string MediathequeMarqueurs = "mediatheque.marqueurs";
    public const string MediathequeAjouter = "mediatheque.ajouter";
    public const string MediathequeModifier = "mediatheque.modifier";
    public const string MediathequeClasser = "mediatheque.classer";
    public const string MediathequeSupprimer = "mediatheque.supprimer";
    public const string MediathequeSources = "mediatheque.sources";

    public const string ProgrammationVoir = "programmation.voir";
    public const string ProgrammationLog = "programmation.log";
    public const string ProgrammationGenerer = "programmation.generer";
    public const string ProgrammationHorloges = "programmation.horloges";
    public const string ProgrammationGrille = "programmation.grille";
    public const string ProgrammationRegles = "programmation.regles";
    public const string ProgrammationCampagnes = "programmation.campagnes";
    public const string ProgrammationEvenements = "programmation.evenements";

    public const string VoixVoir = "voix.voir";
    public const string VoixEnregistrer = "voix.enregistrer";

    public const string CartwallVoir = "cartwall.voir";
    public const string CartwallModifier = "cartwall.modifier";

    public const string PigesVoir = "piges.voir";
    public const string PigesEcouter = "piges.ecouter";
    public const string PigesTelecharger = "piges.telecharger";
    public const string PigesRegler = "piges.regler";

    public const string RapportsVoir = "rapports.voir";
    public const string RapportsExporter = "rapports.exporter";

    public const string DiffusionVoir = "diffusion.voir";
    public const string DiffusionEncodeurs = "diffusion.encodeurs";
    public const string DiffusionSorties = "diffusion.sorties";

    public const string TraitementVoir = "traitement.voir";
    public const string TraitementBypass = "traitement.bypass";
    public const string TraitementRegler = "traitement.regler";
    public const string TraitementLicence = "traitement.licence";

    public const string StationsVoir = "stations.voir";
    public const string StationsModifier = "stations.modifier";
    public const string StationsActiver = "stations.activer";
    public const string StationsCreer = "stations.creer";
    public const string StationsSupprimer = "stations.supprimer";

    public const string ComptesVoir = "comptes.voir";
    public const string ComptesCreer = "comptes.creer";
    public const string ComptesModifier = "comptes.modifier";
    public const string ComptesDroits = "comptes.droits";
    public const string ComptesSecurite = "comptes.securite";
    public const string ComptesSupprimer = "comptes.supprimer";

    public const string ServeurJournal = "serveur.journal";
    public const string ServeurAlertes = "serveur.alertes";
    public const string ServeurPostes = "serveur.postes";
    public const string ServeurStockage = "serveur.stockage";

    /// <summary>Tout le serveur : ce joker ne s'ecrit que pour un compte qui detient deja tout.</summary>
    public const string Everything = "*";

    /// <summary>Droit d'ouvrir une application declaree (ADR-0058) : « applications.&lt;identifiant&gt; ».</summary>
    public static string Application(string clientId) => PermissionCatalog.ApplicationsPrefix + clientId;

    /// <summary>
    /// Droit exige par une commande d'antenne, poste et serveur (<see cref="AirCommandDto.Kind"/>). Une commande inconnue demande de pouvoir piloter : le serveur la refuse ensuite comme inconnue.
    /// </summary>
    public static string ForAirCommand(string? kind) => kind switch
    {
        "ClearPending" or "LoadHour" or "RemoveHour" => AntenneHeures,
        "MakeNext" or "Recycle" or "Remove" or "Move" or "Insert" or "SetCues" or "ClearPlayed" or "SetOverlay" or "ClearOverlay" or "LoadNextHour" => AntennePlaylist,
        _ => AntennePiloter,
    };

    /// <summary>Le compte a de quoi faire dans l'administration web, au-dela de son propre compte : le poste active alors son entree. La page reste jugee par le serveur.</summary>
    public static bool OpensAdministration(AccountAccess access)
        => new[] { StationsVoir, ComptesVoir, DiffusionSorties, TraitementRegler, TraitementBypass, TraitementLicence, ServeurJournal, ServeurAlertes, ServeurPostes, ServeurStockage }.Any(access.CanAnywhere);

    /// <summary>Toutes les commandes d'antenne connues, pour les tests et la documentation.</summary>
    public static readonly IReadOnlyList<string> AirCommands = new[]
    {
        "PlayNext", "Fade", "Stop", "StopEntry", "FadeEntry", "Pause", "Unpause", "SkipNext", "Resume", "SetMode", "PlayNow",
        "MakeNext", "Recycle", "Remove", "Move", "Insert", "SetCues", "ClearPlayed", "SetOverlay", "ClearOverlay", "LoadNextHour",
        "ClearPending", "LoadHour", "RemoveHour",
    };

    /// <summary>
    /// Lectures qui restent ouvertes a un poste tant qu'il tient l'antenne en studio local, meme si le droit vient de lui etre retire : sans elles, le son s'arreterait
    /// (ADR-0059). Aucune ecriture, aucune donnee d'un autre domaine.
    /// </summary>
    public static readonly IReadOnlySet<string> KeptWhileOnAir = new HashSet<string>(StringComparer.Ordinal)
    {
        AntenneVoir, AntenneStudio, MediathequeVoir, MediathequeEcouter, ProgrammationVoir, CartwallVoir, VoixVoir,
    };

    /// <summary>
    /// Ce qu'une session garde tant que le code du telephone, redemande a intervalle regulier, n'est pas donne (contrat 1.23, complement ADR-0056 du 2026-11-07) : regarder, rien
    /// changer ; les lectures de l'ancien observateur, dans la limite des droits du compte. L'antenne tenue par ce poste continue en plus par son bail (<see cref="KeptWhileOnAir"/>).
    /// </summary>
    public static readonly IReadOnlySet<string> KeptWhileCodeDue = new HashSet<string>(StringComparer.Ordinal)
    {
        AntenneVoir, MediathequeVoir, MediathequeEcouter, ProgrammationVoir, VoixVoir, CartwallVoir, DiffusionVoir, TraitementVoir,
    };
}

/// <summary>
/// Catalogue des droits, declare en code et partage par le serveur et le poste. Regroupe par categories de fonctions, avec des libelles pour un responsable d'antenne, pas pour un
/// developpeur. Aucun role ici : un compte est une liste de regles.
/// </summary>
public static class PermissionCatalog
{
    public const string ApplicationsPrefix = "applications.";
    public const string ApplicationsCategory = "applications";

    public static readonly IReadOnlyList<PermissionCategory> Categories = new[]
    {
        new PermissionCategory("antenne", "Antenne", "Voir et conduire ce qui part à l'antenne.", new[]
        {
            new PermissionInfo(Perm.AntenneVoir, "Voir l'antenne", "État en direct, playlist, santé de la station, alertes de silence."),
            new PermissionInfo(Perm.AntennePiloter, "Piloter", "Lancer le suivant, fondre, arrêter, mettre en pause, changer de mode."),
            new PermissionInfo(Perm.AntennePlaylist, "Modifier la playlist", "Insérer, déplacer, retirer des lignes, recycler, régler un enchaînement, poser une voix, charger l'heure suivante."),
            new PermissionInfo(Perm.AntenneHeures, "Charger ou retirer une heure", "Choisir l'heure de log à charger, retirer une heure entière, vider ce qui reste à venir."),
            new PermissionInfo(Perm.AntenneStudio, "Prendre l'antenne en studio local", "Faire jouer l'antenne par ce poste quand personne d'autre ne la tient."),
            new PermissionInfo(Perm.AntenneForcer, "Forcer la prise d'antenne", "Reprendre l'antenne à un autre studio qui la tient. Le geste est journalisé.", Sensitive: true),
            new PermissionInfo(Perm.AntenneDeclencher, "Lancer une action programmée", "Déclencher une liste d'actions par bouton, raccourci, console ou appel extérieur."),
        }),
        new PermissionCategory("mediatheque", "Médiathèque", "Les sons de la station et leur classement.", new[]
        {
            new PermissionInfo(Perm.MediathequeVoir, "Voir la médiathèque", "Chercher, parcourir, lire les fiches et l'historique de diffusion."),
            new PermissionInfo(Perm.MediathequeEcouter, "Écouter et récupérer les sons", "Pré-écoute au poste, copie des fichiers vers un studio local."),
            new PermissionInfo(Perm.MediathequeMarqueurs, "Régler les marqueurs", "Début, fin, enchaînement, intro d'un titre."),
            new PermissionInfo(Perm.MediathequeAjouter, "Ajouter des sons", "Envoyer des fichiers depuis le poste."),
            new PermissionInfo(Perm.MediathequeModifier, "Modifier une fiche", "Titre, artiste, année, masque horaire, catégorie d'une fiche."),
            new PermissionInfo(Perm.MediathequeClasser, "Classer", "Créer des catégories et des dossiers, déplacer des titres."),
            new PermissionInfo(Perm.MediathequeSupprimer, "Supprimer des sons", "Supprimer définitivement une fiche et son fichier, ou remettre en diffusion une fiche hors diffusion.", Sensitive: true),
            new PermissionInfo(Perm.MediathequeSources, "Gérer les dossiers sources", "Dossiers scannés par le serveur, lancement et arrêt d'un scan."),
        }),
        new PermissionCategory("programmation", "Programmation", "Ce que la station diffusera.", new[]
        {
            new PermissionInfo(Perm.ProgrammationVoir, "Voir la programmation", "Log, horloges, grille, règles, campagnes, événements."),
            new PermissionInfo(Perm.ProgrammationLog, "Modifier le log", "Remplacer, déplacer, insérer, retirer des lignes ; importer une heure ; gérer les listes."),
            new PermissionInfo(Perm.ProgrammationGenerer, "Générer", "Générer ou régénérer des heures de log."),
            new PermissionInfo(Perm.ProgrammationHorloges, "Modifier les horloges", "Horloges et séquences musicales."),
            new PermissionInfo(Perm.ProgrammationGrille, "Modifier la grille", "Grille de la semaine et exceptions."),
            new PermissionInfo(Perm.ProgrammationRegles, "Modifier les règles", "Séparations et pénalités de rotation."),
            new PermissionInfo(Perm.ProgrammationCampagnes, "Modifier les campagnes", "Campagnes et écrans publicitaires."),
            new PermissionInfo(Perm.ProgrammationEvenements, "Modifier les événements", "Événements, liaisons, listes d'actions, leur export et leur import."),
        }),
        new PermissionCategory("voix", "Voice tracks", "Les voix préparées à l'avance.", new[]
        {
            new PermissionInfo(Perm.VoixVoir, "Voir les voice tracks", "Voix enregistrées et emplacements du log à remplir."),
            new PermissionInfo(Perm.VoixEnregistrer, "Enregistrer une voix", "Enregistrer, poser une voix sur une ligne, remplir ou vider un emplacement."),
        }),
        new PermissionCategory("cartwall", "Cartwall", "Les touches de jingles du poste.", new[]
        {
            new PermissionInfo(Perm.CartwallVoir, "Voir le cartwall", "Disposition des touches de la station."),
            new PermissionInfo(Perm.CartwallModifier, "Modifier le cartwall", "Changer le son et le libellé des touches."),
        }),
        new PermissionCategory("piges", "Piges", "Les enregistrements de ce qui a été diffusé.", new[]
        {
            new PermissionInfo(Perm.PigesVoir, "Voir la liste des piges", "Heures enregistrées, durée de conservation et qualité."),
            new PermissionInfo(Perm.PigesEcouter, "Écouter une pige", "Lire une heure au poste, sans la garder."),
            new PermissionInfo(Perm.PigesTelecharger, "Télécharger une pige", "Enregistrer une heure dans un fichier. Chaque téléchargement est journalisé.", Sensitive: true),
            new PermissionInfo(Perm.PigesRegler, "Régler les piges", "Durée de conservation et qualité d'enregistrement."),
        }),
        new PermissionCategory("rapports", "Rapports", "Le journal de diffusion.", new[]
        {
            new PermissionInfo(Perm.RapportsVoir, "Voir les rapports", "Résumé de ce qui a été diffusé sur une période."),
            new PermissionInfo(Perm.RapportsExporter, "Exporter les rapports", "Fichiers pour les sociétés de droits d'auteur, CSV, XML."),
        }),
        new PermissionCategory("diffusion", "Diffusion", "Les sorties vers les auditeurs.", new[]
        {
            new PermissionInfo(Perm.DiffusionVoir, "Voir les encodeurs", "Profils d'encodage, titres annoncés aux auditeurs. Les mots de passe ne sont jamais montrés."),
            new PermissionInfo(Perm.DiffusionEncodeurs, "Modifier les encodeurs", "Profils d'encodage et annonce des titres."),
            new PermissionInfo(Perm.DiffusionSorties, "Gérer les sorties", "Serveurs Icecast et SHOUTcast, mots de passe, essai de connexion.", Sensitive: true),
        }),
        new PermissionCategory("traitement", "Traitement du son", "Stereo Tool, entre l'antenne et les sorties.", new[]
        {
            new PermissionInfo(Perm.TraitementVoir, "Voir l'état du traitement", "Traité, contourné ou en secours."),
            new PermissionInfo(Perm.TraitementBypass, "Contourner le traitement", "Passer le son brut à l'antenne, et revenir.", Sensitive: true),
            new PermissionInfo(Perm.TraitementRegler, "Régler le traitement", "Réglages, presets, interface de Stereo Tool."),
            new PermissionInfo(Perm.TraitementLicence, "Gérer la licence", "Enregistrer ou retirer la clé de licence.", Sensitive: true),
        }),
        new PermissionCategory("stations", "Stations", "Les stations hébergées par ce serveur.", new[]
        {
            new PermissionInfo(Perm.StationsVoir, "Voir l'hébergement", "État de la station sur ce serveur, raison d'un arrêt ou d'une erreur."),
            new PermissionInfo(Perm.StationsModifier, "Modifier une station", "Nom et fuseau horaire."),
            new PermissionInfo(Perm.StationsActiver, "Arrêter ou relancer une station", "Désactiver une station l'arrête aussitôt.", Sensitive: true),
            new PermissionInfo(Perm.StationsCreer, "Créer une station", "Une nouvelle station démarre toute seule.", PermissionScope.Server, Sensitive: true),
            new PermissionInfo(Perm.StationsSupprimer, "Supprimer une station", "Efface toutes ses données en base.", PermissionScope.Server, Sensitive: true),
        }),
        new PermissionCategory("comptes", "Comptes", "Qui peut entrer, et ce qu'il peut faire. On n'accorde jamais que ce qu'on détient.", new[]
        {
            new PermissionInfo(Perm.ComptesVoir, "Voir les comptes", "Liste, droits, dernière connexion.", PermissionScope.Server),
            new PermissionInfo(Perm.ComptesCreer, "Créer un compte", "Un compte neuf n'a aucun droit.", PermissionScope.Server),
            new PermissionInfo(Perm.ComptesModifier, "Modifier un compte", "Nom affiché, activation.", PermissionScope.Server),
            new PermissionInfo(Perm.ComptesDroits, "Changer les droits", "Accorder ce qu'on détient soi-même, retirer ou refuser le reste.", PermissionScope.Server, Sensitive: true),
            new PermissionInfo(Perm.ComptesSecurite, "Réinitialiser l'accès", "Mot de passe d'un autre compte, téléphone perdu.", PermissionScope.Server, Sensitive: true),
            new PermissionInfo(Perm.ComptesSupprimer, "Supprimer un compte", "Pour suspendre un accès, préférez la désactivation.", PermissionScope.Server, Sensitive: true),
        }),
        new PermissionCategory("serveur", "Serveur", "Ce qui vaut pour tout le serveur.", new[]
        {
            new PermissionInfo(Perm.ServeurJournal, "Lire le journal d'audit", "Toutes les actions sensibles, de tous les comptes.", PermissionScope.Server),
            new PermissionInfo(Perm.ServeurAlertes, "Gérer les alertes", "Webhooks d'alerte, qui peuvent couvrir toutes les stations.", PermissionScope.Server),
            new PermissionInfo(Perm.ServeurPostes, "Gérer les versions du poste", "Source des mises à jour du poste, vérification.", PermissionScope.Server),
            new PermissionInfo(Perm.ServeurStockage, "Gérer le stockage des piges", "Compte S3 et clés d'accès.", PermissionScope.Server, Sensitive: true),
        }),
    };

    /// <summary>Tous les droits statiques ; les droits d'application dependent du serveur (<see cref="WithApplications"/>).</summary>
    public static readonly IReadOnlyList<PermissionInfo> All = Categories.SelectMany(c => c.Permissions).ToList();

    private static readonly Dictionary<string, PermissionInfo> ByCode = All.ToDictionary(p => p.Code, StringComparer.Ordinal);

    /// <summary>Droits valables par station (la plupart).</summary>
    public static readonly IReadOnlyList<string> StationCodes = All.Where(p => p.Scope == PermissionScope.Station).Select(p => p.Code).ToList();

    public static PermissionInfo? Find(string code) => ByCode.GetValueOrDefault(code);

    /// <summary>Libelle d'un droit, le code s'il est inconnu (application retiree du serveur).</summary>
    public static string LabelOf(string code)
    {
        if (ByCode.TryGetValue(code, out var p)) return p.Label;
        return code.StartsWith(ApplicationsPrefix, StringComparison.Ordinal) ? $"Ouvrir l'application « {code[ApplicationsPrefix.Length..]} »" : code;
    }

    /// <summary>Le catalogue complet de ce serveur : les categories, plus une pour les applications declarees (identifiant, libelle).</summary>
    public static IReadOnlyList<PermissionCategory> WithApplications(IEnumerable<(string Id, string Label)> applications)
    {
        var apps = applications.Select(a => new PermissionInfo(Perm.Application(a.Id), a.Label, $"Se connecter à cette application avec son compte ({a.Id}).", PermissionScope.Server)).ToList();
        if (apps.Count == 0) return Categories;
        return Categories.Append(new PermissionCategory(ApplicationsCategory, "Applications", "Les applications qui confient leur connexion à ce serveur.", apps)).ToList();
    }

    /// <summary>Un motif couvre un code : le motif exact, le joker de sa categorie, ou « * ».</summary>
    public static bool Matches(string pattern, string code)
    {
        if (pattern == Perm.Everything) return true;
        if (pattern.Length >= 2 && pattern[^1] == '*' && pattern[^2] == '.')
            return code.Length >= pattern.Length && code.AsSpan(0, pattern.Length - 1).SequenceEqual(pattern.AsSpan(0, pattern.Length - 1));
        return string.Equals(pattern, code, StringComparison.Ordinal);
    }

    /// <summary>
    /// Droits du catalogue couverts par un motif. Le joker des applications et les applications elles-memes rendent ce qu'on leur donne : la liste depend de ce qui est declare sur le serveur.
    /// </summary>
    public static IReadOnlyList<string> Expand(string pattern, IEnumerable<string>? extraCodes = null)
    {
        var known = extraCodes is null ? All.Select(p => p.Code) : All.Select(p => p.Code).Concat(extraCodes);
        return known.Where(c => Matches(pattern, c)).Distinct(StringComparer.Ordinal).ToList();
    }

    /// <summary>
    /// Validite d'un motif : « * », un joker de categorie connue, un droit connu, ou un droit d'application (identifiant de la forme de RADIO_OIDC_CLIENTS, meme si l'application n'est pas, ou
    /// plus, declaree). Toute autre chose est refusee : une faute de frappe ne doit jamais passer pour une regle qui ne fait rien.
    /// </summary>
    public static bool IsValidPattern(string? pattern)
    {
        if (string.IsNullOrEmpty(pattern) || pattern.Length > 96) return false;
        if (pattern == Perm.Everything) return true;
        if (pattern.EndsWith(".*", StringComparison.Ordinal))
        {
            string category = pattern[..^2];
            return category == ApplicationsCategory || Categories.Any(c => c.Code == category);
        }
        if (ByCode.ContainsKey(pattern)) return true;
        return pattern.StartsWith(ApplicationsPrefix, StringComparison.Ordinal) && IsApplicationId(pattern[ApplicationsPrefix.Length..]);
    }

    private static bool IsApplicationId(string id)
        => id.Length is >= 1 and <= 64 && (char.IsAsciiLetterLower(id[0]) || char.IsAsciiDigit(id[0])) && id.All(c => char.IsAsciiLetterLower(c) || char.IsAsciiDigit(c) || c is '.' or '_' or '-');

    /// <summary>
    /// Une regle visant une station n'a de sens que si son motif couvre au moins un droit par station : les droits de tout le serveur ne se bornent pas a une station.
    /// </summary>
    public static bool AppliesToStations(string pattern) => StationCodes.Any(c => Matches(pattern, c));

    /// <summary>Normalise et valide des regles saisies (motif, station en capitales, sans doublon) ; ArgumentException avec un message lisible au premier motif refuse.</summary>
    public static IReadOnlyList<PermissionRuleDto> Normalize(IEnumerable<PermissionRuleDto>? rules)
    {
        var result = new List<PermissionRuleDto>();
        foreach (var rule in rules ?? Array.Empty<PermissionRuleDto>())
        {
            string pattern = (rule.Pattern ?? "").Trim();
            if (!IsValidPattern(pattern)) throw new ArgumentException($"Droit inconnu : « {pattern} ».");
            string? station = string.IsNullOrWhiteSpace(rule.Station) ? null : rule.Station.Trim().ToUpperInvariant();
            if (station is not null && !AppliesToStations(pattern)) throw new ArgumentException($"« {pattern} » vaut pour tout le serveur : il ne se limite pas à une station.");
            if (station is { Length: > 32 }) throw new ArgumentException($"Code de station trop long : « {station} ».");
            var normal = new PermissionRuleDto(pattern, station, rule.Deny);
            // Meme motif et meme portee : le refus gagne, on n'en garde qu'une ligne.
            int same = result.FindIndex(r => r.Pattern == pattern && string.Equals(r.Station, station, StringComparison.Ordinal));
            if (same < 0) result.Add(normal);
            else if (rule.Deny) result[same] = normal;
        }
        return result;
    }

    /// <summary>Ecriture courte d'une regle dans un journal ou une ligne de commande : « allow antenne.* @RADIO », « deny piges.telecharger ».</summary>
    public static string Text(PermissionRuleDto r) => $"{(r.Deny ? "deny" : "allow")} {r.Pattern}{(r.Station is null ? "" : " @" + r.Station)}";

    /// <summary>
    /// Lit une regle de la ligne de commande : « antenne.* », « antenne.voir@RADIO ». <paramref name="deny"/> vient de l'option utilisee (--allow, --deny).
    /// </summary>
    public static PermissionRuleDto Parse(string text, bool deny)
    {
        int at = text.IndexOf('@');
        return at < 0 ? new PermissionRuleDto(text.Trim(), null, deny) : new PermissionRuleDto(text[..at].Trim(), text[(at + 1)..].Trim(), deny);
    }
}

/// <summary>
/// Les droits effectifs d'un compte : la seule evaluation, partagee par le serveur (decision) et le poste (boutons). Refuse par defaut ; un refus qui s'applique gagne, quelle que soit sa portee ;
/// le super administrateur contourne tout ; un compte desactive ou inconnu n'a aucun droit.
/// </summary>
public sealed class AccountAccess
{
    /// <summary>Aucun droit : compte supprime, desactive, ou inconnu.</summary>
    public static readonly AccountAccess None = new(false, false, Array.Empty<PermissionRuleDto>());
    /// <summary>Tous les droits : compte super administrateur, ligne de commande du serveur.</summary>
    public static readonly AccountAccess Super = new(true, true, Array.Empty<PermissionRuleDto>());

    public AccountAccess(bool isEnabled, bool isSuperAdmin, IReadOnlyList<PermissionRuleDto> rules)
    {
        IsEnabled = isEnabled;
        IsSuperAdmin = isSuperAdmin;
        Rules = rules;
    }

    public bool IsEnabled { get; }
    public bool IsSuperAdmin { get; }
    public IReadOnlyList<PermissionRuleDto> Rules { get; }

    private static bool Applies(PermissionRuleDto rule, string? station)
        => rule.Station is null || (station is not null && string.Equals(rule.Station, station, StringComparison.OrdinalIgnoreCase));

    /// <summary>
    /// Le compte peut-il ? Un droit de tout le serveur s'interroge sans station ; un droit par station, avec sa station. Sans station, seules les regles de toutes les stations comptent.
    /// </summary>
    public bool Can(string code, string? station = null)
    {
        if (!IsEnabled) return false;
        if (IsSuperAdmin) return true;
        bool allowed = false;
        foreach (var rule in Rules)
        {
            if (!Applies(rule, station) || !PermissionCatalog.Matches(rule.Pattern, code)) continue;
            if (rule.Deny) return false;
            allowed = true;
        }
        return allowed;
    }

    /// <summary>Le compte peut, au moins sur une station (menus, droit a verifier ensuite sur la station precise).</summary>
    public bool CanAnywhere(string code)
    {
        if (!IsEnabled) return false;
        if (IsSuperAdmin) return true;
        if (Can(code)) return true;
        foreach (var rule in Rules)
            if (!rule.Deny && rule.Station is not null && PermissionCatalog.Matches(rule.Pattern, code) && Can(code, rule.Station)) return true;
        return false;
    }

    /// <summary>Le compte peut, sur toutes les stations sans exception (actes qui ne visent pas une station precise).</summary>
    public bool CanEverywhere(string code)
    {
        if (!IsEnabled) return false;
        if (IsSuperAdmin) return true;
        bool allowed = false;
        foreach (var rule in Rules)
        {
            if (!PermissionCatalog.Matches(rule.Pattern, code)) continue;
            if (rule.Deny) return false;
            if (rule.Station is null) allowed = true;
        }
        return allowed;
    }

    /// <summary>La station existe pour ce compte : il y detient au moins un droit. Sinon elle n'apparait nulle part.</summary>
    public bool CanSeeStation(string station)
    {
        if (!IsEnabled) return false;
        if (IsSuperAdmin) return true;
        foreach (string code in PermissionCatalog.StationCodes)
            if (Can(code, station)) return true;
        return false;
    }

    /// <summary>Accorder ce droit a la portee de cette regle : le compte le detient-il a cette portee (garde anti-escalade) ?</summary>
    public bool HoldsForGrant(string code, string? station) => station is null ? CanEverywhere(code) : Can(code, station);

    /// <summary>
    /// Les memes droits, bornes a ces codes (<see cref="Perm.KeptWhileCodeDue"/>) : des regles simples, une par code et par portee, qui donnent exactement ce que ce compte detient de ces
    /// codes, partout et station par station (refus compris), jamais plus. Rien d'autre ne passe, super administrateur compris. Ce sont des regles ordinaires : le poste les recoit et
    /// les evalue comme les autres.
    /// </summary>
    public AccountAccess Within(IReadOnlySet<string> codes)
    {
        if (!IsEnabled) return None;
        var stations = Rules.Where(r => r.Station is not null).Select(r => r.Station!).Distinct(StringComparer.OrdinalIgnoreCase).ToList();
        var rules = new List<PermissionRuleDto>();
        foreach (string code in codes.OrderBy(c => c, StringComparer.Ordinal))
        {
            bool everywhere = Can(code);
            if (everywhere) rules.Add(new PermissionRuleDto(code, null, false));
            if (IsSuperAdmin) continue;
            foreach (string station in stations)
            {
                bool here = Can(code, station);
                if (here != everywhere) rules.Add(new PermissionRuleDto(code, station, !here));
            }
        }
        return new AccountAccess(true, false, rules);
    }

    /// <summary>Empreinte des droits : change si une regle, le drapeau ou l'activation changent (avertit un poste connecte, ne porte aucun secret).</summary>
    public string Fingerprint => (IsEnabled ? "1" : "0") + (IsSuperAdmin ? "1" : "0") + string.Join(';', Rules.Select(PermissionCatalog.Text).OrderBy(t => t, StringComparer.Ordinal));
}

/// <summary>
/// Passage par les anciens roles fixes (Observer, Host, Programmer, Admin). Ils ne decident plus de rien (ADR-0059) mais restent lisibles dans trois cas : la migration des comptes, le champ
/// <see cref="UserDto.Role"/> des postes de moins de 1.21, et le retour arriere de l'image, qui relit les colonnes Role et AllowedStations. Aucun role n'est jamais montre a l'ecran.
/// </summary>
public static class LegacyRoles
{
    /// <summary>Valeur de la colonne des stations d'un compte qui ne couvre aucun ancien role : pour une ancienne image, aucune station ne s'y reconnait.</summary>
    public const string NoStation = "-";

    private static readonly string[] ObserverStation =
    {
        Perm.AntenneVoir, Perm.MediathequeVoir, Perm.MediathequeEcouter, Perm.ProgrammationVoir, Perm.VoixVoir, Perm.CartwallVoir, Perm.DiffusionVoir, Perm.TraitementVoir,
    };
    private static readonly string[] HostStation =
    {
        Perm.AntennePiloter, Perm.AntennePlaylist, Perm.AntenneStudio, Perm.AntenneDeclencher, Perm.MediathequeMarqueurs, Perm.VoixEnregistrer, Perm.CartwallModifier,
        Perm.PigesVoir, Perm.PigesEcouter, Perm.PigesTelecharger,
    };
    private static readonly string[] ProgrammerStation =
    {
        Perm.AntenneHeures, Perm.MediathequeAjouter, Perm.MediathequeModifier, Perm.MediathequeClasser, Perm.MediathequeSupprimer, Perm.MediathequeSources,
        Perm.ProgrammationLog, Perm.ProgrammationGenerer, Perm.ProgrammationHorloges, Perm.ProgrammationGrille, Perm.ProgrammationRegles, Perm.ProgrammationCampagnes, Perm.ProgrammationEvenements,
        Perm.PigesRegler, Perm.RapportsVoir, Perm.RapportsExporter, Perm.DiffusionEncodeurs,
    };
    private static readonly string[] AdminStation =
    {
        Perm.AntenneForcer, Perm.DiffusionSorties, Perm.TraitementBypass, Perm.TraitementRegler, Perm.TraitementLicence,
        Perm.StationsVoir, Perm.StationsModifier, Perm.StationsActiver,
    };
    private static readonly string[] AdminServer =
    {
        Perm.ComptesVoir, Perm.ComptesCreer, Perm.ComptesModifier, Perm.ComptesDroits, Perm.ComptesSecurite, Perm.ComptesSupprimer, Perm.ServeurJournal,
    };

    /// <summary>Ce qu'un ancien administrateur n'avait que sans restriction de station : un administrateur limite a des stations ne le recoit pas.</summary>
    public static readonly IReadOnlyList<string> UnrestrictedAdminOnly = new[]
    {
        Perm.StationsCreer, Perm.StationsSupprimer, Perm.ServeurAlertes, Perm.ServeurPostes, Perm.ServeurStockage,
    };

    /// <summary>Droits par station couverts par un ancien role (cumulatifs).</summary>
    public static IReadOnlyList<string> StationPermissions(UserRole role)
    {
        var codes = new List<string>(ObserverStation);
        if (role >= UserRole.Host) codes.AddRange(HostStation);
        if (role >= UserRole.Programmer) codes.AddRange(ProgrammerStation);
        if (role >= UserRole.Admin) codes.AddRange(AdminStation);
        return codes;
    }

    /// <summary>Droits de tout le serveur couverts par un ancien role, hors applications.</summary>
    public static IReadOnlyList<string> ServerPermissions(UserRole role)
    {
        var codes = new List<string>();
        if (role >= UserRole.Admin) codes.AddRange(AdminServer);
        return codes;
    }

    /// <summary>Un ancien administrateur sans restriction de station devient super administrateur.</summary>
    public static bool IsSuperAdmin(UserRole role, IReadOnlyList<string>? stations) => role == UserRole.Admin && (stations is null || stations.Count == 0);

    /// <summary>
    /// Regles qui donnent exactement les droits d'un ancien role sur ses stations : des codes exacts, pas de joker, pour qu'un droit ajoute un jour au catalogue ne soit accorde a personne
    /// par ricochet. Sans liste de stations : toutes les stations. Les applications gardent le joker : tout ancien compte les ouvrait (le rôle minimal d'une application reste lu, ADR-0059).
    /// </summary>
    public static IReadOnlyList<PermissionRuleDto> Rules(UserRole role, IReadOnlyList<string>? stations)
    {
        var rules = new List<PermissionRuleDto>();
        foreach (string code in ServerPermissions(role)) rules.Add(new PermissionRuleDto(code));
        rules.Add(new PermissionRuleDto(PermissionCatalog.ApplicationsPrefix + "*"));
        var codes = StationPermissions(role);
        if (stations is null || stations.Count == 0)
        {
            foreach (string code in codes) rules.Add(new PermissionRuleDto(code));
            return rules;
        }
        foreach (string station in stations.Select(s => s.Trim().ToUpperInvariant()).Where(s => s.Length > 0).Distinct())
            foreach (string code in codes) rules.Add(new PermissionRuleDto(code, station));
        return rules;
    }

    /// <summary>Les droits d'un compte vu par un ancien serveur (contrat de moins de 1.21) : le poste 1.21 se replie sur son role et ses stations.</summary>
    public static AccountAccess Access(UserRole role, IReadOnlyList<string>? stations, bool enabled = true)
        => new(enabled, IsSuperAdmin(role, stations), IsSuperAdmin(role, stations) ? Array.Empty<PermissionRuleDto>() : Rules(role, stations));

    /// <summary>
    /// L'ancien role et les stations qui disent au mieux ces droits, jamais plus qu'eux : le plus haut role entierement couvert. Ecrits dans les colonnes historiques pour le retour arriere de
    /// l'image et rendus aux postes de moins de 1.21. Un compte qui ne couvre rien recoit <see cref="NoStation"/> : une ancienne image ne lui ouvre aucune station.
    /// </summary>
    public static (UserRole Role, IReadOnlyList<string> Stations) Deduce(AccountAccess access, IEnumerable<string> allStations)
    {
        var known = allStations.Select(s => s.Trim().ToUpperInvariant()).Where(s => s.Length > 0).Distinct().OrderBy(s => s, StringComparer.Ordinal).ToList();
        if (access.IsSuperAdmin) return (UserRole.Admin, Array.Empty<string>());
        // Les stations nommees par les regles comptent meme si elles ne sont pas (ou plus) connues.
        foreach (var named in access.Rules.Where(r => r.Station is not null).Select(r => r.Station!.ToUpperInvariant()))
            if (!known.Contains(named)) known.Add(named);
        known.Sort(StringComparer.Ordinal);
        foreach (var role in new[] { UserRole.Admin, UserRole.Programmer, UserRole.Host, UserRole.Observer })
        {
            if (!ServerPermissions(role).All(p => access.Can(p))) continue;
            var codes = StationPermissions(role);
            if (codes.All(access.CanEverywhere))
            {
                // Pour une ancienne image, administrateur sans station veut dire tout le serveur : si le compte n'a pas ce reste, on nomme ses stations.
                if (role == UserRole.Admin && !UnrestrictedAdminOnly.All(p => access.Can(p))) return (role, known.Count > 0 ? known : new List<string> { NoStation });
                return (role, Array.Empty<string>());
            }
            var covered = known.Where(s => codes.All(p => access.Can(p, s))).ToList();
            if (covered.Count > 0) return (role, covered);
        }
        return (UserRole.Observer, new[] { NoStation });
    }
}

/// <summary>Ligne du resume des droits d'un compte : categorie, ou cela vaut, ce que le compte peut y faire.</summary>
public sealed record AccessSummaryLine(string Category, string Where, IReadOnlyList<string> Labels);

/// <summary>Ce qu'un compte peut faire reellement, en francais : ce qu'on relit apres avoir regle ses droits, regles et refus deja appliques.</summary>
public static class AccessSummary
{
    public const string SuperAdminText = "Super administrateur : tous les droits, sur toutes les stations, sans restriction possible.";
    public const string NothingText = "Ce compte peut se connecter, mais n'a encore aucun droit.";
    public const string DisabledText = "Compte désactivé : il ne peut rien faire.";

    /// <summary>Le resume complet : une phrase pour un super administrateur, un compte sans droit ou desactive, sinon des lignes par categorie.</summary>
    public static IReadOnlyList<AccessSummaryLine> Lines(AccountAccess access, IReadOnlyList<string> stations, IReadOnlyList<PermissionCategory>? catalog = null)
    {
        var lines = new List<AccessSummaryLine>();
        if (!access.IsEnabled || access.IsSuperAdmin) return lines;
        var all = stations.Select(s => s.ToUpperInvariant()).Distinct().OrderBy(s => s, StringComparer.Ordinal).ToList();
        foreach (var named in access.Rules.Where(r => r.Station is not null).Select(r => r.Station!.ToUpperInvariant()).Distinct())
            if (!all.Contains(named)) all.Add(named);
        foreach (var category in catalog ?? PermissionCatalog.Categories)
        {
            // Un droit par station se range sous l'ensemble exact des stations ou il vaut, dans l'ordre du catalogue.
            var groups = new List<(string Where, List<string> Labels)>();
            foreach (var p in category.Permissions)
            {
                string? where = p.Scope == PermissionScope.Server
                    ? (access.Can(p.Code) ? "tout le serveur" : null)
                    : Where(access, p.Code, all);
                if (where is null) continue;
                var group = groups.FirstOrDefault(g => g.Where == where);
                if (group.Labels is null) groups.Add((where, new List<string> { p.Label }));
                else group.Labels.Add(p.Label);
            }
            foreach (var (where, labels) in groups) lines.Add(new AccessSummaryLine(category.Label, where, labels));
        }
        return lines;
    }

    /// <summary>La phrase seule, quand il n'y a pas de lignes a montrer ; null sinon.</summary>
    public static string? Sentence(AccountAccess access, IReadOnlyList<AccessSummaryLine> lines)
        => !access.IsEnabled ? DisabledText : access.IsSuperAdmin ? SuperAdminText : lines.Count == 0 ? NothingText : null;

    private static string? Where(AccountAccess access, string code, List<string> stations)
    {
        if (access.CanEverywhere(code)) return "toutes les stations";
        var yes = stations.Where(s => access.Can(code, s)).ToList();
        if (yes.Count == 0) return null;
        // Autorise partout sauf exceptions : c'est l'exception qu'il faut lire, y compris pour une station a venir.
        if (access.Can(code))
        {
            var no = stations.Where(s => !access.Can(code, s)).ToList();
            return no.Count > 0 ? "toutes les stations sauf " + string.Join(", ", no) : "toutes les stations";
        }
        return string.Join(", ", yes);
    }

    /// <summary>Stations ou le compte a au moins un droit : « toutes », une liste, ou « aucune ».</summary>
    public static string StationsText(AccountAccess access, IReadOnlyList<string> stations)
    {
        if (!access.IsEnabled) return "aucune";
        if (access.IsSuperAdmin) return "toutes";
        var seen = stations.Where(access.CanSeeStation).ToList();
        foreach (var named in access.Rules.Where(r => r.Station is not null && !r.Deny).Select(r => r.Station!.ToUpperInvariant()).Distinct())
            if (!seen.Contains(named, StringComparer.OrdinalIgnoreCase) && access.CanSeeStation(named)) seen.Add(named);
        if (seen.Count == 0) return "aucune";
        return stations.Count > 0 && stations.All(s => seen.Contains(s, StringComparer.OrdinalIgnoreCase)) && access.Rules.Any(r => r.Station is null && !r.Deny && PermissionCatalog.AppliesToStations(r.Pattern)) ? "toutes" : string.Join(", ", seen);
    }
}
