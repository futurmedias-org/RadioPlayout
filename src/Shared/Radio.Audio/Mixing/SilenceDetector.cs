namespace Radio.Audio.Mixing;

public sealed record SilenceDetectorOptions(
    /// <summary>En dessous de ce niveau crete (dBFS) le bloc est considere silencieux.</summary>
    double ThresholdDbfs = -50,
    /// <summary>Duree de silence continu avant de declarer le silence.</summary>
    TimeSpan? Trigger = null,
    /// <summary>Duree de signal continu avant de declarer le retour du son.</summary>
    TimeSpan? Release = null,
    /// <summary>Periode de lecture de la prise.</summary>
    TimeSpan? Poll = null)
{
    public TimeSpan TriggerValue => Trigger ?? TimeSpan.FromSeconds(10);
    public TimeSpan ReleaseValue => Release ?? TimeSpan.FromSeconds(1);
    public TimeSpan PollValue => Poll ?? TimeSpan.FromMilliseconds(100);
}

/// <summary>
/// Detection de silence sur une prise de bus (jamais sur le thread audio) : lit la prise a intervalle regulier, mesure la
/// crete de chaque bloc, declare le silence apres <see cref="SilenceDetectorOptions.Trigger"/> de blocs sous le seuil et
/// le retour du son apres <see cref="SilenceDetectorOptions.Release"/> au-dessus. Une prise qui ne recoit plus rien
/// (sortie fermee) est aussi un silence. Les evenements sont leves sur le thread du detecteur : les abonnes ne doivent
/// pas bloquer. Pilotable par une horloge injectee pour les tests (Tick).
/// </summary>
public sealed class SilenceDetector : IDisposable
{
    private readonly BusTap _tap;
    private readonly SilenceDetectorOptions _opt;
    private readonly Func<DateTime> _utcNow;
    private readonly float[] _buffer;
    private readonly CancellationTokenSource _cts = new();
    private Thread? _thread;
    private double _levelDbfs = double.NegativeInfinity;
    private DateTime? _belowSince;
    private DateTime? _aboveSince;
    private DateTime? _silentSince;
    private DateTime _lastBlockUtc;
    private int _isSilent;
    private int _episodes;

    public SilenceDetector(BusTap tap, SilenceDetectorOptions? options = null, Func<DateTime>? utcNow = null)
    {
        _tap = tap;
        _opt = options ?? new SilenceDetectorOptions();
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        _buffer = new float[Math.Max(1024, tap.Format.SampleRate * tap.Format.Channels / 2)];
    }

    /// <summary>Silence declare (apres la duree de declenchement). Argument : debut du silence (UTC).</summary>
    public event Action<DateTime>? SilenceStarted;
    /// <summary>Retour du son. Arguments : debut du silence, duree totale.</summary>
    public event Action<DateTime, TimeSpan>? SilenceEnded;

    public bool IsSilent => Volatile.Read(ref _isSilent) == 1;
    public DateTime? SilentSinceUtc => _silentSince;
    public double LevelDbfs => Volatile.Read(ref _levelDbfs);
    public int Episodes => Volatile.Read(ref _episodes);
    public TimeSpan CurrentSilenceDuration => _silentSince is { } s ? _utcNow() - s : TimeSpan.Zero;
    public double ThresholdDbfs => _opt.ThresholdDbfs;
    public TimeSpan Trigger => _opt.TriggerValue;

    public void Start()
    {
        if (_thread is not null) return;
        _lastBlockUtc = _utcNow();
        _thread = new Thread(Loop) { IsBackground = true, Name = "silence-" + _tap.Name };
        _thread.Start();
    }

    private void Loop()
    {
        while (!_cts.IsCancellationRequested)
        {
            try { Tick(); }
            catch (Exception) { /* un abonne a leve : le detecteur continue */ }
            try { Task.Delay(_opt.PollValue, _cts.Token).Wait(_cts.Token); } catch (Exception) { break; }
        }
    }

    /// <summary>Lit ce que la prise contient et met a jour l'etat. Public pour les tests (horloge injectee).</summary>
    public void Tick()
    {
        var now = _utcNow();
        float peak = 0f;
        bool any = false;
        int n;
        while ((n = _tap.Read(_buffer)) > 0)
        {
            any = true;
            for (int i = 0; i < n; i++) { float a = _buffer[i]; if (a < 0) a = -a; if (a > peak) peak = a; }
        }
        // Rien recu : soit le bloc n'est pas encore arrive (on ne decide rien), soit la sortie est fermee depuis plus
        // d'une seconde : c'est un silence.
        double level;
        if (any) { level = peak > 0 ? 20 * Math.Log10(peak) : double.NegativeInfinity; _lastBlockUtc = now; }
        else if (now - _lastBlockUtc > TimeSpan.FromSeconds(1)) level = double.NegativeInfinity;
        else return;
        Volatile.Write(ref _levelDbfs, level);
        bool below = level < _opt.ThresholdDbfs;

        if (below)
        {
            _aboveSince = null;
            _belowSince ??= now;
            if (Volatile.Read(ref _isSilent) == 0 && now - _belowSince.Value >= _opt.TriggerValue)
            {
                _silentSince = _belowSince;
                Volatile.Write(ref _isSilent, 1);
                Interlocked.Increment(ref _episodes);
                SilenceStarted?.Invoke(_belowSince.Value);
            }
        }
        else
        {
            _belowSince = null;
            _aboveSince ??= now;
            if (Volatile.Read(ref _isSilent) == 1 && now - _aboveSince.Value >= _opt.ReleaseValue)
            {
                var since = _silentSince ?? now;
                Volatile.Write(ref _isSilent, 0);
                _silentSince = null;
                SilenceEnded?.Invoke(since, now - since);
            }
        }
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _thread?.Join(1000); } catch (Exception) { }
        _cts.Dispose();
    }
}
