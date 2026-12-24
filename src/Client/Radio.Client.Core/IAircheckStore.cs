using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Piges vues du poste : les heures enregistrees par le logger d'antenne du serveur (liste par journee), le telechargement d'une heure
/// vers un fichier local avec progression, la retention et la qualite. Implemente par l'API, et en memoire pour la demonstration.
/// </summary>
public interface IAircheckStore
{
    /// <summary>Journees (date locale de la station) de <paramref name="from"/> a <paramref name="to"/> incluses qui ont au moins une pige, la plus recente en premier.</summary>
    Task<IReadOnlyList<AircheckDayDto>> ListAsync(DateOnly from, DateOnly to, CancellationToken ct = default);

    /// <summary>
    /// Telecharge la pige d'une heure vers <paramref name="targetPath"/> (ecriture atomique, reprise d'un « .part » interrompu), progress = part recue (0..1).
    /// Leve pour l'heure en cours d'enregistrement (409 cote serveur) et pour une heure sans fichier (404).
    /// </summary>
    Task DownloadAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default);

    /// <summary>Copie locale pour l'ecoute au casque (droit piges.ecouter, contrat 1.21) ; un magasin qui ne fait pas la difference telecharge.</summary>
    Task FetchForListeningAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default) => DownloadAsync(date, hour, targetPath, progress, ct);

    Task<AircheckSettingsDto> GetSettingsAsync(CancellationToken ct = default);

    /// <summary>
    /// Role Programmer cote serveur (ApiException 403 sinon) ; 1 a 365 jours ; qualite parmi <see cref="AircheckConventions.BitrateChoices"/>,
    /// null = inchangee. Un seul envoi pour les deux reglages, appliques a la prochaine heure ronde.
    /// </summary>
    Task<AircheckSettingsDto> SaveSettingsAsync(int retentionDays, int? bitrateKbps = null, CancellationToken ct = default);
}
