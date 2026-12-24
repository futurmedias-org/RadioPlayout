namespace Radio.Audio.Backends;

/// <summary>
/// Abstraction du pilote de sortie. Implementation V1 : NAudio (WASAPI / ASIO) et Null (horloge logicielle).
/// Un backend BASS pourra etre ajoute sans toucher au moteur ni au metier.
/// </summary>
public interface IAudioBackend
{
    string Name { get; }

    IReadOnlyList<AudioDeviceInfo> EnumerateOutputDevices();

    /// <summary>
    /// Ouvre une sortie. Le callback sera appele depuis le thread du pilote :
    /// il doit respecter le contrat temps reel (voir ARCHITECTURE.md).
    /// </summary>
    IAudioOutput OpenOutput(AudioOutputSettings settings, IAudioRenderCallback callback);
}

/// <summary>Une sortie physique ou logicielle ouverte.</summary>
public interface IAudioOutput : IDisposable
{
    /// <summary>Format reellement negocie avec le pilote (peut differer de la demande).</summary>
    AudioFormat Format { get; }

    /// <summary>Taille du tampon pilote en frames : borne de la latence de sortie.</summary>
    int BufferFrames { get; }

    /// <summary>API reellement utilisee (repli exclusif -> partage possible).</summary>
    AudioApi EffectiveApi { get; }

    string DeviceName { get; }

    void Start();
    void Stop();
}

/// <summary>Contrat de rendu. Une seule methode, appelee sur le thread audio.</summary>
public interface IAudioRenderCallback
{
    /// <summary>
    /// Remplit <paramref name="interleaved"/> (frames * channels echantillons) avec de l'audio.
    /// Doit TOUJOURS remplir la totalite du tampon (silence si rien a jouer).
    /// Interdit : allocation, lock, I/O, exception sortante.
    /// </summary>
    void Render(Span<float> interleaved, int frames);
}

/// <summary>Diagnostics optionnels exposes par certaines sorties (taille reelle des blocs pilote...).</summary>
public interface IAudioOutputDiagnostics
{
    int ObservedCallbackFrames { get; }
}
