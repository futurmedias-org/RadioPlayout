namespace Radio.Server.Encoders.Processing;

/// <summary>
/// Historique circulaire de trames PCM entrelacees indexe par numero de trame absolu (0, 1, 2… depuis le debut) : on y ecrit en sequence,
/// on y relit n'importe quelle plage encore presente. Un seul thread l'utilise (le thread du routeur) : aucun verrou. Taille en puissance
/// de deux, sans allocation apres construction.
/// </summary>
internal sealed class FrameHistory
{
    private readonly float[] _buffer;
    private readonly int _channels;
    private readonly long _frameMask;

    public FrameHistory(int channels, int capacityFrames)
    {
        int pow2 = 1;
        while (pow2 < capacityFrames) pow2 <<= 1;
        _channels = channels;
        CapacityFrames = pow2;
        _frameMask = pow2 - 1;
        _buffer = new float[pow2 * channels];
    }

    public int CapacityFrames { get; }

    /// <summary>Nombre de trames ecrites depuis le debut (= index absolu de la prochaine trame).</summary>
    public long Written { get; private set; }

    /// <summary>Premiere trame encore disponible.</summary>
    public long Oldest => Math.Max(0, Written - CapacityFrames);

    /// <summary>Repart de zero (nouvel espace d'index : nouvelle instance de Stereo Tool).</summary>
    public void Reset() => Written = 0;

    public void Append(ReadOnlySpan<float> interleaved)
    {
        int frames = interleaved.Length / _channels;
        int offset = 0;
        while (frames > 0)
        {
            int start = (int)(Written & _frameMask);
            int chunk = Math.Min(frames, CapacityFrames - start);
            interleaved.Slice(offset, chunk * _channels).CopyTo(_buffer.AsSpan(start * _channels, chunk * _channels));
            offset += chunk * _channels;
            frames -= chunk;
            Written += chunk;
        }
    }

    /// <summary>Vrai si toute la plage [first, first + frames) est encore presente.</summary>
    public bool Contains(long first, int frames) => first >= Oldest && first + frames <= Written;

    /// <summary>Copie la plage demandee ; les trames absentes (avant le debut, deja ecrasees ou pas encore ecrites) sont mises a zero.</summary>
    public void Read(long first, Span<float> destination)
    {
        int frames = destination.Length / _channels;
        int done = 0;
        while (done < frames)
        {
            long index = first + done;
            if (index < Oldest || index >= Written)
            {
                destination.Slice(done * _channels, _channels).Clear();
                done++;
                continue;
            }
            int start = (int)(index & _frameMask);
            int chunk = (int)Math.Min(Math.Min(frames - done, CapacityFrames - start), Written - index);
            _buffer.AsSpan(start * _channels, chunk * _channels).CopyTo(destination.Slice(done * _channels, chunk * _channels));
            done += chunk;
        }
    }
}
