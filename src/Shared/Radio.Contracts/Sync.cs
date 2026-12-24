namespace Radio.Contracts;

/// <summary>
/// Domaines de synchronisation des postes (contrat 1.14, ADR-0048) : chaque enregistrement qui touche ces donnees, quel que soit le processus
/// (API, administration web, ligne de commande, generation automatique), incremente la version du domaine pour la station. Le poste
/// compare les versions qu'il connait a celles du serveur et recharge les ecrans concernes.
/// </summary>
public static class SyncDomains
{
    /// <summary>Categories de la mediatheque (arbre, listes de choix des editeurs).</summary>
    public const string Categories = "categories";
    /// <summary>Elements de la mediatheque et dossiers virtuels (arbre, recherche, fiche, marqueurs) ; pas les statistiques de diffusion.</summary>
    public const string Media = "media";
    /// <summary>Horloges et leurs creneaux.</summary>
    public const string Clocks = "clocks";
    /// <summary>Grille jour × heure et exceptions.</summary>
    public const string Grid = "grid";
    /// <summary>Sequences musicales.</summary>
    public const string Sequences = "sequences";
    /// <summary>Regles de rotation de la station et surcharges par categorie.</summary>
    public const string Rules = "rules";
    /// <summary>Listes de la station : liste principale et ecrans.</summary>
    public const string Lists = "lists";
    /// <summary>Campagnes publicitaires et leurs reservations.</summary>
    public const string Campaigns = "campaigns";
    /// <summary>Heures generees du log et leurs lignes (generation, retouches, chargement a l'antenne).</summary>
    public const string Log = "log";
    /// <summary>Voix a preparer : emplacements voice track, voix libres et voix posees des heures du log.</summary>
    public const string Voice = "voice";
    /// <summary>Reglages de la station : nom, fuseau, bouche-trous, secours, generation automatique, piges, encodeurs, now-playing.</summary>
    public const string Settings = "settings";

    /// <summary>Tous les domaines, dans l'ordre ecrit par la documentation.</summary>
    public static readonly IReadOnlyList<string> All = new[] { Categories, Media, Clocks, Grid, Sequences, Rules, Lists, Campaigns, Log, Voice, Settings };

    public static bool IsKnown(string? domain) => domain is not null && All.Contains(domain, StringComparer.Ordinal);
}

/// <summary>
/// Versions de synchronisation d'une station (contrat 1.14, ADR-0048). <see cref="Full"/> : tous les domaines (GET S/sync, message « sync »
/// envoye a l'ouverture du WebSocket) ; sinon seulement les domaines qui viennent de changer (message « sync » pousse par le serveur, changements
/// rapproches regroupes). Une version absente vaut 0 (jamais modifie). Le poste recharge un domaine quand sa version differe de celle qu'il
/// connait, dans un sens ou dans l'autre (base restauree).
/// </summary>
public sealed record SyncVersionsDto(int StationId, string StationCode, Dictionary<string, long> Versions, bool Full, DateTime AtUtc);

/// <summary>Creation d'une categorie de la mediatheque par l'API (contrat 1.14, POST S/categories, programmateur) : memes regles que l'administration web.</summary>
public sealed record CategoryCreateRequest(string Code, string? Name = null, ItemKind Kind = ItemKind.Music, string? Color = null);
