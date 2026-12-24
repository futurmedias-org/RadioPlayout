using Radio.Contracts;
using Radio.Server.Api.Hosting;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Secours;

namespace Radio.Server.Api.Admin;

/// <summary>Ce qui demande l'attention sur une station : rien, a regarder, ou en panne.</summary>
public enum StationAttention { None, Warning, Critical }

/// <summary>
/// Etat d'une station tel que les pages le montrent partout (touches du pont, tableau d'antenne, en-tete de page) : texte toujours ecrit, ton de la lampe, niveau d'attention. Lu en
/// memoire : etat d'antenne et sante pour une station tenue ici, etat d'hebergement sinon.
/// </summary>
/// <param name="Label">Texte de la pastille (« ON AIR · SERVEUR »).</param>
/// <param name="ShortLabel">Texte de la touche, plus court (« ON AIR »).</param>
/// <param name="Tone">Ton de la pastille et de la lampe : onair, cue, error, warning, info, neutral.</param>
/// <param name="Secours">Etat du flux de secours d'une station couverte ; null sinon. Sans source, la station demande attention, meme si tout le reste va bien.</param>
public sealed record StationSignal(StationInfo Station, bool Hosted, string Label, string ShortLabel, string Tone, StationAttention Attention, int Problems, HealthReportDto? Health, StationHostingStatus Hosting, SecoursReadiness? Secours = null)
{
    /// <summary>Classe CSS du niveau d'attention ; vide quand tout va bien.</summary>
    public string AttentionClass => Attention switch { StationAttention.Critical => "sev-critical", StationAttention.Warning => "sev-warning", _ => "" };

    /// <summary>Problemes en clair, le plus grave d'abord : controles de sante pas au vert d'une station tenue ici, raison de l'etat d'une station en erreur ou en attente, flux de secours sans source.</summary>
    public IEnumerable<(string Name, string Message, bool Critical)> ProblemLines()
    {
        if (Health is { } h)
        {
            foreach (var c in h.Checks.Where(c => c.Status == HealthStatus.Failed)) yield return (CheckLabel(c.Name), c.Message, true);
            // Avant les autres avertissements : le tableau n'en montre que deux par ligne, et personne d'autre ne le dit.
            if (Secours is { Problem: { } lost }) yield return (SecoursLabel, lost, false);
            foreach (var c in h.Checks.Where(c => c.Status == HealthStatus.Degraded)) yield return (CheckLabel(c.Name), c.Message, false);
            yield break;
        }
        if (Hosting.State is StationHostingStates.Error or StationHostingStates.Pending && Hosting.Reason is { Length: > 0 } reason)
            yield return ("", reason, Hosting.State == StationHostingStates.Error);
        if (Secours is { Problem: { } noSource }) yield return (SecoursLabel, noSource, false);
    }

    public const string SecoursLabel = "Flux de secours";

    public static string CheckLabel(string name) => name switch
    {
        "audio" => "Horloge audio",
        "base" => "Base de données",
        "silence" => "Silence",
        "encodeurs" => "Sorties",
        "traitement" => "Stereo Tool",
        "logger" => "Logger de piges",
        _ => name,
    };

    public static StationSignal Read(StationInfo s, IStationHosting hosting, SecoursReadiness? secours = null)
    {
        var signal = ReadState(s, hosting);
        if (secours is null) return signal;
        if (secours.CanTakeOver) return signal with { Secours = secours };
        return signal with { Secours = secours, Problems = signal.Problems + 1, Attention = signal.Attention == StationAttention.None ? StationAttention.Warning : signal.Attention };
    }

    private static StationSignal ReadState(StationInfo s, IStationHosting hosting)
    {
        var status = hosting.Describe(s.Code, s.IsEnabled);
        if (hosting.Get(s.Code) is { } runtime)
        {
            var air = runtime.Service.State;
            var health = runtime.Health?.Evaluate();
            int problems = health?.Checks.Count(c => c.Status != HealthStatus.Ok) ?? 0;
            var attention = air is ServerAirState.Stopped ? StationAttention.Critical : health?.Status switch
            {
                HealthStatus.Failed => StationAttention.Critical,
                HealthStatus.Degraded => StationAttention.Warning,
                _ => StationAttention.None,
            };
            return air switch
            {
                ServerAirState.OnAir => new(s, true, "ON AIR · SERVEUR", "ON AIR", "onair", attention, problems, health, status),
                ServerAirState.Standby => new(s, true, "ANTENNE AU STUDIO", "AU STUDIO", "cue", attention, problems, health, status),
                _ => new(s, true, "ANTENNE ARRÊTÉE", "ARRÊTÉE", "error", attention, problems, health, status),
            };
        }
        return status.State switch
        {
            StationHostingStates.Error => new(s, false, "EN ERREUR", "EN ERREUR", "error", StationAttention.Critical, 1, null, status),
            StationHostingStates.Pending => new(s, false, "EN ATTENTE", "EN ATTENTE", "warning", StationAttention.Warning, 1, null, status),
            StationHostingStates.Starting => new(s, false, "DÉMARRAGE", "DÉMARRAGE", "info", StationAttention.None, 0, null, status),
            StationHostingStates.Stopping => new(s, false, "ARRÊT EN COURS", "ARRÊT", "info", StationAttention.None, 0, null, status),
            _ when !s.IsEnabled => new(s, false, "STATION DÉSACTIVÉE", "DÉSACTIVÉE", "neutral", StationAttention.None, 0, null, status),
            _ when hosting.Mode != "single" => new(s, false, "PAS À L'ANTENNE ICI", "ARRÊTÉE", "neutral", StationAttention.None, 0, null, status),
            _ => new(s, false, "NON TENUE PAR CE SERVEUR", "AILLEURS", "neutral", StationAttention.None, 0, null, status),
        };
    }
}
