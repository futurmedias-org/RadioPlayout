using System.Globalization;

namespace Radio.Contracts;

/// <summary>
/// Une pige : l'enregistrement d'une heure d'antenne par le logger du serveur (un fichier par heure locale de la station).
/// SizeBytes = taille actuelle du fichier ; StartedUtc = debut reel de l'enregistrement (heure ronde, ou plus tard apres un
/// redemarrage du serveur) ; IsComplete = le fichier n'est plus ecrit et sa taille est plausible pour une heure entiere ;
/// IsRecording = c'est l'heure en cours (le fichier grossit encore, il n'est pas telechargeable).
/// </summary>
public sealed record AircheckHourDto(int Hour, long SizeBytes, DateTime? StartedUtc, bool IsComplete, bool IsRecording, string FileName);

/// <summary>Une journee de piges (date locale de la station) : seules les heures dont le fichier existe sont listees.</summary>
public sealed record AircheckDayDto(DateOnly LocalDate, IReadOnlyList<AircheckHourDto> Hours)
{
    public long TotalBytes => Hours.Sum(h => h.SizeBytes);
}

/// <summary>
/// Reglages et occupation du logger d'antenne : retention en jours, dossier des piges de la station, espace utilise / libre, fichiers gardes,
/// qualite d'enregistrement en kb/s (debit MP3 des prochains fichiers ; ajout compatible : un serveur qui ne l'envoie pas enregistre a 128 kb/s).
/// </summary>
public sealed record AircheckSettingsDto(int RetentionDays, string RootDirectory, long UsedBytes, long FreeBytes, int FilesKept, int BitrateKbps = AircheckConventions.DefaultBitrateKbps);

/// <summary>
/// Modification des reglages : retention (1 a 365 jours) et, facultativement, qualite (un des <see cref="AircheckConventions.BitrateChoices"/> ;
/// null = inchangee, ce qu'envoie un client anterieur). Persistees cote serveur, appliquees a la prochaine rotation (heure ronde) : la purge lit la
/// nouvelle retention, le fichier suivant prend le nouveau debit, celui en cours garde le sien.
/// </summary>
public sealed record AircheckSettingsUpdateDto(int RetentionDays, int? BitrateKbps = null);

/// <summary>Conventions des piges, partagees par le serveur (Content-Disposition, bornes, choix) et le client (fichiers telecharges, validation des champs).</summary>
public static class AircheckConventions
{
    public const int MinRetentionDays = 1;
    public const int MaxRetentionDays = 365;

    /// <summary>128 kb/s : 64 kb/s (ancien defaut) a ete juge mediocre a l'ecoute par la direction (2026-09-24).</summary>
    public const int DefaultBitrateKbps = 128;

    /// <summary>Debits MP3 proposes pour les piges, en kb/s : de la voix seule (64) au maximum du format (320) ; ~0,45 Mo par heure et par kb/s.</summary>
    public static readonly IReadOnlyList<int> BitrateChoices = new[] { 64, 96, 128, 160, 192, 256, 320 };

    /// <summary>« RADIO_2026-09-23_21h.mp3 » : station, date locale, heure, extension du codec.</summary>
    public static string FileName(string stationCode, DateOnly date, int hour, string extension = ".mp3")
        => $"{stationCode}_{date.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)}_{hour:00}h{(extension.StartsWith('.') ? extension : "." + extension)}";

    public static bool IsValidRetention(int days) => days is >= MinRetentionDays and <= MaxRetentionDays;

    /// <summary>Seuls les debits de la liste sont acceptes (pas de valeur libre : FFmpeg arrondirait en silence a un palier MPEG).</summary>
    public static bool IsValidBitrate(int kbps) => BitrateChoices.Contains(kbps);
}
