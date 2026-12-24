using System.Runtime.InteropServices;
using Radio.Audio;

namespace Radio.Server.Encoders;

/// <summary>Destination d'un bloc PCM f32le entrelace (stdin de FFmpeg).</summary>
public delegate void PcmWriter(ReadOnlySpan<byte> pcm);

/// <summary>
/// Pompe PCM au rythme reel, commune aux encodeurs de flux et au logger d'antenne : lit sa source (prise du routeur ou du bus) au rythme de
/// l'horloge, ou fabrique du silence quand la source se tait, et ecrit dans FFmpeg. Le calcul des trames dues passe par
/// <see cref="MonotonicClock"/> (sans debordement : cause de l'incident du 2026-10-06, complement ADR-0013 du 2026-10-08).
/// <para>Chien de garde : <see cref="Resync"/> remet la cadence a zero et jette l'arriere de la source ; <see cref="ReplaceThread"/> lance un
/// nouveau thread si l'ancien ne tourne plus (l'ancien sort a son prochain tour : un seul lecteur de la source a la fois, sous verrou).</para>
/// </summary>
public sealed class PcmPump : IDisposable
{
    private readonly string _name;
    private readonly IPcmSource _source;
    private readonly PcmWriter _write;
    private readonly MonotonicClock _clock;
    private readonly int _readFrames;
    private readonly int _silenceFrames;
    private readonly int _sleepMs;
    private readonly Action? _beforeTick;
    private readonly Action<Exception>? _onError;
    private readonly object _readGate = new();
    private readonly CancellationTokenSource _cts = new();
    private int _generation;
    private int _resync;
    private long _beatTicks;
    private long _fedFrames;
    private long _resyncs;
    private Thread? _thread;

    /// <param name="readFrames">Trames lues au plus par tour.</param>
    /// <param name="silenceFrames">Trames de silence au plus par tour quand la source se tait.</param>
    /// <param name="sleepMs">Pause entre deux tours.</param>
    /// <param name="beforeTick">Appele au debut de chaque tour (rotation du logger) ; une exception finit dans <paramref name="onError"/>.</param>
    public PcmPump(string name, IPcmSource source, PcmWriter write, int readFrames, int silenceFrames, int sleepMs, MonotonicClock? clock = null, Action? beforeTick = null, Action<Exception>? onError = null)
    {
        _name = name;
        _source = source;
        _write = write;
        _clock = clock ?? MonotonicClock.Default;
        _readFrames = Math.Max(1, readFrames);
        _silenceFrames = Math.Max(1, silenceFrames);
        _sleepMs = Math.Max(1, sleepMs);
        _beforeTick = beforeTick;
        _onError = onError;
        _beatTicks = _clock.Now();
    }

    /// <summary>Trames donnees a FFmpeg depuis le demarrage (son et silence), toutes cadences confondues.</summary>
    public long FedFrames => Interlocked.Read(ref _fedFrames);

    /// <summary>Remises a zero de la cadence demandees par le chien de garde.</summary>
    public long Resyncs => Interlocked.Read(ref _resyncs);

    /// <summary>Millisecondes depuis le dernier tour de boucle : au-dela de quelques secondes, le thread est bloque.</summary>
    public long BeatAgeMs => _clock.MsSince(Volatile.Read(ref _beatTicks));

    public void Start()
    {
        if (_thread is not null) return;
        StartThread();
    }

    /// <summary>Au prochain tour : cadence remise a zero (depart = maintenant) et arriere de la source jete (on repart du direct).</summary>
    public void Resync() => Volatile.Write(ref _resync, 1);

    /// <summary>Nouveau thread de pompe ; l'ancien, s'il se reveille, voit que sa generation est perimee et sort sans lire la source.</summary>
    public void ReplaceThread()
    {
        if (_cts.IsCancellationRequested) return;
        Resync();
        StartThread();
    }

    private void StartThread()
    {
        int generation = Interlocked.Increment(ref _generation);
        Volatile.Write(ref _beatTicks, _clock.Now());
        var t = new Thread(() => Loop(generation)) { IsBackground = true, Name = "pcm-pump-" + _name, Priority = ThreadPriority.AboveNormal };
        _thread = t;
        t.Start();
    }

    private bool IsCurrent(int generation) => Volatile.Read(ref _generation) == generation && !_cts.IsCancellationRequested;

    private void Loop(int generation)
    {
        var fmt = _source.Format;
        int ch = fmt.Channels;
        var floats = new float[_readFrames * ch];
        var silence = new byte[_silenceFrames * ch * sizeof(float)];
        long startTicks = _clock.Now();
        long fed = 0;
        while (IsCurrent(generation))
        {
            Volatile.Write(ref _beatTicks, _clock.Now());
            try
            {
                if (Interlocked.Exchange(ref _resync, 0) == 1)
                {
                    startTicks = _clock.Now();
                    fed = 0;
                    Interlocked.Increment(ref _resyncs);
                    // Au plus 8 s jetees (un generateur rend toujours plein : pas de boucle sans fin).
                    lock (_readGate)
                    {
                        for (long drained = 0; IsCurrent(generation) && drained < fmt.SampleRate * 8L;)
                        {
                            int n = _source.Read(floats);
                            if (n <= 0) break;
                            drained += n / ch;
                        }
                    }
                }
                _beforeTick?.Invoke();
                long deficit = _clock.FramesSince(startTicks, fmt.SampleRate) - fed;
                if (deficit > 0)
                {
                    int want = (int)Math.Min(deficit, _readFrames) * ch;
                    int got;
                    lock (_readGate) got = IsCurrent(generation) ? _source.Read(floats.AsSpan(0, want)) : -1;
                    if (got < 0) break;
                    if (got > 0)
                    {
                        _write(MemoryMarshal.AsBytes(floats.AsSpan(0, got)));
                        fed += got / ch;
                        Interlocked.Add(ref _fedFrames, got / ch);
                    }
                    else if (!_source.IsLive)
                    {
                        // Source muette (veille, sortie fermee, routeur arrete) : silence au rythme reel pour garder le flux vivant.
                        int frames = (int)Math.Min(deficit, _silenceFrames);
                        _write(silence.AsSpan(0, frames * ch * sizeof(float)));
                        fed += frames;
                        Interlocked.Add(ref _fedFrames, frames);
                    }
                    else if (deficit > fmt.SampleRate * 2L)
                    {
                        // Source vivante mais tres en retard (pause systeme) : on saute plutot que d'accumuler.
                        fed += deficit;
                    }
                }
            }
            catch (Exception ex) { _onError?.Invoke(ex); }
            Thread.Sleep(_sleepMs);
        }
    }

    public void Dispose()
    {
        _cts.Cancel();
        try { _thread?.Join(1000); } catch (Exception) { }
    }
}
