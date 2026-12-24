using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace Radio.Audio.Buffers;

/// <summary>
/// Ring buffer mono-producteur / mono-consommateur, sans verrou, sans allocation apres construction.
/// Le producteur (thread decodeur) ecrit, le consommateur (thread audio) lit.
/// Les index sont des compteurs monotones 64 bits : pas de modulo ambigu, pas d'ABA.
/// </summary>
public sealed class SpscRingBuffer<T> where T : unmanaged
{
    private readonly T[] _buffer;
    private readonly int _capacity;
    private readonly int _mask;

    // Faux partage evite : chaque index sur sa propre ligne de cache.
    private PaddedLong _head; // prochain index de lecture (consommateur)
    private PaddedLong _tail; // prochain index d'ecriture (producteur)

    public SpscRingBuffer(int capacityPowerOfTwo)
    {
        if (capacityPowerOfTwo <= 0 || (capacityPowerOfTwo & (capacityPowerOfTwo - 1)) != 0)
            throw new ArgumentException("La capacite doit etre une puissance de deux.", nameof(capacityPowerOfTwo));
        _capacity = capacityPowerOfTwo;
        _mask = capacityPowerOfTwo - 1;
        _buffer = new T[capacityPowerOfTwo];
    }

    public int Capacity => _capacity;

    /// <summary>Nombre d'elements disponibles en lecture (vue approximative mais sure pour chaque cote).</summary>
    public int Count => (int)(Volatile.Read(ref _tail.Value) - Volatile.Read(ref _head.Value));

    public int FreeSpace => _capacity - Count;

    /// <summary>Ecrit tout ou rien. Appele uniquement par le producteur.</summary>
    public bool TryWrite(ReadOnlySpan<T> source)
    {
        long tail = _tail.Value; // seul le producteur ecrit tail : lecture plain suffisante
        long head = Volatile.Read(ref _head.Value);
        if (_capacity - (int)(tail - head) < source.Length) return false;

        int start = (int)(tail & _mask);
        int firstPart = Math.Min(source.Length, _capacity - start);
        source[..firstPart].CopyTo(_buffer.AsSpan(start, firstPart));
        if (firstPart < source.Length)
            source[firstPart..].CopyTo(_buffer.AsSpan(0, source.Length - firstPart));

        Volatile.Write(ref _tail.Value, tail + source.Length);
        return true;
    }

    /// <summary>Ecrit un element. Appele uniquement par le producteur.</summary>
    public bool TryWrite(in T item)
    {
        long tail = _tail.Value;
        long head = Volatile.Read(ref _head.Value);
        if ((int)(tail - head) >= _capacity) return false;
        _buffer[(int)(tail & _mask)] = item;
        Volatile.Write(ref _tail.Value, tail + 1);
        return true;
    }

    /// <summary>Lit jusqu'a destination.Length elements. Retourne le nombre lu. Appele uniquement par le consommateur.</summary>
    public int Read(Span<T> destination)
    {
        long head = _head.Value;
        long tail = Volatile.Read(ref _tail.Value);
        int available = (int)(tail - head);
        int toRead = Math.Min(available, destination.Length);
        if (toRead == 0) return 0;

        int start = (int)(head & _mask);
        int firstPart = Math.Min(toRead, _capacity - start);
        _buffer.AsSpan(start, firstPart).CopyTo(destination);
        if (firstPart < toRead)
            _buffer.AsSpan(0, toRead - firstPart).CopyTo(destination[firstPart..]);

        Volatile.Write(ref _head.Value, head + toRead);
        return toRead;
    }

    /// <summary>Lit un element. Appele uniquement par le consommateur.</summary>
    public bool TryRead(out T item)
    {
        long head = _head.Value;
        long tail = Volatile.Read(ref _tail.Value);
        if (tail - head <= 0) { item = default; return false; }
        item = _buffer[(int)(head & _mask)];
        Volatile.Write(ref _head.Value, head + 1);
        return true;
    }

    /// <summary>
    /// Vide le buffer. A n'appeler que lorsque le consommateur est garanti inactif sur ce buffer
    /// (player arrete), sinon la lecture concurrente est indefinie.
    /// </summary>
    public void Reset()
    {
        Volatile.Write(ref _head.Value, 0);
        Volatile.Write(ref _tail.Value, 0);
    }

}

/// <summary>Long isole sur sa propre ligne de cache (hors de la classe generique : layout explicite interdit dans un type generique).</summary>
[StructLayout(LayoutKind.Explicit, Size = 128)]
internal struct PaddedLong
{
    [FieldOffset(64)] public long Value;
}
