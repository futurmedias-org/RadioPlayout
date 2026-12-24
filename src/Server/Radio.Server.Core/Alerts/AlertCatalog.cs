using Radio.Server.Data;

namespace Radio.Server.Core.Alerts;

/// <summary>
/// Un evenement d'alerte (ADR-0053) : cle stable (en base, dans les webhooks), libelle, gravite, explication de l'administration ;
/// <paramref name="RecoveryTitle"/> non nul = probleme qui a une fin annoncee ; <paramref name="ConfirmSeconds"/> = duree sous laquelle un probleme
/// isole n'est pas annonce (une reconnexion de quelques secondes ne vaut pas un message). <paramref name="OnByDefault"/> : evenement ajoute apres la publication du catalogue ; un webhook
/// deja enregistre n'a pas pu le refuser, il le recoit tant qu'il ne l'a pas decoche (voir <see cref="AlertEvents.ChosenBy"/>).
/// </summary>
public sealed record AlertEventDefinition(string Key, string Label, AlertSeverity Severity, string Help, string? RecoveryTitle = null, int ConfirmSeconds = 0, bool OnByDefault = false)
{
    public bool HasEnd => RecoveryTitle is not null;
    public TimeSpan Confirm => TimeSpan.FromSeconds(ConfirmSeconds);
}

/// <summary>
/// Catalogue des evenements : un evenement nouveau tient en une ligne ici et un <see cref="AlertSignal"/> la ou il se produit. La page d'administration,
/// le filtre des webhooks, le regroupement et le message Discord en decoulent. Une cle ne change plus une fois publiee : elle est gardee en base.
/// </summary>
public static class AlertEvents
{
    private static readonly List<AlertEventDefinition> Catalog = new();

    public static readonly AlertEventDefinition Silence = Add("silence", "Silence à l'antenne", AlertSeverity.Critical, "Plus aucun son alors que le serveur tient l'antenne.", "Retour du son", 5);
    public static readonly AlertEventDefinition StationDown = Add("station-panne", "Station en panne", AlertSeverity.Critical, "La station ne démarre pas, attend une place libre, ou son moteur audio est figé.", "Station de nouveau à l'antenne", 10);
    public static readonly AlertEventDefinition StationStopped = Add("station-arret", "Station arrêtée", AlertSeverity.Warning, "La station a quitté l'antenne de ce serveur : désactivée, supprimée ou retirée de sa liste.", "Station redémarrée", 10);
    public static readonly AlertEventDefinition OutputDown = Add("sortie", "Sortie déconnectée", AlertSeverity.Critical, "Un flux ne joint plus son serveur de diffusion, ou n'envoie plus rien.", "Sortie reconnectée", 20);
    public static readonly AlertEventDefinition Processing = Add("traitement", "Stereo Tool hors traitement", AlertSeverity.Warning, "Les sorties traitées passent le son brut : panne de Stereo Tool ou bypass demandé.", "Stereo Tool de nouveau actif", 20);
    public static readonly AlertEventDefinition Airchecks = Add("piges", "Piges interrompues", AlertSeverity.Warning, "L'enregistrement de l'antenne est arrêté ou bloqué.", "Piges rétablies", 30);
    public static readonly AlertEventDefinition AircheckArchive = Add("piges-envoi", "Piges en retard d'envoi sur S3", AlertSeverity.Warning, "Les piges ne partent plus vers le stockage S3 depuis plus de deux heures, l'espace disque baisse avec des fichiers en attente, ou des heures envoyées ne sont plus dans le bucket. L'antenne et l'enregistrement continuent.", "Envoi des piges rétabli", 30, onByDefault: true);
    public static readonly AlertEventDefinition Database = Add("base", "Base de données injoignable", AlertSeverity.Warning, "L'antenne continue, ses écritures attendent le retour de la base.", "Base de données rétablie", 30);
    public static readonly AlertEventDefinition SecoursInactive = Add("secours", "Flux de secours sans source", AlertSeverity.Warning, "Une station couverte par le flux de secours n'a plus de sortie locale active : si le serveur s'arrête, rien ne prend le relais.", "Flux de secours de nouveau prêt", 30, onByDefault: true);
    public static readonly AlertEventDefinition UnreadableFile = Add("fichier", "Fichier illisible", AlertSeverity.Warning, "Un élément de la playlist n'a pas pu être lu ou reste introuvable.");
    public static readonly AlertEventDefinition GenerationFailed = Add("generation", "Génération en échec", AlertSeverity.Warning, "La génération automatique de la programmation n'a pas abouti.", "Génération de nouveau réussie");
    public static readonly AlertEventDefinition LowHorizon = Add("horizon", "Peu d'heures planifiées d'avance", AlertSeverity.Warning, "La programmation s'arrête sous le seuil d'alerte de la station.", "Programmation de nouveau planifiée");
    public static readonly AlertEventDefinition ServerStarted = Add("demarrage", "Serveur démarré", AlertSeverity.Info, "Le serveur d'antenne vient de démarrer ou de redémarrer.");

    public static IReadOnlyList<AlertEventDefinition> All => Catalog;

    public static AlertEventDefinition? Find(string? key) => Catalog.FirstOrDefault(e => e.Key == key);

    /// <summary>Marque d'un evenement refuse, gardee avec les evenements du webhook : « !secours ».</summary>
    private const char Refused = '!';

    /// <summary>
    /// Evenements que recoit un webhook : ceux qu'il a coches, et ceux apparus depuis qu'il a ete enregistre, qu'il n'a pas pu refuser. Sans cela, un evenement ajoute au catalogue n'arriverait
    /// dans aucun salon existant, et personne ne le saurait. Decoche et enregistre, il est refuse pour de bon.
    /// </summary>
    public static IReadOnlyList<string> ChosenBy(string? storedEvents)
    {
        var stored = AlertRule.SplitList(storedEvents).ToList();
        return stored.Where(k => k[0] != Refused).Concat(Catalog.Where(e => e.OnByDefault && !stored.Contains(Refused + e.Key)).Select(e => e.Key)).Distinct().ToList();
    }

    /// <summary>Forme gardee en base : les evenements coches, plus le refus de ceux qu'on recevrait sinon.</summary>
    public static string ToStored(IEnumerable<string> chosen)
    {
        var keys = chosen.ToList();
        return string.Join(',', Catalog.Where(e => keys.Contains(e.Key)).Select(e => e.Key).Concat(Catalog.Where(e => e.OnByDefault && !keys.Contains(e.Key)).Select(e => Refused + e.Key)));
    }

    public static string SeverityLabel(AlertSeverity severity) => severity switch
    {
        AlertSeverity.Critical => "Critique",
        AlertSeverity.Warning => "Attention",
        _ => "Information",
    };

    private static AlertEventDefinition Add(string key, string label, AlertSeverity severity, string help, string? recoveryTitle = null, int confirmSeconds = 0, bool onByDefault = false)
    {
        var definition = new AlertEventDefinition(key, label, severity, help, recoveryTitle, confirmSeconds, onByDefault);
        Catalog.Add(definition);
        return definition;
    }
}

public enum AlertPhase
{
    /// <summary>Un probleme commence (ou revient) pour un sujet.</summary>
    Problem,
    /// <summary>Le probleme de ce sujet est termine.</summary>
    Resolved,
    /// <summary>Le suivi de ce sujet s'arrete sans rien annoncer (la station s'arrete : son silence n'a plus de sens).</summary>
    Cancelled,
    /// <summary>Fait ponctuel, sans fin a annoncer.</summary>
    Occurred,
}

/// <summary>
/// Ce qu'une source signale au <see cref="AlertHub"/>. <paramref name="StationCode"/> nul = tout le serveur ; <paramref name="Subject"/> distingue plusieurs
/// problemes d'un meme evenement (le nom d'une sortie) ; <paramref name="Detail"/> est du texte libre, nettoye avant de quitter le serveur.
/// </summary>
public sealed record AlertSignal(AlertEventDefinition Event, AlertPhase Phase, string? StationCode, string Subject, string? Detail, DateTime AtUtc, DateTime? SinceUtc = null)
{
    public static AlertSignal Problem(AlertEventDefinition ev, string? station, string? detail, string subject = "", DateTime? sinceUtc = null, DateTime? atUtc = null)
        => new(ev, AlertPhase.Problem, station, subject, detail, atUtc ?? DateTime.UtcNow, sinceUtc);

    public static AlertSignal Resolved(AlertEventDefinition ev, string? station, string? detail = null, string subject = "", DateTime? atUtc = null)
        => new(ev, AlertPhase.Resolved, station, subject, detail, atUtc ?? DateTime.UtcNow);

    public static AlertSignal Cancelled(AlertEventDefinition ev, string? station, string subject = "", DateTime? atUtc = null)
        => new(ev, AlertPhase.Cancelled, station, subject, null, atUtc ?? DateTime.UtcNow);

    public static AlertSignal Occurred(AlertEventDefinition ev, string? station, string? detail, DateTime? atUtc = null)
        => new(ev, AlertPhase.Occurred, station, "", detail, atUtc ?? DateTime.UtcNow);
}

/// <summary>Ce qu'un webhook veut recevoir : ses stations (aucune = toutes), ses evenements, sa gravite minimale, son delai de regroupement.</summary>
public sealed record AlertRule(IReadOnlySet<string> Stations, IReadOnlySet<string> Events, AlertSeverity MinSeverity, TimeSpan GroupDelay)
{
    /// <summary>Un evenement de tout le serveur (sans station) passe le filtre de stations : son message ne nomme aucune station.</summary>
    public bool Matches(AlertEventDefinition ev, string? stationCode)
        => Events.Contains(ev.Key) && ev.Severity >= MinSeverity && (stationCode is null || Stations.Count == 0 || Stations.Contains(stationCode));

    public static AlertRule From(AlertWebhookRow row) => new(
        SplitList(row.Stations).ToHashSet(StringComparer.OrdinalIgnoreCase),
        AlertEvents.ChosenBy(row.Events).ToHashSet(StringComparer.Ordinal),
        row.MinSeverity,
        TimeSpan.FromSeconds(Math.Clamp(row.GroupSeconds, AlertWebhookService.MinGroupSeconds, AlertWebhookService.MaxGroupSeconds)));

    public static IEnumerable<string> SplitList(string? list)
        => (list ?? "").Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
}
