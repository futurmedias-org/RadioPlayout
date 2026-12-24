namespace Radio.Audio.Recording;

/// <summary>
/// Abstraction du pilote d'entree (micro, carte son, ligne). Symetrique de <see cref="Backends.IAudioBackend"/> :
/// NAudio (WASAPI capture) cote client Windows, Null (horloge logicielle + generateur) pour les tests et les
/// machines sans micro. Aucune dependance plateforme ici.
/// </summary>
public interface IAudioInputBackend
{
    string Name { get; }

    IReadOnlyList<AudioInputDeviceInfo> EnumerateInputDevices();

    /// <summary>
    /// Ouvre une entree. Un peripherique absent ou un format refuse levent ici, jamais dans le callback.
    /// Le callback sera appele depuis le thread de capture du pilote avec des blocs float32 entrelaces
    /// deja convertis au format demande (frequence et nombre de canaux).
    /// </summary>
    IAudioInput OpenInput(AudioInputSettings settings, IAudioCaptureCallback callback);
}

/// <summary>Une entree physique ou logicielle ouverte.</summary>
public interface IAudioInput : IDisposable
{
    /// <summary>Format livre au callback (celui demande : le pilote convertit si le peripherique differe).</summary>
    AudioFormat Format { get; }

    /// <summary>Taille nominale des blocs de capture en frames : borne de la latence d'entree.</summary>
    int BufferFrames { get; }

    string DeviceName { get; }

    bool IsRunning { get; }

    void Start();
    void Stop();
}

/// <summary>
/// Contrat de capture (mode push). Appele sur le thread de capture du pilote : pas d'E/S, pas d'attente,
/// temps borne. Une exception sortante est avalee par le pilote (compteur) pour ne pas tuer le flux.
/// </summary>
public interface IAudioCaptureCallback
{
    /// <summary>Recoit <paramref name="frames"/> frames entrelacees (frames * canaux echantillons).</summary>
    void Capture(ReadOnlySpan<float> interleaved, int frames);
}

/// <summary>Peripherique d'entree. Channels / SampleRate : format natif (mixage partage), a titre indicatif.</summary>
public sealed record AudioInputDeviceInfo(string Id, string Name, AudioApi Api, bool IsDefault, int Channels, int SampleRate);

/// <summary>
/// Parametres d'ouverture d'une entree. Format = ce que le callback doit recevoir.
/// <para>
/// Canaux choisis sur un peripherique multicanal (carte Dante, matrice virtuelle, VBAN) : <paramref name="ChannelCount"/> = 0 (defaut) laisse
/// le pilote convertir tous les canaux du peripherique vers <see cref="Format"/> ; 1 = le canal <paramref name="ChannelOffset"/> + 1 seul, en
/// mono, recopie sur chaque canal livre ; 2 = la paire <paramref name="ChannelOffset"/> + 1 et + 2, en stereo. Une selection au-dela du
/// peripherique est refusee a l'ouverture, jamais dans le callback.
/// </para>
/// </summary>
public sealed record AudioInputSettings(
    AudioApi Api,
    string? DeviceId,
    AudioFormat Format,
    int LatencyMs,
    int ChannelOffset = 0,
    int ChannelCount = 0)
{
    public static AudioInputSettings Default => new(AudioApi.WasapiShared, null, AudioFormat.Studio48, 20);
    public static AudioInputSettings Null(AudioFormat format, int latencyMs = 20) => new(AudioApi.Null, null, format, latencyMs);

    /// <summary>Un canal ou une paire est choisi (sinon : conversion de tous les canaux par le pilote).</summary>
    public bool SelectsChannels => ChannelCount is 1 or 2;

    /// <summary>Dernier canal du peripherique lu (1 = premier) quand des canaux sont choisis ; 0 sinon.</summary>
    public int LastChannel => SelectsChannels ? Math.Max(0, ChannelOffset) + ChannelCount : 0;
}

/// <summary>
/// Extraction des canaux choisis d'un bloc d'entree multicanal, sans allocation (thread de capture du pilote) : un canal seul est recopie sur
/// chaque canal livre (mono duplique a gauche et a droite), une paire part en stereo (moyennee si un seul canal est livre).
/// </summary>
public static class InputChannelMap
{
    /// <summary>
    /// Copie <paramref name="frames"/> frames : <paramref name="count"/> canaux (1 ou 2) a partir de <paramref name="offset"/> dans un bloc de
    /// <paramref name="deviceChannels"/> canaux, vers <paramref name="output"/> de <paramref name="outputChannels"/> canaux.
    /// </summary>
    public static void Extract(ReadOnlySpan<float> device, int deviceChannels, Span<float> output, int outputChannels, int frames, int offset, int count)
    {
        for (int f = 0; f < frames; f++)
        {
            int src = f * deviceChannels + offset;
            int dst = f * outputChannels;
            if (count <= 1)
            {
                float v = device[src];
                for (int c = 0; c < outputChannels; c++) output[dst + c] = v;
                continue;
            }
            float l = device[src], r = device[src + 1];
            if (outputChannels == 1) { output[dst] = 0.5f * (l + r); continue; }
            output[dst] = l;
            output[dst + 1] = r;
            for (int c = 2; c < outputChannels; c++) output[dst + c] = 0f;
        }
    }

    /// <summary>Ecriture d'une selection comme sur une console : « Canal 2 », « 3-4 », « tous les canaux ».</summary>
    public static string Label(int offset, int count) => count switch
    {
        1 => $"Canal {offset + 1}",
        2 => $"{offset + 1}-{offset + 2}",
        _ => "tous les canaux",
    };

    /// <summary>La selection dans une phrase : « le canal 2 », « les canaux 3-4 », « tous les canaux ».</summary>
    public static string Phrase(int offset, int count) => count switch
    {
        1 => $"le canal {offset + 1}",
        2 => $"les canaux {offset + 1}-{offset + 2}",
        _ => "tous les canaux",
    };
}
