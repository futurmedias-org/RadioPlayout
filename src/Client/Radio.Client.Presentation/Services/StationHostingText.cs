using Radio.Client.Presentation.Shell;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Mots de l'hebergement d'une station (contrat 1.15, ADR-0049 du serveur) : la puce de la liste des stations (connexion), la puce de la bande
/// d'etat quand l'antenne ne tourne pas sur le serveur, l'etat vide de l'ecran Antenne. Toujours ecrits, jamais la couleur seule ; un etat
/// inconnu (serveur 1.14) ne s'ecrit pas.
/// </summary>
public static class StationHostingText
{
    /// <summary>Puce de la liste des stations : « À L'ANTENNE », « DÉMARRAGE », « ARRÊTÉE », « EN ATTENTE », « EN ERREUR » ; vide sans etat.</summary>
    public static string Pill(string? state) => state switch
    {
        StationHostingStates.OnAir => "À L'ANTENNE",
        StationHostingStates.Starting => "DÉMARRAGE",
        StationHostingStates.Stopping => "ARRÊT EN COURS",
        StationHostingStates.Stopped => "ARRÊTÉE",
        StationHostingStates.Pending => "EN ATTENTE",
        StationHostingStates.Error => "EN ERREUR",
        null or "" => "",
        _ => state.ToUpperInvariant(),
    };

    /// <summary>Puce de la bande d'etat et de la barre de titre quand l'antenne ne tourne pas sur le serveur (« ANTENNE ARRÊTÉE »…).</summary>
    public static string Chip(string? state) => state switch
    {
        StationHostingStates.OnAir => "ANTENNE OK",
        StationHostingStates.Starting => "ANTENNE EN DÉMARRAGE",
        StationHostingStates.Stopping => "ANTENNE EN COURS D'ARRÊT",
        StationHostingStates.Pending => "ANTENNE EN ATTENTE",
        StationHostingStates.Error => "ANTENNE EN ERREUR",
        _ => "ANTENNE ARRÊTÉE",
    };

    /// <summary>L'etat dans une phrase (« arrêtée », « en cours de démarrage »…).</summary>
    public static string Words(string? state) => state switch
    {
        StationHostingStates.OnAir => "à l'antenne",
        StationHostingStates.Starting => "en cours de démarrage",
        StationHostingStates.Stopping => "en cours d'arrêt",
        StationHostingStates.Pending => "en attente d'une place sur le serveur",
        StationHostingStates.Error => "en erreur",
        _ => "arrêtée",
    };

    /// <summary>Gravite : a l'antenne en ordre, demarrage et arret en information, arretee et en attente en ambre, en erreur en rouge-rose.</summary>
    public static Severity SeverityOf(string? state) => state switch
    {
        StationHostingStates.OnAir => Severity.Ok,
        StationHostingStates.Starting or StationHostingStates.Stopping => Severity.Info,
        StationHostingStates.Error => Severity.Error,
        _ => Severity.Warning,
    };

    /// <summary>Icone de l'etat (puce, etat vide).</summary>
    public static string IconOf(string? state) => state switch
    {
        StationHostingStates.OnAir => "Icon.radio-tower",
        StationHostingStates.Starting or StationHostingStates.Stopping => "Icon.loader-circle",
        StationHostingStates.Pending => "Icon.hourglass",
        StationHostingStates.Error => "Icon.circle-alert",
        _ => "Icon.circle-stop",
    };

    /// <summary>Titre de l'etat vide de l'ecran Antenne (« Antenne arrêtée sur le serveur »).</summary>
    public static string Title(string? state) => state switch
    {
        StationHostingStates.Starting => "L'antenne démarre sur le serveur",
        StationHostingStates.Stopping => "L'antenne s'arrête sur le serveur",
        StationHostingStates.Pending => "Antenne en attente sur le serveur",
        StationHostingStates.Error => "Antenne en erreur sur le serveur",
        _ => "Antenne arrêtée sur le serveur",
    };

    /// <summary>
    /// Ce qui se passe et quoi faire, pour l'etat vide de l'ecran Antenne : « L'antenne de TEST-1 ne tourne pas sur le serveur : station
    /// désactivée. Elle démarre depuis l'administration (Stations). » ; en demarrage, que le poste s'y branche tout seul.
    /// </summary>
    public static string Explain(string station, string? state, string? reason)
    {
        string why = string.IsNullOrWhiteSpace(reason) ? "" : " : " + reason.Trim().TrimEnd('.');
        return state switch
        {
            StationHostingStates.Starting => $"L'antenne de {station} démarre sur le serveur{why}. Ce poste s'y branche tout seul dès qu'elle tourne.",
            StationHostingStates.Stopping => $"L'antenne de {station} s'arrête sur le serveur{why}. Elle redémarre depuis l'administration (Stations).",
            StationHostingStates.Pending => $"L'antenne de {station} attend une place sur le serveur{why}. Ce poste s'y branche tout seul dès qu'elle tourne.",
            StationHostingStates.Error => $"L'antenne de {station} n'a pas pu démarrer sur le serveur{why}. Un nouvel essai se demande depuis l'administration (Stations).",
            _ => $"L'antenne de {station} ne tourne pas sur le serveur{why}. Elle démarre depuis l'administration (Stations).",
        };
    }

    /// <summary>Ce qui reste disponible sans antenne (etat vide, infobulle de la puce).</summary>
    public const string StillAvailable = "La Médiathèque, la Programmation et la préparation des voix restent disponibles ; ce poste se branche sur l'antenne dès qu'elle tourne.";
}
