using System.Globalization;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Secours;
using Radio.Server.Encoders;

namespace Radio.Server.Tests.Secours;

/// <summary>Faux encodeur : ce que le secours lui demande.</summary>
internal sealed class FakeOutput : ISecoursOutput
{
    public FakeOutput(EncoderProfileDto profile) => Profile = profile;
    public EncoderProfileDto Profile { get; }
    public EncoderStatusDto Status => new(Profile.Name, Started ? EncoderState.Streaming : EncoderState.Stopped, Profile.Mount, "faux", null, 0, 0, 0, null, Titles.LastOrDefault(), null);
    public bool Started { get; private set; }
    public bool Disposed { get; private set; }
    public IPcmSource? Source { get; private set; }
    public List<string> Titles { get; } = new();
    public void Start() => Started = true;
    public void Attach(IPcmSource? source) => Source = source;
    public void SetMetadata(string song) { lock (Titles) Titles.Add(song); }
    public ValueTask DisposeAsync() { Disposed = true; return ValueTask.CompletedTask; }
}

/// <summary>Faux moteur : ce qu'on lui a donne a jouer, et de quoi lever un depart de ligne.</summary>
internal sealed class FakePlayout : ISecoursPlayout
{
    public event Action<PlaylistEntry, TimeSpan>? LineStarted;
    public IPcmSource Pcm { get; } = new TonePcmSource(new AudioFormat(48000, 2));
    public PlaylistEntry? Current { get; private set; }
    public TimeSpan Position { get; private set; }
    public SecoursLive? StartedWith { get; private set; }
    public SecoursPlan? StartedPlan { get; private set; }
    public List<IReadOnlyList<SecoursLogHour>> Added { get; } = new();
    public TimeSpan? Faded { get; private set; }
    public bool Disposed { get; private set; }
    public void Start(SecoursLive live, SecoursPlan? plan) { StartedWith = live; StartedPlan = plan; }
    public void AddHours(IReadOnlyList<SecoursLogHour> hours) => Added.Add(hours);
    public void FadeOut(TimeSpan fade) => Faded = fade;
    public ValueTask DisposeAsync() { Disposed = true; return ValueTask.CompletedTask; }
    public void RaiseLine(PlaylistEntry entry, TimeSpan position) { Current = entry; Position = position; LineStarted?.Invoke(entry, position); }
}

internal sealed class FakeRelay : IStreamRelay
{
    public FakeRelay(EncoderProfileDto target, string url) { Target = target; Url = url; }
    public EncoderProfileDto Target { get; }
    public string Url { get; }
    public EncoderStatusDto Status => new(Target.Name, EncoderState.Streaming, Target.Mount, "faux", null, 0, 0, 0, null, Titles.LastOrDefault(), null);
    public bool Started { get; private set; }
    public bool Disposed { get; private set; }
    public List<string> Titles { get; } = new();
    public void Start() => Started = true;
    public void SetMetadata(string song) { lock (Titles) Titles.Add(song); }
    public ValueTask DisposeAsync() { Disposed = true; return ValueTask.CompletedTask; }
}

internal sealed class FakeFactory : ISecoursFactory
{
    public List<FakeOutput> Outputs { get; } = new();
    public List<FakePlayout> Playouts { get; } = new();
    public List<FakeRelay> Relays { get; } = new();
    public ISecoursOutput CreateOutput(SecoursStationInfo station, EncoderProfileDto secoursProfile) { var o = new FakeOutput(secoursProfile); lock (Outputs) Outputs.Add(o); return o; }
    public ISecoursPlayout CreatePlayout(SecoursStationInfo station) { var p = new FakePlayout(); lock (Playouts) Playouts.Add(p); return p; }
    public IStreamRelay CreateRelay(SecoursStationInfo station, EncoderProfileDto target, string inputUrl) { var r = new FakeRelay(target, inputUrl); lock (Relays) Relays.Add(r); return r; }
}

/// <summary>Faux statut d'Icecast : le test dit ce que voit le sondage.</summary>
internal sealed class FakeMonitor : ISourceMonitor
{
    private volatile IcecastStatusSample _sample = IcecastStatusSample.Unreachable(DateTime.UtcNow);
    public void Set(IcecastStatusSample sample) => _sample = sample;
    public void SourceOn(params string[] mounts) => Set(IcecastStatusSample.With(DateTime.UtcNow, mounts));
    public IcecastStatusSample Latest(string host, int port) => _sample;
}

/// <summary>« const:frames » : signal constant, positionnable (Seek), sans fichier ; la derniere position demandee est gardee.</summary>
internal sealed class ConstDecoderFactory : IAudioDecoderFactory
{
    public bool Supports(string path) => true;
    public IAudioDecoder Open(string path, AudioFormat target) => new Const(target, long.Parse(path.Split(':')[1], CultureInfo.InvariantCulture));

    private sealed class Const : IAudioDecoder
    {
        private readonly long _total;
        private long _pos;
        public Const(AudioFormat f, long total) { Format = f; _total = total; }
        public AudioFormat Format { get; }
        public TimeSpan? TotalDuration => Format.DurationFromFrames(_total);
        public void Seek(TimeSpan position) => _pos = Format.FramesFromDuration(position);
        public int Read(Span<float> interleaved, int frames)
        {
            int n = (int)Math.Min(frames, Math.Max(0, _total - _pos));
            interleaved[..(n * Format.Channels)].Fill(0.3f);
            _pos += n;
            return n;
        }
        public void Dispose() { }
    }
}

internal static class SecoursTestData
{
    public static readonly SecoursStationInfo Info = new(7, "RADIO", "Ma radio", TimeZoneInfo.Utc);

    public static EncoderProfileDto Local(long id = 1, string mount = "/radio", StreamCodec codec = StreamCodec.Mp3, int bitrate = 128, int rate = 48000, int channels = 2, bool enabled = true, string host = "icecast-local", EncoderSignalSource signal = EncoderSignalSource.Processed)
        => new(id, 7, "web", enabled, StreamServerKind.Icecast2, host, 8000, mount, "source", "motdepasse", codec, bitrate, rate, channels, "Ma radio", null, null, null, true, MetadataMode.Delayed, 8, null, null, null, signal);

    public static EncoderProfileDto External(long id = 2, string name = "externe", string mount = "/flux", StreamCodec codec = StreamCodec.Mp3, int bitrate = 128, int rate = 48000, int channels = 2, MetadataMode metadata = MetadataMode.Immediate, string? ffmpegArgs = null)
        => new(id, 7, name, true, StreamServerKind.Icecast2, "flux.example.org", 8000, mount, "source", "autre", codec, bitrate, rate, channels, "Ma radio", null, null, null, true, metadata, 0, null, ffmpegArgs, null, EncoderSignalSource.Processed);

    public static PlaylistEntry OnAir(DateTime nowUtc, string title = "A", int ms = 200_000, double positionSeconds = 30) => new()
    {
        Id = 10,
        Title = title,
        Artist = "Artiste",
        FilePath = $"const:{ms * 48}",
        DurationMs = ms,
        Cues = new CuePointsDto(0, ms, null, null, ms - 500, null, 300, 0),
        FadeOutMs = 300,
        Status = EntryStatus.Playing,
        StartedAtUtc = nowUtc.AddSeconds(-positionSeconds),
        AirAnchorUtc = nowUtc.AddSeconds(-positionSeconds),
    };

    public static PlaylistEntry Next(string title = "B", long id = 11, int ms = 200_000) => new()
    {
        Id = id,
        Title = title,
        Artist = "Artiste",
        FilePath = $"const:{ms * 48}",
        DurationMs = ms,
        Cues = new CuePointsDto(0, ms, null, null, ms - 500, null, 300, 0),
        FadeOutMs = 300,
    };

    public static SecoursLive Live(DateTime nowUtc, IEnumerable<PlaylistEntry>? lines = null, IEnumerable<EncoderProfileDto>? profiles = null, IReadOnlyDictionary<long, string>? relays = null,
        LockHolderKind lockKind = LockHolderKind.None, DateTime? lockUntil = null)
        => new((lines ?? new[] { OnAir(nowUtc), Next() }).ToList(), (profiles ?? new[] { Local() }).ToList(), relays ?? new Dictionary<long, string>(), lockKind, lockKind == LockHolderKind.Client ? "Studio A" : null, lockUntil, nowUtc);

    public static SecoursPlan Plan(DateTime nowUtc, params SecoursLogHour[] hours) => new(new NowPlayingOptions(), hours, nowUtc);
}
