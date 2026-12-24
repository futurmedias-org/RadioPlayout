using System.Diagnostics;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>
/// Horloge des tests d'heures fixes : le temps reel (celui qui cadence le backend audio nul) decale d'un ecart reglable. On place
/// HH:00:00 a quelques secondes de maintenant, et on saute d'une heure a l'autre sans attendre (<see cref="Jump"/>).
/// </summary>
internal sealed class ShiftedClock : IClock
{
    private long _offsetTicks;
    public ShiftedClock(DateTime nowUtc) => _offsetTicks = (nowUtc - DateTime.UtcNow).Ticks;
    public DateTime UtcNow => DateTime.UtcNow + TimeSpan.FromTicks(Interlocked.Read(ref _offsetTicks));
    public void Jump(TimeSpan delta) => Interlocked.Add(ref _offsetTicks, delta.Ticks);
}

/// <summary>Les tests d'heures fixes mesurent des departs a 20 ms pres : ils ne tournent pas en parallele avec d'autres tests.</summary>
[CollectionDefinition(Name, DisableParallelization = true)]
public sealed class HardTimeCollection
{
    public const string Name = "Heures fixes (temps reel, sans parallelisme)";
}

/// <summary>Moteur reel sur backend audio nul (10 ms) et decodeur synthetique, horloge decalee : base commune des tests d'heures fixes.</summary>
public abstract class HardTimeFixture : IDisposable
{
    protected static readonly AudioFormat Fmt = new(48000, 2);
    protected readonly AudioEngine Audio;
    protected readonly Radio.Audio.Mixing.MixBus Bus;
    protected readonly Playlist Playlist = new();
    private readonly List<EntryEvent> _events = new();
    private readonly List<AutomationIncident> _incidents = new();

    protected HardTimeFixture()
    {
        Audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 2));
        Bus = Audio.CreateBus("test");
        Audio.OpenOutput(Bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose() => Audio.Dispose();

    protected AutomationEngine Engine(IClock clock, AutomationOptions? options = null, PlayoutMode mode = PlayoutMode.Auto)
    {
        var e = new AutomationEngine(Audio, Bus, Playlist, clock, options ?? new AutomationOptions(PlayerCount: 3, HardTimeFade: TimeSpan.FromMilliseconds(100), CheckFilesExist: false)) { Mode = mode };
        e.EntryEvent += ev => { lock (_events) _events.Add(ev); };
        e.Incident += i => { lock (_incidents) _incidents.Add(i); };
        return e;
    }

    /// <summary>Element synthetique : « seconds » s de signal, segue 150 ms avant la fin, fondu 100 ms.</summary>
    protected static PlaylistEntry Item(string title, double seconds, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null)
    {
        int frames = (int)(Fmt.SampleRate * seconds);
        int ms = (int)(seconds * 1000);
        return new PlaylistEntry
        {
            Title = title,
            Artist = "test",
            FilePath = $"const:0.5:{frames}",
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, Math.Max(0, ms - 150), null, null, 0),
            Timing = timing,
            FixedTimeUtc = fixedAt,
            FadeOutMs = 100,
        };
    }

    protected PlaylistEntry Add(string title, double seconds, EntryTiming timing = EntryTiming.Normal, DateTime? fixedAt = null)
        => Playlist.Append(Item(title, seconds, timing, fixedAt));

    protected PlaylistEntry Get(long id) => Playlist.Snapshot().First(e => e.Id == id);

    protected List<EntryEvent> Events() { lock (_events) return _events.ToList(); }

    protected List<AutomationIncident> Incidents() { lock (_incidents) return _incidents.ToList(); }

    protected DateTime? StartOf(long id) => Events().FirstOrDefault(e => e.Kind == EntryEventKind.Started && e.Entry.Id == id)?.Entry.StartedAtUtc;

    protected static async Task WaitUntil(Func<bool> cond, double seconds, string what)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed.TotalSeconds > seconds) throw new TimeoutException(what); await Task.Delay(10); }
    }

    /// <summary>Heure ronde de reference des scenarios (le 25/09 a 21:00 UTC).</summary>
    protected static readonly DateTime Hour = new(2026, 9, 25, 21, 0, 0, DateTimeKind.Utc);
}
