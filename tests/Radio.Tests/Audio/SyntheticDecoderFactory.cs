using System.Globalization;
using Radio.Audio;
using Radio.Audio.Decoding;

namespace Radio.Tests.Audio;

/// <summary>
/// Decodeur en memoire pour les tests : le "chemin" decrit le signal.
///   const:0.5:2000   -> 2000 frames a 0.5 sur tous les canaux
///   ramp:2000        -> valeur = index de frame / 1000000 (pour verifier la position)
///   silence:2000
///   slow:700:2000    -> l'ouverture bloque 700 ms (fichier lent : partage reseau), puis 2000 frames a 0.5
///   bad              -> leve a l'ouverture (fichier corrompu)
///   badread:100      -> leve apres 100 frames (corruption en cours de lecture)
/// </summary>
internal sealed class SyntheticDecoderFactory : IAudioDecoderFactory
{
    public bool Supports(string path) => true;

    public IAudioDecoder Open(string path, AudioFormat target)
    {
        var parts = path.Split(':');
        return parts[0] switch
        {
            "const" => new Synthetic(target, long.Parse(parts[2], CultureInfo.InvariantCulture), float.Parse(parts[1], CultureInfo.InvariantCulture), Kind.Const),
            "ramp" => new Synthetic(target, long.Parse(parts[1], CultureInfo.InvariantCulture), 0f, Kind.Ramp),
            "silence" => new Synthetic(target, long.Parse(parts[1], CultureInfo.InvariantCulture), 0f, Kind.Const),
            "slow" => Slow(int.Parse(parts[1], CultureInfo.InvariantCulture), target, long.Parse(parts[2], CultureInfo.InvariantCulture)),
            "badread" => new Synthetic(target, long.Parse(parts[1], CultureInfo.InvariantCulture), 1f, Kind.FailAfter),
            "bad" => throw new InvalidDataException("fichier corrompu (test)"),
            _ => throw new FileNotFoundException(path),
        };
    }

    private static Synthetic Slow(int delayMs, AudioFormat target, long frames)
    {
        Thread.Sleep(delayMs);
        return new Synthetic(target, frames, 0.5f, Kind.Const);
    }

    private enum Kind { Const, Ramp, FailAfter }

    private sealed class Synthetic : IAudioDecoder
    {
        private readonly long _total;
        private readonly float _value;
        private readonly Kind _kind;
        private long _pos;

        public Synthetic(AudioFormat f, long total, float value, Kind kind) { Format = f; _total = total; _value = value; _kind = kind; }
        public AudioFormat Format { get; }
        public TimeSpan? TotalDuration => Format.DurationFromFrames(_total);
        public void Seek(TimeSpan position) => _pos = Format.FramesFromDuration(position);

        public int Read(Span<float> interleaved, int frames)
        {
            long remaining = _total - _pos;
            if (remaining <= 0) return 0;
            if (_kind == Kind.FailAfter && _pos >= _total / 2) throw new InvalidDataException("corruption en cours de lecture (test)");
            int n = (int)Math.Min(frames, remaining);
            for (int i = 0; i < n; i++)
            {
                float v = _kind == Kind.Ramp ? (_pos + i) / 1_000_000f : _value;
                for (int c = 0; c < Format.Channels; c++) interleaved[i * Format.Channels + c] = v;
            }
            _pos += n;
            return n;
        }

        public void Dispose() { }
    }
}
