using System.Diagnostics;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Automation;
using Radio.Contracts;
using Radio.Tests.Audio;

namespace Radio.Tests.Automation;

/// <summary>
/// Rejeu deterministe de l'antenne pour les voix posees (complement ADR-0014 du 2026-10-01) : le vrai moteur d'automation, les vrais players
/// et le vrai bus, sur une horloge manuelle calee sur l'audio rendu (8 kHz mono, pas de 20 ms). Chaque echantillon de sortie est garde :
/// les tests lisent le niveau a un instant donne (hote seul, hote baisse + voix, suivant). Fichiers synthetiques « const:valeur:frames ».
/// </summary>
internal sealed class OverlaySimulation : IDisposable
{
    public static readonly AudioFormat Fmt = new(8000, 1);
    private const int BlockFrames = 160; // 20 ms
    private readonly AudioEngine _audio;
    private readonly MixBus _bus;
    private readonly float[] _block = new float[BlockFrames];
    private readonly DateTime _t0 = new(2026, 10, 1, 14, 0, 0, DateTimeKind.Utc);
    private long _frames;

    public OverlaySimulation(PlayoutMode mode = PlayoutMode.Auto, AutomationOptions? options = null)
    {
        Clock = new ManualClock(_t0);
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new SyntheticDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 60, ManualEventPump: true));
        _bus = _audio.CreateBus("sim");
        Engine = new AutomationEngine(_audio, _bus, Playlist, Clock, options ?? new AutomationOptions(PlayerCount: 3, CheckFilesExist: false, HardTimeFade: TimeSpan.FromMilliseconds(200))) { Mode = mode };
        Engine.EntryEvent += e => Events.Add(e);
        Engine.OverlayEvent += e => OverlayEvents.Add(e);
        Engine.Incident += i => Incidents.Add(i);
        Engine.StartStepped();
        _slotPlayers = _audio.Players.Count; // les players de voix sont crees plus tard, a la demande
    }

    private readonly int _slotPlayers;

    /// <summary>
    /// Faux : le rendu n'attend plus les decodeurs des voix posees (seulement ceux des lignes), comme le vrai thread audio qui n'attend
    /// personne : une voix lente a charger peut ne pas etre prete a son depart.
    /// </summary>
    public bool WaitForVoices { get; set; } = true;

    public ManualClock Clock { get; }
    public Playlist Playlist { get; } = new();
    public AutomationEngine Engine { get; }
    public List<EntryEvent> Events { get; } = new();
    public List<OverlayEvent> OverlayEvents { get; } = new();
    public List<AutomationIncident> Incidents { get; } = new();
    public List<float> Output { get; } = new();
    public IReadOnlyList<Player> Players => _audio.Players;
    public DateTime T0 => _t0;
    public TimeSpan Elapsed => TimeSpan.FromTicks(_frames * TimeSpan.TicksPerSecond / Fmt.SampleRate);

    /// <summary>Element synthetique de niveau constant : « seconds » s, segue « segueBeforeEndMs » avant la fin, fondu de segue « fadeMs ».</summary>
    public static PlaylistEntry Item(string title, double seconds, float level = 0.5f, int segueBeforeEndMs = 0, int fadeMs = 0, ItemKind kind = ItemKind.Music)
    {
        int ms = (int)Math.Round(seconds * 1000);
        int frames = (int)Math.Round(seconds * Fmt.SampleRate);
        return new PlaylistEntry
        {
            Title = title,
            Artist = "test",
            Kind = kind,
            FilePath = FormattableString.Invariant($"const:{level}:{frames}"),
            DurationMs = ms,
            Cues = new CuePointsDto(0, ms, null, null, segueBeforeEndMs > 0 ? ms - segueBeforeEndMs : null, null, fadeMs > 0 ? fadeMs : null, 0),
            FadeOutMs = fadeMs,
        };
    }

    /// <summary>Voix synthetique de niveau constant posee a offsetMs dans l'hote.</summary>
    public static VoiceOverlayDto Voice(int offsetMs, int lengthMs, float level = 0.25f, double duckDb = -12, int downMs = 200, int upMs = 200, string? path = null)
        => new(null, path ?? FormattableString.Invariant($"const:{level}:{lengthMs * Fmt.SampleRate / 1000}"), "VT : pendant", lengthMs, 0, lengthMs, offsetMs, duckDb, downMs, upMs, 0);

    public PlaylistEntry Add(PlaylistEntry e) => Playlist.Append(e);

    /// <summary>Fait tourner l'antenne pendant la duree donnee (pas de 20 ms : horloge, tour du moteur, rendu, evenements).</summary>
    public void Run(TimeSpan duration, Action<OverlaySimulation>? beforeStep = null)
    {
        var until = Elapsed + duration;
        while (Elapsed < until)
        {
            Clock.Set(_t0 + Elapsed);
            beforeStep?.Invoke(this);
            Engine.Step();
            WaitDecoders();
            _bus.Render(_block, BlockFrames);
            Output.AddRange(_block);
            _frames += BlockFrames;
            _audio.PumpEvents();
        }
    }

    /// <summary>Niveau de sortie a l'instant t (depuis le debut de la simulation).</summary>
    public float At(double seconds) => Output[(int)Math.Round(seconds * Fmt.SampleRate)];

    /// <summary>Premier instant (s) a partir de fromSeconds ou la sortie s'ecarte de plus de tol de sa valeur a fromSeconds.</summary>
    public double ChangeAfter(double fromSeconds, float tol = 1e-6f)
    {
        int i0 = (int)Math.Round(fromSeconds * Fmt.SampleRate);
        float v0 = Output[i0];
        for (int i = i0; i < Output.Count; i++) if (Math.Abs(Output[i] - v0) > tol) return i / (double)Fmt.SampleRate;
        return double.NaN;
    }

    /// <summary>Le decodeur de chaque player tourne sur son thread : avant de rendre un bloc, chacun doit avoir de quoi le remplir.</summary>
    private void WaitDecoders()
    {
        foreach (var p in WaitForVoices ? _audio.Players : _audio.Players.Take(_slotPlayers))
        {
            var sw = Stopwatch.StartNew();
            while (!Fed(p))
            {
                if (sw.Elapsed > TimeSpan.FromSeconds(10)) throw new TimeoutException($"player {p.Id} : decodeur bloque ({p.State})");
                Thread.Sleep(0);
            }
        }
    }

    private static bool Fed(Player p) => p.State switch
    {
        PlayerState.Loading => false,
        PlayerState.Ready => p.BufferedFrames >= BlockFrames || (p.TotalFrames >= 0 && p.BufferedFrames >= p.TotalFrames),
        PlayerState.Playing => p.BufferedFrames >= BlockFrames || (p.TotalFrames >= 0 && p.PositionFrames + p.BufferedFrames >= p.TotalFrames),
        _ => true,
    };

    public void Dispose()
    {
        Engine.Dispose();
        _audio.Dispose();
    }
}
