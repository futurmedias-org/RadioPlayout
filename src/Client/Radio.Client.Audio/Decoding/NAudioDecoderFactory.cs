using NAudio.Wave;
using NAudio.Wave.SampleProviders;

using Radio.Audio;
using Radio.Audio.Decoding;

namespace Radio.Client.Audio.Decoding;

/// <summary>
/// Decodeur base sur NAudio : WAV/AIFF natifs, MP3 (ACM ou Media Foundation), AAC/M4A/WMA via Media Foundation.
/// FLAC / OGG / Opus arrivent au jalon 2 (voir README, section formats).
/// </summary>
public sealed class NAudioDecoderFactory : IAudioDecoderFactory
{
    private static readonly HashSet<string> Extensions = new(StringComparer.OrdinalIgnoreCase)
    {
        ".wav", ".aiff", ".aif", ".mp3", ".mp2", ".m4a", ".aac", ".mp4", ".wma",
    };

    public bool Supports(string path) => Extensions.Contains(System.IO.Path.GetExtension(path));

    public IAudioDecoder Open(string path, AudioFormat target)
    {
        if (!File.Exists(path)) throw new FileNotFoundException("Fichier audio introuvable.", path);
        var reader = new AudioFileReader(path);
        return new NAudioDecoder(reader, target);
    }

    private sealed class NAudioDecoder : IAudioDecoder
    {
        private readonly AudioFileReader _reader;
        private readonly ISampleProvider _provider;
        private float[] _scratch = new float[8192];

        public NAudioDecoder(AudioFileReader reader, AudioFormat target)
        {
            _reader = reader;
            ISampleProvider p = reader;
            if (p.WaveFormat.Channels == 1 && target.Channels == 2)
                p = new MonoToStereoSampleProvider(p);
            else if (p.WaveFormat.Channels == 2 && target.Channels == 1)
                p = new StereoToMonoSampleProvider(p);
            else if (p.WaveFormat.Channels != target.Channels)
                throw new NotSupportedException($"Nombre de canaux non supporte : {p.WaveFormat.Channels} -> {target.Channels}");

            if (p.WaveFormat.SampleRate != target.SampleRate)
                p = new WdlResamplingSampleProvider(p, target.SampleRate);

            _provider = p;
            Format = target;
        }

        public AudioFormat Format { get; }

        public TimeSpan? TotalDuration => _reader.TotalTime;

        public void Seek(TimeSpan position)
        {
            if (position < TimeSpan.Zero) position = TimeSpan.Zero;
            _reader.CurrentTime = position;
        }

        public int Read(Span<float> interleaved, int frames)
        {
            int samples = frames * Format.Channels;
            if (_scratch.Length < samples) _scratch = new float[samples];
            int total = 0;
            // Certains providers renvoient moins que demande sans etre en fin de flux : on boucle.
            while (total < samples)
            {
                int read = _provider.Read(_scratch, total, samples - total);
                if (read <= 0) break;
                total += read;
            }
            _scratch.AsSpan(0, total).CopyTo(interleaved);
            return total / Format.Channels;
        }

        public void Dispose() => _reader.Dispose();
    }
}
