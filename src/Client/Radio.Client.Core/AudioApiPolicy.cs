using Radio.Audio;

namespace Radio.Client.Core;

/// <summary>
/// Pilotes audio du poste selon le systeme : sous Windows, WASAPI partage, WASAPI exclusif et ASIO ; sous macOS, Core Audio seulement.
/// La valeur ecrite dans les reglages (<see cref="AudioBusConfig.Api"/>, « WasapiShared » par defaut) se lit ici : sous macOS, toute valeur
/// (l'ancien defaut « WasapiShared » compris) ouvre Core Audio ; sous Windows, « CoreAudio » (reglages venus d'un Mac) ou une valeur inconnue
/// ouvre WASAPI partage.
/// </summary>
public static class AudioApiPolicy
{
    public static bool IsMacOS => OperatingSystem.IsMacOS();

    /// <summary>Pilote par defaut de ce systeme : Core Audio sous macOS, WASAPI partage ailleurs.</summary>
    public static AudioApi Default => DefaultFor(IsMacOS);

    public static AudioApi DefaultFor(bool macOS) => macOS ? AudioApi.CoreAudio : AudioApi.WasapiShared;

    /// <summary>Pilotes proposes dans les Parametres, dans l'ordre de la phrase d'aide.</summary>
    public static IReadOnlyList<AudioApi> Choices(bool macOS)
        => macOS ? new[] { AudioApi.CoreAudio } : new[] { AudioApi.WasapiShared, AudioApi.WasapiExclusive, AudioApi.Asio };

    /// <summary>Pilote reellement ouvert sur ce systeme pour une valeur des reglages.</summary>
    public static AudioApi Resolve(string? configValue) => Resolve(configValue, IsMacOS);

    public static AudioApi Resolve(string? configValue, bool macOS)
    {
        if (macOS) return AudioApi.CoreAudio; // pas d'ASIO ni de mode exclusif sous macOS
        return Enum.TryParse<AudioApi>(configValue, ignoreCase: true, out var api) && Enum.IsDefined(api) && api is not (AudioApi.Null or AudioApi.CoreAudio)
            ? api
            : AudioApi.WasapiShared;
    }
}
