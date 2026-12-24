namespace Radio.Audio.Decoding;

/// <summary>
/// Element a charger dans un player. Tous les points sont exprimes par rapport au debut du fichier.
/// Le moteur ne connait ni la base ni la playlist : c'est Radio.Core qui construit cet objet.
/// </summary>
public sealed record PlayerItem(
    string Path,
    TimeSpan CueIn,
    TimeSpan? CueOut,
    TimeSpan? Segue,
    TimeSpan FadeOutDuration,
    float GainDb = 0f,
    long Tag = 0,
    /// <summary>Boucle (tapis) : quand le decodage atteint LoopOut, il repart de LoopIn ; l'element ne se termine plus tout seul.</summary>
    TimeSpan? LoopIn = null,
    TimeSpan? LoopOut = null)
{
    public bool HasLoop => LoopIn is { } li && LoopOut is { } lo && lo > li;
    public static PlayerItem Simple(string path) => new(path, TimeSpan.Zero, null, null, TimeSpan.FromSeconds(3));
}

/// <summary>
/// Decodeur ouvert sur un fichier, produisant du float interleave au format du moteur.
/// Vit exclusivement sur le thread decodeur : il peut allouer et faire des I/O.
/// </summary>
public interface IAudioDecoder : IDisposable
{
    AudioFormat Format { get; }

    /// <summary>Duree totale du fichier si connue.</summary>
    TimeSpan? TotalDuration { get; }

    /// <summary>Positionne le decodeur au temps demande.</summary>
    void Seek(TimeSpan position);

    /// <summary>Lit jusqu'a frames frames. Retourne le nombre de frames lus, 0 en fin de fichier.</summary>
    int Read(Span<float> interleaved, int frames);
}

public interface IAudioDecoderFactory
{
    /// <summary>Ouvre un fichier et renvoie un decodeur deja converti au format cible. Peut lever.</summary>
    IAudioDecoder Open(string path, AudioFormat target);

    bool Supports(string path);
}
