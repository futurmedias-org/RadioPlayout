using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using System.Reflection;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Automation;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Rejeu deterministe de l'antenne : le vrai moteur d'automation, les vrais players et le vrai bus, sur une horloge manuelle calee
/// sur l'audio rendu. Aucun thread de cadence : a chaque pas (20 ms par defaut, la periode du moteur), l'horloge avance d'un bloc,
/// le moteur fait un tour, le bus rend le bloc et ses evenements sont republies. Une heure d'antenne se rejoue en quelques secondes.
/// Fichiers synthetiques « sim:&lt;ms&gt; » (ou « sim:&lt;ms&gt;/&lt;nom&gt; » quand la base veut des chemins distincts) : un signal constant de la duree donnee.
/// </summary>
internal sealed class AirSimulation : IDisposable
{
    private readonly AudioEngine _audio;
    private readonly MixBus _bus;
    private readonly float[] _block;
    private readonly int _blockFrames;
    private readonly DateTime _t0;
    private long _frames;
    private readonly List<EntryEvent> _events = new();
    private readonly List<AutomationIncident> _incidents = new();

    /// <param name="playlist">La playlist a jouer (celle d'un <c>PlaylistStore</c> par exemple) ; une playlist vide sinon.</param>
    public AirSimulation(DateTime startUtc, int stepMs = 20, int sampleRate = 8000, int players = 3, Playlist? playlist = null)
    {
        Format = new AudioFormat(sampleRate, 1);
        Playlist = playlist ?? new Playlist();
        _t0 = startUtc;
        Clock = new ManualClock(startUtc);
        _audio = new AudioEngine(Format, new NullAudioBackend(), new SimDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 60, ManualEventPump: true));
        _bus = _audio.CreateBus("sim");
        _blockFrames = sampleRate * stepMs / 1000;
        _block = new float[_blockFrames];
        Engine = new AutomationEngine(_audio, _bus, Playlist, Clock,
            new AutomationOptions(PlayerCount: players, CheckFilesExist: false, TimeZone: SchedulingTestData.Paris))
        { Mode = PlayoutMode.Auto };
        Engine.EntryEvent += e => _events.Add(e);
        Engine.Incident += i => _incidents.Add(i);
        Engine.StartStepped();
    }

    public AudioFormat Format { get; }
    public ManualClock Clock { get; }
    public Playlist Playlist { get; }
    public AutomationEngine Engine { get; }
    public DateTime Now => Clock.UtcNow;
    public IReadOnlyList<EntryEvent> Events => _events;
    public IReadOnlyList<AutomationIncident> Incidents => _incidents;

    /// <summary>Appele avant chaque tour du moteur, horloge deja a l'instant du pas.</summary>
    public Action<AirSimulation>? BeforeStep { get; set; }

    private readonly List<DateTime> _silent = new();
    private bool _heard;

    /// <summary>
    /// Debut (instant du pas) de chaque bloc rendu entierement muet apres le premier son : un trou a l'antenne. Les fichiers synthetiques sont un signal
    /// constant non nul, un bloc muet veut donc dire qu'aucun player ne jouait.
    /// </summary>
    public IReadOnlyList<DateTime> SilentBlocks => _silent;

    /// <summary>Fait tourner l'antenne jusqu'a l'instant donne (exclu).</summary>
    public void RunUntil(DateTime utc)
    {
        while (true)
        {
            var now = _t0 + TimeSpan.FromTicks(_frames * TimeSpan.TicksPerSecond / Format.SampleRate);
            if (now >= utc) return;
            Clock.Set(now);
            BeforeStep?.Invoke(this);
            Engine.Step();
            WaitFiller();
            WaitDecoders();
            _bus.Render(_block, _blockFrames);
            if (Array.Exists(_block, s => s != 0f)) _heard = true;
            else if (_heard) _silent.Add(now);
            _frames += _blockFrames;
            _audio.PumpEvents();
        }
    }

    /// <summary>
    /// Le decodeur de chaque player tourne sur son thread : avant de rendre un bloc, on attend qu'un chargement soit pret et que
    /// chaque player qui joue (ou peut partir sur un segue) ait de quoi remplir le bloc. Le rendu ne voit jamais de sous-alimentation.
    /// </summary>
    private void WaitDecoders()
    {
        foreach (var p in _audio.Players)
        {
            var sw = Stopwatch.StartNew();
            while (!Fed(p))
            {
                if (sw.Elapsed > TimeSpan.FromSeconds(10)) throw new TimeoutException($"player {p.Id} : decodeur bloque ({p.State})");
                Thread.Sleep(0);
            }
        }
    }

    private static readonly FieldInfo FillerRequest = typeof(AutomationEngine).GetField("_fillerRequest", BindingFlags.NonPublic | BindingFlags.Instance)
        ?? throw new MissingFieldException(nameof(AutomationEngine), "_fillerRequest");
    private static readonly FieldInfo Commands = typeof(AutomationEngine).GetField("_commands", BindingFlags.NonPublic | BindingFlags.Instance)
        ?? throw new MissingFieldException(nameof(AutomationEngine), "_commands");

    /// <summary>
    /// Bouche-trou demande par le moteur (<see cref="AutomationEngine.GapFiller"/>) : le moteur le tire sur le pool de threads et en recoit la reponse par
    /// sa file de commandes. En temps reel, la reponse (une lecture en base) arrive bien avant le trou, la demande partant <c>HardPreload</c> (30 s) avant le trou ; ici
    /// l'horloge avance d'un bloc par pas, aussi vite que la machine le permet : sur une machine chargee, le pool de threads peut prendre des dizaines de
    /// secondes d'antenne simulee et le rejeu entendrait un silence qui n'existe pas. On attend donc que la reponse soit dans la file du moteur avant le
    /// pas suivant : le bouche-trou arrive toujours au pas qui suit sa demande, quel que soit l'ordonnancement des threads.
    /// </summary>
    private void WaitFiller()
    {
        if (FillerRequest.GetValue(Engine) is not Task request) return;
        var commands = (ConcurrentQueue<Action>)Commands.GetValue(Engine)!;
        var sw = Stopwatch.StartNew();
        while (!request.IsCompleted || commands.IsEmpty)
        {
            if (sw.Elapsed > TimeSpan.FromSeconds(10)) throw new TimeoutException("bouche-trou demande sans reponse");
            Thread.Sleep(0);
        }
    }

    private bool Fed(Player p)
    {
        switch (p.State)
        {
            case PlayerState.Loading:
                return false;
            case PlayerState.Ready:
                return p.BufferedFrames >= _blockFrames || (p.TotalFrames >= 0 && p.BufferedFrames >= p.TotalFrames);
            case PlayerState.Playing:
                return p.BufferedFrames >= _blockFrames || (p.TotalFrames >= 0 && p.PositionFrames + p.BufferedFrames >= p.TotalFrames);
            default:
                return true;
        }
    }

    public DateTime? StartOf(long entryId) => _events.FirstOrDefault(e => e.Kind == EntryEventKind.Started && e.Entry.Id == entryId)?.Entry.StartedAtUtc;

    public void Dispose()
    {
        Engine.Dispose();
        _audio.Dispose();
    }

    /// <summary>Decodeur synthetique : « sim:&lt;ms&gt; » = signal constant de ms millisecondes.</summary>
    private sealed class SimDecoderFactory : IAudioDecoderFactory
    {
        public bool Supports(string path) => true;

        public IAudioDecoder Open(string path, AudioFormat target)
        {
            if (!path.StartsWith("sim:", StringComparison.Ordinal)) throw new FileNotFoundException(path);
            int slash = path.IndexOf('/', 4);
            int ms = int.Parse(slash < 0 ? path.AsSpan(4) : path.AsSpan(4, slash - 4), CultureInfo.InvariantCulture);
            return new Constant(target, (long)Math.Round(ms * (double)target.SampleRate / 1000));
        }
    }

    private sealed class Constant : IAudioDecoder
    {
        private readonly long _total;
        private long _pos;
        public Constant(AudioFormat f, long total) { Format = f; _total = total; }
        public AudioFormat Format { get; }
        public TimeSpan? TotalDuration => Format.DurationFromFrames(_total);
        public void Seek(TimeSpan position) => _pos = Math.Min(_total, Format.FramesFromDuration(position));

        public int Read(Span<float> interleaved, int frames)
        {
            int n = (int)Math.Min(frames, _total - _pos);
            if (n <= 0) return 0;
            interleaved[..(n * Format.Channels)].Fill(0.25f);
            _pos += n;
            return n;
        }

        public void Dispose() { }
    }
}
