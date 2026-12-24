using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using SeverityLevel = Radio.Client.Presentation.Shell.Severity;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Etat d'antenne d'une station dans la barre de titre : un point de couleur, jamais seul (l'etat s'ecrit dans l'infobulle et le nom accessible de la station).
/// <see cref="Severity"/> donne la couleur (vert : a l'antenne ; bleu : demarrage ou arret ; ambre : arretee, en pause, rien a l'antenne, liaison perdue ; rose : en erreur,
/// silence ; null : etat inconnu, gris) ; <see cref="Hollow"/> dessine un anneau plutot qu'un point quand l'antenne ne tourne pas : la difference se lit aussi sans couleur.
/// </summary>
/// <param name="Label">L'etat en capitales, court (« À L'ANTENNE · AUTO », « ARRÊTÉE », « SILENCE »).</param>
/// <param name="Words">L'etat dans une phrase, pour l'infobulle (« à l'antenne en AUTO : Blinding Lights »).</param>
public sealed record StationIndicator(Severity? Severity, bool Hollow, string Label, string Words)
{
    /// <summary>
    /// La station ouverte sur ce poste : ce que le poste en sait vraiment (liaison, hebergement de l'antenne, silence, pause, element a l'antenne, mode d'antenne).
    /// Le plus grave d'abord : une liaison perdue ou une antenne arretee priment sur le mode.
    /// </summary>
    public static StationIndicator ForOpen(MainViewModel main)
    {
        if (main.IsSessionExpired) return new(SeverityLevel.Warning, false, "SESSION EXPIRÉE", "session expirée : ce poste ne pilote plus l'antenne, le serveur la continue");
        if (!main.ServerConnected) return new(SeverityLevel.Warning, false, "SERVEUR PERDU", "liaison au serveur perdue");
        if (main.AirHostingState is { } state) return Hosting(state, main.AirHostingReason);
        if (main.ActiveAlerts.Contains("SILENCE")) return new(SeverityLevel.Error, false, "SILENCE", "silence à l'antenne");
        string mode = main.ModeLabel;
        if (main.IsPaused) return new(SeverityLevel.Warning, false, $"EN PAUSE · {mode}", $"antenne en pause, en {mode}");
        if (main.HasCurrent) return new(SeverityLevel.Ok, false, $"À L'ANTENNE · {mode}", $"à l'antenne en {mode} : {main.CurrentTitle}");
        return new(SeverityLevel.Warning, true, $"RIEN À L'ANTENNE · {mode}", $"rien à l'antenne, en {mode}");
    }

    /// <summary>Une autre station du compte : son hebergement sur le serveur, tel que la liste des stations le dit (contrat 1.15) ; un serveur plus ancien ne le dit pas.</summary>
    public static StationIndicator ForOther(StationSummaryDto station)
        => station.State is { Length: > 0 } state ? Hosting(state, station.StateReason)
            : new(null, true, "ÉTAT INCONNU", "état de l'antenne non communiqué par ce serveur");

    private static StationIndicator Hosting(string state, string? reason)
    {
        if (state == StationHostingStates.OnAir) return new(SeverityLevel.Ok, false, "À L'ANTENNE", "à l'antenne sur le serveur");
        string why = string.IsNullOrWhiteSpace(reason) ? "" : " : " + reason.Trim().TrimEnd('.');
        return new(StationHostingText.SeverityOf(state), state != StationHostingStates.Error, StationHostingText.Pill(state), $"antenne {StationHostingText.Words(state)} sur le serveur{why}");
    }
}
