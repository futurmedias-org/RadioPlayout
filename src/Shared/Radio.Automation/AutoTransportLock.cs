namespace Radio.Automation;

/// <summary>
/// Verrou de transport en AUTO (complement ADR-0008 du 2026-10, demande de l'exploitant) : en AUTO, l'automation tient l'antenne seule et
/// aucun geste de transport venu de l'exterieur ne peut l'interrompre par accident. Les commandes publiques listees ici sont refusees en
/// AUTO, au serveur (API, <c>AirCommands</c>) comme en studio local (<c>LocalAirController</c>) : un poste d'une ancienne version ou un appel
/// direct a l'API est donc protege aussi. Pour agir, l'animateur passe d'abord en ASSIST ou LIVE.
/// <para>
/// L'automation interne n'est pas concernee : enchainement, heures fixes, bouche-trou, reprise de secours de la securite d'antenne, reprise
/// du serveur apres perte du client et listes d'actions programmees appellent <see cref="AutomationEngine"/> directement (le moteur, lui,
/// n'a pas de verrou).
/// </para>
/// </summary>
public static class AutoTransportLock
{
    /// <summary>Refus ecrit au poste (cite tel quel dans la derniere information) et au journal d'audit.</summary>
    public const string Refusal = "Refusé en AUTO (sécurité) : passez en ASSIST ou LIVE";

    /// <summary>
    /// Commandes publiques de transport : PLAY NEXT, FADE, STOP generaux, STOP / FADE d'un deck, PAUSE / REPRENDRE, reprise a l'heure
    /// courante (elle coupe le lecteur en cours pour repartir ailleurs) et ON (jouer maintenant). Tout le reste (mode, edition de playlist,
    /// marqueurs, chargement d'heure) reste permis en AUTO.
    /// </summary>
    public static IReadOnlyList<string> Commands { get; } = ["PlayNext", "Fade", "Stop", "StopEntry", "FadeEntry", "Pause", "Unpause", "Resume", "PlayNow"];

    /// <summary>La commande est un geste de transport (refusee en AUTO).</summary>
    public static bool IsTransport(string? kind) => kind is not null && Commands.Contains(kind, StringComparer.Ordinal);

    /// <summary>Vrai quand la commande doit etre refusee dans ce mode.</summary>
    public static bool Blocks(PlayoutMode mode, string? kind) => mode == PlayoutMode.Auto && IsTransport(kind);
}
