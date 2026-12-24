using System.Globalization;
using Radio.Server.Data;

namespace Radio.Server.Core.Encoders;

/// <summary>
/// Reglages en base du traitement Stereo Tool integre d'une station (ADR-0041), ecrits ici pour la ligne de commande
/// (<c>stereotool enable / disable / bypass / level</c>), l'API et l'administration web (ADR-0044) : memes cles, memes bornes. Le serveur qui tient la
/// station les relit toutes les 2 s (<see cref="StereoToolService"/>).
/// </summary>
public static class StereoToolSettings
{
    public const int MinDelayMs = 100;
    public const int MaxDelayMs = 5000;
    public const int MaxLowLatency = 32768;
    /// <summary>Niveau des sorties « traité », brut de remplacement compris : une reduction seulement (Stereo Tool sort deja a son plafond), par pas de 0,5 dB.</summary>
    public const double MinOutputGainDb = -24;
    public const double MaxOutputGainDb = 0;

    /// <summary>
    /// Active le traitement integre ; les valeurs donnees (chemin du binaire, port de l'interface web, retard commun, -l) remplacent celles en
    /// base, bornees comme la ligne de commande l'a toujours fait. Cree les dossiers de la station (presets, licence).
    /// </summary>
    public static async Task EnableAsync(ServerSettingsStore settings, StereoToolStore store, string stationCode, string? command = null, int? webPort = null,
        int? delayMs = null, int? lowLatency = null, CancellationToken ct = default)
    {
        await settings.SetAsync(ServerSettingsStore.StereoToolEnabledKey(stationCode), "on", ct);
        if (!string.IsNullOrWhiteSpace(command)) await settings.SetAsync(ServerSettingsStore.StereoToolCommandKey(stationCode), command.Trim(), ct);
        if (webPort is { } port) await settings.SetIntAsync(ServerSettingsStore.StereoToolWebPortKey(stationCode), Math.Clamp(port, 0, 65535), ct);
        if (delayMs is { } delay) await settings.SetIntAsync(ServerSettingsStore.StereoToolDelayKey(stationCode), Math.Clamp(delay, MinDelayMs, MaxDelayMs), ct);
        if (lowLatency is { } l) await settings.SetIntAsync(ServerSettingsStore.StereoToolLowLatencyKey(stationCode), Math.Clamp(l, 0, MaxLowLatency), ct);
        store.EnsureDirectories();
    }

    /// <summary>Desactive le traitement integre (les sorties prennent le bus, au niveau regle) ; RADIO_STEREOTOOL_CMD l'active quand meme.</summary>
    public static Task DisableAsync(ServerSettingsStore settings, string stationCode, CancellationToken ct = default)
        => settings.SetAsync(ServerSettingsStore.StereoToolEnabledKey(stationCode), "off", ct);

    /// <summary>Bypass operateur persiste : vrai = son brut aligne a l'antenne, Stereo Tool continue de tourner.</summary>
    public static Task SetBypassAsync(ServerSettingsStore settings, string stationCode, bool bypass, CancellationToken ct = default)
        => settings.SetAsync(ServerSettingsStore.StereoToolBypassKey(stationCode), bypass ? "on" : "off", ct);

    /// <summary>Niveau borne (-24 a 0 dB) et arrondi au demi-decibel ; une valeur non finie vaut 0 (jamais -0, qui s'ecrirait « -0.0 »).</summary>
    public static double ClampOutputGainDb(double db)
    {
        if (!double.IsFinite(db)) return 0;
        double kept = Math.Round(Math.Clamp(db, MinOutputGainDb, MaxOutputGainDb) * 2, MidpointRounding.AwayFromZero) / 2;
        return kept == 0 ? 0 : kept;
    }

    /// <summary>Valeur en base (« -3.5 ») ; absente ou illisible = 0 dB.</summary>
    public static double ParseOutputGainDb(string? value)
        => double.TryParse(value, NumberStyles.Float, CultureInfo.InvariantCulture, out double db) ? ClampOutputGainDb(db) : 0;

    /// <summary>Niveau des sorties « traité » (reduction en dB) ; retourne la valeur gardee, bornee.</summary>
    public static async Task<double> SetOutputGainAsync(ServerSettingsStore settings, string stationCode, double db, CancellationToken ct = default)
    {
        double kept = ClampOutputGainDb(db);
        await settings.SetAsync(ServerSettingsStore.StereoToolOutputGainKey(stationCode), kept.ToString("0.0", CultureInfo.InvariantCulture), ct);
        return kept;
    }
}
