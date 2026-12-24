using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Avancement d'une generation vu par le poste (contrat 1.27) : le dernier etat relu au serveur, et <paramref name="Reconnecting"/>
/// quand la derniere lecture a echoue (reseau, mandataire) et que le poste reessaie : rien n'est arrete sur le serveur.
/// </summary>
public sealed record GenerationProgress(GenerationJobDto Job, bool Reconnecting = false);

/// <summary>
/// Refus : une generation tourne deja pour la station (409 generation_busy, ou ancien serveur). Rien n'a ete lance par ce poste. <see cref="Running"/> :
/// la generation suivie en cours (contrat 1.27), que le poste peut suivre ; null quand le verrou est tenu par la generation de la nuit, la ligne de
/// commande ou un serveur plus ancien.
/// </summary>
public sealed class GenerationInProgressException : Exception
{
    public GenerationInProgressException(string message, GenerationJobDto? running = null, Exception? inner = null) : base(message, inner) => Running = running;
    public GenerationJobDto? Running { get; }
}

/// <summary>La generation suivie s'est arretee en route sur le serveur (erreur, arret du serveur) : <see cref="Job"/> dit pourquoi et ce qui est deja ecrit.</summary>
public sealed class GenerationInterruptedException : Exception
{
    public GenerationInterruptedException(GenerationJobDto job) : base(job.Error ?? "génération interrompue sur le serveur") => Job = job;
    public GenerationJobDto Job { get; }
}

/// <summary>
/// Le poste ne sait pas ce qu'est devenue une generation : pas de reponse dans le delai, liaison coupee trop longtemps, serveur redemarre, session
/// expiree. Jamais « refusée » : le serveur l'a peut-etre faite, ou la fait encore. L'ecran relit les heures et le dit (complement ADR-0011 du 2026-11-09).
/// </summary>
public sealed class GenerationOutcomeUnknownException : Exception
{
    public GenerationOutcomeUnknownException(string message, Exception? inner = null) : base(message, inner) { }
}

/// <summary>Phrases du poste pour les generations courtes dont la reponse ne vient pas (« Régénérer l'heure », « Régénérer la suite »).</summary>
public static class GenerationOutcome
{
    public const string HourUnknown = "Le serveur n'a pas répondu à temps : l'heure a peut-être été régénérée. Elle est relue ; vérifiez-la avant de recommencer.";
    public const string TailUnknown = "Le serveur n'a pas répondu à temps : la suite de l'heure a peut-être été régénérée. L'heure est relue ; vérifiez-la avant de recommencer.";
    /// <summary>« Recharger l'heure » (contrat 1.35) sans reponse : la playlist d'antenne a peut-etre ete rechargee.</summary>
    public const string ReloadUnknown = "Le serveur n'a pas répondu à temps : l'heure a peut-être été rechargée dans la playlist d'antenne. Elle est relue ; vérifiez-la avant de recommencer.";

    /// <summary>Le serveur refuse la lecture de l'etat pendant le suivi (code du telephone redemande, droit retire) : la generation, elle, n'est pas refusee.</summary>
    public static string FollowRefused(string why)
        => $"Le serveur ne laisse plus ce poste suivre la génération ({why}) : elle continue peut-être de son côté. Les heures sont relues ; vérifiez-les avant de relancer.";

    /// <summary>
    /// Echec de transport (pas une reponse du serveur) : reseau, liaison coupee, delai du poste depasse alors que l'appelant n'a rien annule. Le serveur
    /// a pu recevoir la demande et la traiter.
    /// </summary>
    public static bool IsTransport(Exception ex, CancellationToken ct)
        => ex is HttpRequestException or IOException || (ex is OperationCanceledException && !ct.IsCancellationRequested);
}
