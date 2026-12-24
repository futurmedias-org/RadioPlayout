using Radio.Audio;
using Radio.Audio.Recording;

namespace Radio.Client.Core.Settings;

/// <summary>Bus de sortie du poste.</summary>
public enum BusKind { Air = 0, Pfl = 1, Cartwall = 2, AirB = 3 }

/// <summary>Enumeration des peripheriques du poste (WASAPI, ASIO, entrees micro). Bouchonnable pour les tests.</summary>
public interface IAudioDeviceCatalog
{
    IReadOnlyList<AudioDeviceInfo> Outputs();
    IReadOnlyList<AudioInputDeviceInfo> Inputs();
}

public sealed record SettingsApplyResult(bool Ok, IReadOnlyList<string> Messages, bool RestartRequired)
{
    public static SettingsApplyResult Success(params string[] messages) => new(true, messages, false);
}

/// <summary>
/// Applique une configuration au poste en marche : reouverture des sorties (PFL, cartwall, antenne si elle n'est pas tenue),
/// traitement micro, raccourcis. Ce qui ne peut pas s'appliquer a chaud est signale (RestartRequired) sans casser l'antenne.
/// </summary>
public interface ISettingsApplier
{
    /// <summary>Vrai quand ce poste tient l'antenne en studio local : la sortie antenne ne se touche pas.</summary>
    bool IsAirHeld { get; }
    Task<SettingsApplyResult> ApplyAsync(ClientConfig previous, ClientConfig next, CancellationToken ct = default);
    /// <summary>Joue un bip court sur le bus avec les reglages donnes ; retourne null si tout va bien, sinon le message d'erreur.</summary>
    Task<string?> TestBusAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default);
}
