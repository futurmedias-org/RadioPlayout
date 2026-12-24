namespace Radio.Audio;

/// <summary>Format interne du moteur : float 32 bits interleave, N canaux, frequence fixe par moteur.</summary>
public readonly record struct AudioFormat(int SampleRate, int Channels)
{
    public static readonly AudioFormat Cd = new(44100, 2);
    public static readonly AudioFormat Studio48 = new(48000, 2);

    public long FramesFromDuration(TimeSpan duration) => (long)Math.Round(duration.TotalSeconds * SampleRate);
    public TimeSpan DurationFromFrames(long frames) => TimeSpan.FromSeconds(frames / (double)SampleRate);
    public int SamplesFromFrames(int frames) => frames * Channels;
}

public enum AudioApi
{
    /// <summary>Sortie logicielle cadencee par horloge : machine sans carte son, tests, encodeur seul.</summary>
    Null = 0,
    WasapiShared = 1,
    WasapiExclusive = 2,
    Asio = 3,
    /// <summary>Core Audio (macOS), toujours en partage.</summary>
    CoreAudio = 4,
}

/// <summary>Peripherique de sortie. Channels : canaux du peripherique (mixage partage), 0 = inconnu (pilote ASIO non ouvert).</summary>
public sealed record AudioDeviceInfo(string Id, string Name, AudioApi Api, bool IsDefault, int Channels = 0);

/// <summary>
/// Parametres d'ouverture d'une sortie physique. ChannelOffset : premier canal (0 = canaux 1-2) ou le moteur depose sa stereo sur un
/// peripherique multicanal (matrice virtuelle, carte Dante, VBAN) ; les autres canaux restent muets.
/// </summary>
public sealed record AudioOutputSettings(
    AudioApi Api,
    string? DeviceId,
    AudioFormat Format,
    int LatencyMs,
    int ChannelOffset = 0)
{
    public static AudioOutputSettings Default => new(AudioApi.WasapiShared, null, AudioFormat.Studio48, 20);
}
