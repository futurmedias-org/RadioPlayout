namespace Radio.Audio.Mixing;

/// <summary>Niveaux d'un bus en dBFS : crete et RMS par canal sur la derniere fenetre (NegativeInfinity = rien).</summary>
public readonly record struct LevelSnapshot(double PeakLeftDbfs, double PeakRightDbfs, double RmsLeftDbfs, double RmsRightDbfs, DateTime AtUtc)
{
    public static readonly LevelSnapshot Silent = new(double.NegativeInfinity, double.NegativeInfinity, double.NegativeInfinity, double.NegativeInfinity, DateTime.MinValue);
}

/// <summary>
/// Vumetre d'un bus : consomme une prise de bus hors du thread audio (comme le detecteur de silence), calcule crete et RMS par canal
/// sur chaque fenetre lue (50 ms par defaut). Rien n'est alloue apres la construction ; le thread audio n'est jamais touche.
/// Une prise qui ne rend plus rien pendant 500 ms retombe au silence (sortie fermee ou moteur arrete).
/// </summary>
public sealed class LevelMeter : IDisposable
{
    private readonly BusTap _tap;
    private readonly TimeSpan _poll;
    private readonly Func<DateTime> _utcNow;
    private readonly float[] _buffer;
    private readonly CancellationTokenSource _cts = new();
    private Thread? _thread;
    private LevelSnapshot _last = LevelSnapshot.Silent;
    private DateTime _lastBlockUtc;

    public LevelMeter(BusTap tap, TimeSpan? poll = null, Func<DateTime>? utcNow = null)
    {
        _tap = tap;
        _poll = poll ?? TimeSpan.FromMilliseconds(50);
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        _buffer = new float[Math.Max(2048, tap.Format.SampleRate * tap.Format.Channels / 4)];
    }

    public string Name => _tap.Name;
    public LevelSnapshot Snapshot { get { lock (_buffer) return _last; } }

    public void Start()
    {
        if (_thread is not null) return;
        _lastBlockUtc = _utcNow();
        _thread = new Thread(Loop) { IsBackground = true, Name = "levels-" + _tap.Name };
        _thread.Start();
    }

    private void Loop()
    {
        while (!_cts.IsCancellationRequested)
        {
            try { Tick(); } catch (Exception) { }
            try { Task.Delay(_poll, _cts.Token).Wait(_cts.Token); } catch (Exception) { break; }
        }
    }

    /// <summary>Lit tout ce que la prise contient et met a jour le releve. Public pour les tests.</summary>
    public void Tick()
    {
        var now = _utcNow();
        int channels = _tap.Format.Channels;
        float peakL = 0f, peakR = 0f;
        double sumL = 0, sumR = 0;
        long frames = 0;
        int n;
        while ((n = _tap.Read(_buffer)) > 0)
        {
            for (int i = 0; i + channels - 1 < n; i += channels)
            {
                float l = _buffer[i];
                float r = channels > 1 ? _buffer[i + 1] : l;
                float al = l < 0 ? -l : l, ar = r < 0 ? -r : r;
                if (al > peakL) peakL = al;
                if (ar > peakR) peakR = ar;
                sumL += (double)l * l;
                sumR += (double)r * r;
                frames++;
            }
        }
        LevelSnapshot snap;
        if (frames > 0)
        {
            _lastBlockUtc = now;
            snap = new LevelSnapshot(Db(peakL), Db(peakR), Db(Math.Sqrt(sumL / frames)), Db(Math.Sqrt(sumR / frames)), now);
        }
        else if (now - _lastBlockUtc > TimeSpan.FromMilliseconds(500)) snap = LevelSnapshot.Silent with { AtUtc = now };
        else return;
        lock (_buffer) _last = snap;
    }

    public static double Db(double linear) => linear > 0 ? 20 * Math.Log10(linear) : double.NegativeInfinity;

    public void Dispose()
    {
        _cts.Cancel();
        try { _thread?.Join(1000); } catch (Exception) { }
        _cts.Dispose();
    }
}
