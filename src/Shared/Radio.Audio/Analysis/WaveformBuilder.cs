namespace Radio.Audio.Analysis;

/// <summary>Forme d'onde compacte : un pic (0..255) par colonne, a resolution fixe en ms.</summary>
public sealed record Waveform(int DurationMs, int MsPerColumn, byte[] Peaks)
{
    public int Columns => Peaks.Length;

    /// <summary>Reduit a au plus <paramref name="maxColumns"/> colonnes (max des colonnes fusionnees).</summary>
    public Waveform Reduce(int maxColumns)
    {
        if (Peaks.Length <= maxColumns || maxColumns <= 0) return this;
        int factor = (int)Math.Ceiling(Peaks.Length / (double)maxColumns);
        var reduced = new byte[(Peaks.Length + factor - 1) / factor];
        for (int i = 0; i < reduced.Length; i++)
        {
            byte m = 0;
            for (int j = i * factor; j < Math.Min(Peaks.Length, (i + 1) * factor); j++) if (Peaks[j] > m) m = Peaks[j];
            reduced[i] = m;
        }
        return new Waveform(DurationMs, MsPerColumn * factor, reduced);
    }

    /// <summary>Pic normalise (0..1) a un instant donne.</summary>
    public float PeakAt(int ms)
    {
        if (Peaks.Length == 0) return 0;
        int i = Math.Clamp(ms / MsPerColumn, 0, Peaks.Length - 1);
        return Peaks[i] / 255f;
    }
}

/// <summary>
/// Construit la forme d'onde en flux pendant le scan : pic absolu toutes les <c>MsPerColumn</c> ms
/// (20 ms par defaut, soit 50 colonnes par seconde, 15 000 colonnes pour 5 minutes, 15 Ko en base).
/// Echelle : lineaire sur l'amplitude, avec un plancher a -60 dBFS pour que les passages doux restent visibles.
/// </summary>
public sealed class WaveformBuilder
{
    private readonly int _channels;
    private readonly int _framesPerColumn;
    private readonly List<byte> _peaks = new();
    private float _current;
    private int _fill;
    private long _frames;

    public WaveformBuilder(int sampleRate, int channels, int msPerColumn = 20)
    {
        _channels = channels;
        MsPerColumn = msPerColumn;
        _framesPerColumn = Math.Max(1, sampleRate * msPerColumn / 1000);
        SampleRate = sampleRate;
    }

    public int MsPerColumn { get; }
    public int SampleRate { get; }

    public void Process(ReadOnlySpan<float> interleaved, int frames)
    {
        int ch = _channels;
        for (int f = 0; f < frames; f++)
        {
            for (int c = 0; c < ch; c++)
            {
                float v = interleaved[f * ch + c];
                if (v < 0) v = -v;
                if (v > _current) _current = v;
            }
            if (++_fill == _framesPerColumn) Flush();
        }
        _frames += frames;
    }

    private void Flush()
    {
        _peaks.Add(Encode(_current));
        _current = 0;
        _fill = 0;
    }

    /// <summary>Amplitude lineaire -> 0..255. Courbe : racine carree (met en valeur les passages doux sans ecraser les forts).</summary>
    public static byte Encode(float peak)
    {
        if (peak <= 0) return 0;
        double v = Math.Sqrt(Math.Min(1.0, peak));
        return (byte)Math.Round(v * 255);
    }

    public static float Decode(byte b)
    {
        double v = b / 255.0;
        return (float)(v * v);
    }

    public Waveform Build()
    {
        if (_fill > 0) Flush();
        int durationMs = (int)Math.Round(_frames * 1000.0 / SampleRate);
        return new Waveform(durationMs, MsPerColumn, _peaks.ToArray());
    }
}
