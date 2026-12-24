using Radio.Audio.Buffers;

namespace Radio.Audio.Mixing;

/// <summary>
/// Prise de son sur la sortie d'un bus (apres master, DSP et avant mute) : le thread audio ecrit chaque bloc dans un
/// anneau SPSC pre-alloue, un consommateur non RT (encodeur, logger, PFL) le lit a son rythme. Si le consommateur
/// est en retard, le bloc est perdu et compte : jamais d'attente cote RT.
/// </summary>
public sealed class BusTap
{
    private readonly SpscRingBuffer<float> _ring;
    private long _dropped;
    private long _writtenFrames;

    internal BusTap(string name, AudioFormat format, int capacitySamples)
    {
        Name = name;
        Format = format;
        int pow2 = 1;
        while (pow2 < capacitySamples) pow2 <<= 1;
        _ring = new SpscRingBuffer<float>(pow2);
    }

    public string Name { get; }
    public AudioFormat Format { get; }
    public int CapacityFrames => _ring.Capacity / Format.Channels;
    public int AvailableFrames => _ring.Count / Format.Channels;
    public long DroppedBlocks => Volatile.Read(ref _dropped);
    public long WrittenFrames => Volatile.Read(ref _writtenFrames);

    /// <summary>Lit jusqu'a destination.Length echantillons entrelaces ; retourne le nombre lu (multiple du nombre de canaux).</summary>
    public int Read(Span<float> destination)
    {
        int max = destination.Length - destination.Length % Format.Channels;
        int avail = _ring.Count - _ring.Count % Format.Channels;
        int n = Math.Min(max, avail);
        return n == 0 ? 0 : _ring.Read(destination[..n]);
    }

    /// <summary>Thread audio uniquement.</summary>
    internal void Write(ReadOnlySpan<float> block, int frames)
    {
        if (_ring.TryWrite(block)) _writtenFrames += frames;
        else _dropped++;
    }
}
