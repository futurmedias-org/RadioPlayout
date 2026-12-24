using Radio.Audio.Decoding;

namespace Radio.Audio.Analysis;

public sealed record AudioAnalysisResult(
    int DurationMs,
    double IntegratedLufs,
    double LoudnessRangeLu,
    double TruePeakDbtp,
    double SamplePeakDbfs,
    double ReplayGainDb,
    CueDetection Cues,
    Waveform Waveform);

/// <summary>
/// Analyse complete d'un fichier (scan) : decode via <see cref="IAudioDecoderFactory"/>, alimente en un seul
/// passage le <see cref="LoudnessMeter"/> et le <see cref="CueDetector"/>. Hors temps reel.
/// </summary>
public sealed class AudioAnalyzer
{
    private const int ChunkFrames = 8192;
    private readonly IAudioDecoderFactory _decoders;
    private readonly AudioFormat _format;
    private readonly CueDetectorOptions _cueOptions;

    public AudioAnalyzer(IAudioDecoderFactory decoders, AudioFormat? format = null, CueDetectorOptions? cueOptions = null)
    {
        _decoders = decoders;
        _format = format ?? AudioFormat.Studio48;
        _cueOptions = cueOptions ?? new CueDetectorOptions();
    }

    public AudioAnalysisResult Analyze(string path, CancellationToken ct = default)
    {
        using var decoder = _decoders.Open(path, _format);
        decoder.Seek(TimeSpan.Zero);
        return Analyze(decoder, ct);
    }

    public AudioAnalysisResult Analyze(IAudioDecoder decoder, CancellationToken ct = default)
    {
        var meter = new LoudnessMeter(_format.SampleRate, _format.Channels);
        var cues = new CueDetector(_format.SampleRate, _format.Channels, _cueOptions);
        var wave = new WaveformBuilder(_format.SampleRate, _format.Channels);
        var buffer = new float[ChunkFrames * _format.Channels];
        int got;
        while ((got = decoder.Read(buffer, ChunkFrames)) > 0)
        {
            ct.ThrowIfCancellationRequested();
            var span = buffer.AsSpan(0, got * _format.Channels);
            meter.Process(span, got);
            cues.Process(span, got);
            wave.Process(span, got);
        }
        return Build(meter, cues, wave);
    }

    /// <summary>Analyse d'un signal deja decode (tests, voice tracking).</summary>
    public AudioAnalysisResult Analyze(ReadOnlySpan<float> interleaved)
    {
        var meter = new LoudnessMeter(_format.SampleRate, _format.Channels);
        var cues = new CueDetector(_format.SampleRate, _format.Channels, _cueOptions);
        var wave = new WaveformBuilder(_format.SampleRate, _format.Channels);
        int frames = interleaved.Length / _format.Channels;
        int pos = 0;
        while (pos < frames)
        {
            int n = Math.Min(ChunkFrames, frames - pos);
            var span = interleaved.Slice(pos * _format.Channels, n * _format.Channels);
            meter.Process(span, n);
            cues.Process(span, n);
            wave.Process(span, n);
            pos += n;
        }
        return Build(meter, cues, wave);
    }

    private AudioAnalysisResult Build(LoudnessMeter meter, CueDetector cues, WaveformBuilder wave)
        => new(
            (int)Math.Round(meter.Duration.TotalMilliseconds),
            Round(meter.IntegratedLufs),
            Round(meter.LoudnessRangeLu),
            Round(meter.TruePeakDbtp),
            Round(meter.SamplePeakDbfs),
            meter.ReplayGainDb,
            cues.Result(),
            wave.Build());

    private static double Round(double v) => double.IsFinite(v) ? Math.Round(v, 2) : v;
}
