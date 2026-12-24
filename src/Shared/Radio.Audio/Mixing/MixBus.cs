using System.Diagnostics;
using Radio.Audio.Backends;
using Radio.Audio.Buffers;
using Radio.Audio.Events;
using Radio.Audio.Players;

namespace Radio.Audio.Mixing;

/// <summary>Producteur unique d'evenements RT : le thread audio du bus.</summary>
internal interface IRtEventSink
{
    bool Post(in AudioEvent evt);
}

/// <summary>
/// Un bus de mixage = une sortie physique (ON AIR, PFL, enregistrement, encodeur).
/// Il additionne ses players puis ses entrees en direct (<see cref="AddLiveInput"/> : micro), applique le gain master et alimente le pilote.
/// Un player appartient a un seul bus (celui qui le cadence). Le routage secondaire
/// (ecoute PFL d'un player ON AIR) se fera par tap, voir ARCHITECTURE.md.
/// </summary>
public sealed class MixBus : IAudioRenderCallback, IRtEventSink
{
    private readonly Player?[] _players;
    private readonly Player?[] _lateStarts;
    private readonly SpscRingBuffer<AudioEvent> _events = new(1024);
    private readonly RenderStats _stats;
    private long _bufferBudgetTicks;
    private int _playerCount;
    private long _epoch;
    private long _lastCallbackTicks;
    private float _masterGain = 1f;
    private int _muted;
    private float _peakL, _peakR;
    private readonly BusTap?[] _taps = new BusTap?[MaxTaps];
    private int _tapCount;
    private DspChain? _dsp;
    // Entrees en direct (micro) : tableau remplace d'un coup hors RT (copie a l'ajout), lu sans verrou ni allocation par le RT.
    private LiveInputSource[] _liveInputs = Array.Empty<LiveInputSource>();
    private readonly object _liveInputsLock = new();

    public const int MaxTaps = 4;

    internal MixBus(string name, AudioFormat format, int maxPlayers, int maxBufferFrames)
    {
        Name = name;
        Format = format;
        MaxBufferFrames = maxBufferFrames;
        _players = new Player?[maxPlayers];
        _lateStarts = new Player?[maxPlayers];
        _stats = new RenderStats();
        _bufferBudgetTicks = Stopwatch.Frequency; // reajuste quand la sortie est ouverte
    }

    public string Name { get; }
    public AudioFormat Format { get; }
    public int MaxBufferFrames { get; }
    public RenderStats Stats => _stats;
    public float PeakLeft => Volatile.Read(ref _peakL);
    public float PeakRight => Volatile.Read(ref _peakR);
    public IReadOnlyList<Player> Players => _players.Take(Volatile.Read(ref _playerCount)).Select(p => p!).ToList();

    public float MasterGain
    {
        get => Volatile.Read(ref _masterGain);
        set => Volatile.Write(ref _masterGain, value);
    }

    /// <summary>Mute de sortie : tout le pipeline tourne, seule la sortie est mise a zero (soak silencieux).</summary>
    public bool Muted
    {
        get => Volatile.Read(ref _muted) == 1;
        set => Volatile.Write(ref _muted, value ? 1 : 0);
    }

    /// <summary>Chaine DSP post-master (null = aucune). Remplacee atomiquement ; preparee hors RT.</summary>
    public DspChain? Dsp
    {
        get => Volatile.Read(ref _dsp);
        set
        {
            value?.Prepare(Format);
            Volatile.Write(ref _dsp, value);
        }
    }

    /// <summary>Ajoute une prise de son sur la sortie du bus (encodeur, logger, PFL). Capacite en secondes d'audio.</summary>
    public BusTap AddTap(string name, double seconds = 4)
    {
        int idx = Volatile.Read(ref _tapCount);
        if (idx >= _taps.Length) throw new InvalidOperationException($"Bus {Name} : nombre maximal de prises atteint ({_taps.Length}).");
        var tap = new BusTap(name, Format, (int)(seconds * Format.SampleRate) * Format.Channels);
        _taps[idx] = tap;
        Volatile.Write(ref _tapCount, idx + 1);
        return tap;
    }

    public IReadOnlyList<BusTap> Taps => _taps.Take(Volatile.Read(ref _tapCount)).Select(t => t!).ToList();

    /// <summary>Entrees en direct melangees par ce bus, apres les players et avant le gain master.</summary>
    public IReadOnlyList<LiveInputSource> LiveInputs => Volatile.Read(ref _liveInputs);

    /// <summary>
    /// Ajoute une entree en direct (micro) au melange du bus, apres les players, avant le gain master, la chaine DSP et les prises. Hors RT ;
    /// l'entree doit etre au format du bus et rendre au moins <see cref="MaxBufferFrames"/> frames d'un coup. Ajouter deux fois ne fait rien.
    /// </summary>
    public void AddLiveInput(LiveInputSource input)
    {
        ArgumentNullException.ThrowIfNull(input);
        if (input.Format != Format) throw new ArgumentException($"Bus {Name} : l'entrée « {input.Name} » ({input.Format}) n'est pas au format du bus ({Format}).", nameof(input));
        if (input.MaxRenderFrames < MaxBufferFrames) throw new ArgumentException($"Bus {Name} : l'entrée « {input.Name} » rend {input.MaxRenderFrames} frames au plus, le bus jusqu'à {MaxBufferFrames}.", nameof(input));
        lock (_liveInputsLock)
        {
            var current = _liveInputs;
            if (Array.IndexOf(current, input) >= 0) return;
            var next = new LiveInputSource[current.Length + 1];
            current.CopyTo(next, 0);
            next[^1] = input;
            Volatile.Write(ref _liveInputs, next);
        }
    }

    /// <summary>Retire une entree en direct (hors RT) ; le bloc en cours de rendu peut encore la lire une fois. Faux si elle n'y etait pas.</summary>
    public bool RemoveLiveInput(LiveInputSource input)
    {
        lock (_liveInputsLock)
        {
            var current = _liveInputs;
            int idx = Array.IndexOf(current, input);
            if (idx < 0) return false;
            Volatile.Write(ref _liveInputs, current.Where((_, i) => i != idx).ToArray());
            return true;
        }
    }

    internal void Attach(Player player)
    {
        int idx = Volatile.Read(ref _playerCount);
        if (idx >= _players.Length) throw new InvalidOperationException($"Bus {Name} : nombre maximal de players atteint ({_players.Length}).");
        _players[idx] = player;
        Volatile.Write(ref _playerCount, idx + 1);
    }

    internal void SetBufferBudget(int bufferFrames)
        => Volatile.Write(ref _bufferBudgetTicks, bufferFrames * Stopwatch.Frequency / Format.SampleRate);

    /// <summary>Draine les evenements RT. Appele par le pump du moteur (thread non RT).</summary>
    internal int Drain(Span<AudioEvent> destination) => _events.Read(destination);

    bool IRtEventSink.Post(in AudioEvent evt)
    {
        if (_events.TryWrite(evt)) return true;
        _stats.DroppedEvents++;
        return false;
    }

    /// <summary>Une exception dans un player ne coupe jamais le bus : le player passe en Error, les autres continuent.</summary>
    private void SafeRender(Player p, Span<float> mix, int frames, long now, long epoch)
    {
        try
        {
            p.RenderAdd(mix, frames, now, epoch);
        }
        catch (Exception)
        {
            p.FaultFromRt();
            _stats.PlayerFaults++;
            ((IRtEventSink)this).Post(new AudioEvent(AudioEventKind.DecodeError, p.Id, 0, now, -1));
        }
    }

    public void Render(Span<float> interleaved, int frames)
    {
        long now = Stopwatch.GetTimestamp();
        long epoch = ++_epoch;
        interleaved.Clear();

        if (_lastCallbackTicks != 0)
        {
            long gap = now - _lastCallbackTicks;
            if (gap > _stats.MaxCallbackGapTicks) _stats.MaxCallbackGapTicks = gap;
        }
        _lastCallbackTicks = now;

        int count = Volatile.Read(ref _playerCount);
        int late = 0;
        for (int i = 0; i < count; i++)
        {
            var p = _players[i]!;
            p.MarkRendered(epoch);
            SafeRender(p, interleaved, frames, now, epoch);
        }
        // Un player demarre par segue alors qu'il avait deja ete rendu ce bloc : second passage.
        for (int i = 0; i < count; i++)
        {
            var p = _players[i]!;
            if (p.HasPendingStart) _lateStarts[late++] = p;
        }
        for (int i = 0; i < late; i++)
        {
            SafeRender(_lateStarts[i]!, interleaved, frames, now, epoch);
            _lateStarts[i] = null;
        }

        // Entrees en direct (micro) apres les players : une panne est isolee, l'entree repart en silence, le bus continue.
        var inputs = Volatile.Read(ref _liveInputs);
        for (int i = 0; i < inputs.Length; i++)
        {
            try { inputs[i].RenderAdd(interleaved, frames); }
            catch (Exception)
            {
                inputs[i].FaultFromRender();
                _stats.LiveInputFaults++;
            }
        }

        float master = Volatile.Read(ref _masterGain);
        if (master != 1f) for (int i = 0; i < interleaved.Length; i++) interleaved[i] *= master;

        // Chaine DSP post-master : un etage en defaut est contourne, jamais de coupure.
        var dsp = Volatile.Read(ref _dsp);
        if (dsp is not null && !dsp.Process(interleaved, frames))
        {
            _stats.DspFaults++;
            ((IRtEventSink)this).Post(new AudioEvent(AudioEventKind.DspFault, -1, 0, now, 0));
        }

        float pl = 0f, pr = 0f;
        int ch = Format.Channels;
        for (int i = 0; i < interleaved.Length; i += ch)
        {
            float l = interleaved[i];
            if (l < 0) l = -l;
            if (l > pl) pl = l;
            if (ch > 1)
            {
                float r = interleaved[i + 1];
                if (r < 0) r = -r;
                if (r > pr) pr = r;
            }
        }
        Volatile.Write(ref _peakL, pl);
        Volatile.Write(ref _peakR, pr);

        // Prises de son (encodeur, logger) : ce qui sort, avant le mute de soak.
        int taps = Volatile.Read(ref _tapCount);
        for (int i = 0; i < taps; i++) _taps[i]!.Write(interleaved, frames);

        if (Volatile.Read(ref _muted) == 1) interleaved.Clear();

        long elapsed = Stopwatch.GetTimestamp() - now;
        _stats.Callbacks++;
        _stats.Frames += frames;
        _stats.LastRenderTicks = elapsed;
        _stats.TotalRenderTicks += elapsed;
        if (elapsed > _stats.MaxRenderTicks) _stats.MaxRenderTicks = elapsed;
        if (elapsed > Volatile.Read(ref _bufferBudgetTicks))
        {
            _stats.Overruns++;
            ((IRtEventSink)this).Post(new AudioEvent(AudioEventKind.CallbackOverrun, -1, _stats.Frames, now, elapsed));
        }
    }
}

/// <summary>Compteurs du thread audio. Ecrits par le RT seul, lus par Volatile.</summary>
public sealed class RenderStats
{
    public long Callbacks;
    public long Frames;
    public long Overruns;
    public long DroppedEvents;
    public long PlayerFaults;
    public long DspFaults;
    /// <summary>Exceptions isolees dans le rendu d'une entree en direct (micro).</summary>
    public long LiveInputFaults;
    public long LastRenderTicks;
    public long MaxRenderTicks;
    public long TotalRenderTicks;
    public long MaxCallbackGapTicks;

    public RenderStatsSnapshot Snapshot() => new(
        Volatile.Read(ref Callbacks),
        Volatile.Read(ref Frames),
        Volatile.Read(ref Overruns),
        Volatile.Read(ref DroppedEvents),
        TicksToMs(Volatile.Read(ref MaxRenderTicks)),
        Callbacks > 0 ? TicksToMs(Volatile.Read(ref TotalRenderTicks)) / Volatile.Read(ref Callbacks) : 0,
        TicksToMs(Volatile.Read(ref MaxCallbackGapTicks)));

    private static double TicksToMs(long ticks) => ticks * 1000.0 / Stopwatch.Frequency;
}

public readonly record struct RenderStatsSnapshot(
    long Callbacks, long Frames, long Overruns, long DroppedEvents,
    double MaxRenderMs, double AvgRenderMs, double MaxCallbackGapMs);
