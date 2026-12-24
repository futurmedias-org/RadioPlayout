using System.Runtime;
using System.Threading.Channels;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Mixing;
using Radio.Audio.Players;

namespace Radio.Audio;

public sealed record AudioEngineOptions(
    int MaxBufferFrames = 8192,
    int MaxPlayersPerBus = 8,
    int PlayerRingSeconds = 6,
    int EventPumpIntervalMs = 3,
    /// <summary>
    /// Simulation (tests, rejeu d'une heure) : pas de thread de pompe, l'appelant republie les evenements RT par
    /// <see cref="AudioEngine.PumpEvents"/> apres chaque bloc qu'il rend lui-meme. Jamais en production.
    /// </summary>
    bool ManualEventPump = false);

/// <summary>
/// Point d'entree du moteur : cree les bus, les players, ouvre les sorties et republie les evenements RT
/// vers un <see cref="Channel{T}"/> lisible par l'UI ou le serveur.
/// </summary>
public sealed class AudioEngine : IDisposable
{
    private readonly List<MixBus> _buses = new();
    private MixBus[] _busSnapshot = Array.Empty<MixBus>(); // lu par le pump sans verrou ni allocation
    private readonly List<Player> _players = new();
    private readonly List<IAudioOutput> _outputs = new();
    /// <summary>Evenements gardes pour un lecteur qui ne lit pas (poste en telecommande, moteur arrete) : au-dela, le plus ancien part. Jamais bloquant, memoire bornee.</summary>
    private const int EventBacklog = 4096;
    private static Channel<AudioEvent> NewEventChannel() => Channel.CreateBounded<AudioEvent>(new BoundedChannelOptions(EventBacklog) { FullMode = BoundedChannelFullMode.DropOldest, SingleReader = false, SingleWriter = false });
    private readonly Channel<AudioEvent> _events = NewEventChannel();
    private readonly object _subscribersGate = new();
    private Channel<AudioEvent>[] _subscribers = Array.Empty<Channel<AudioEvent>>(); // lu par la pompe sans verrou
    private readonly Thread _pump;
    private readonly AudioEvent[] _pumpBuffer = new AudioEvent[256];
    private readonly GCLatencyMode _previousLatencyMode;
    private volatile bool _disposed;
    private int _nextPlayerId;

    public AudioEngine(AudioFormat format, IAudioBackend backend, IAudioDecoderFactory decoders, AudioEngineOptions? options = null)
    {
        Format = format;
        Backend = backend;
        Decoders = decoders;
        Options = options ?? new AudioEngineOptions();

        _previousLatencyMode = GCSettings.LatencyMode;
        try { GCSettings.LatencyMode = GCLatencyMode.SustainedLowLatency; } catch (Exception) { /* non supporte : sans consequence */ }

        _pump = new Thread(PumpLoop) { IsBackground = true, Name = "AudioEngine-EventPump", Priority = ThreadPriority.AboveNormal };
        if (!Options.ManualEventPump) _pump.Start();
    }

    public AudioFormat Format { get; }
    public IAudioBackend Backend { get; }
    public IAudioDecoderFactory Decoders { get; }
    public AudioEngineOptions Options { get; }
    public IReadOnlyList<MixBus> Buses => _buses;
    public IReadOnlyList<Player> Players => _players;
    public IReadOnlyList<IAudioOutput> Outputs => _outputs;

    /// <summary>
    /// Flux d'evenements moteur, hors thread audio. Jamais bloquant pour le RT. Un evenement lu ici n'est plus vu par un autre lecteur de ce flux : a garder a un lecteur unique et ponctuel.
    /// Un moteur qui tourne a cote d'un autre (automation, cartwall) prend <see cref="SubscribeEvents"/>.
    /// </summary>
    public ChannelReader<AudioEvent> Events => _events.Reader;

    /// <summary>
    /// Une file a soi : chaque evenement publie a partir de maintenant y arrive, quoi que lisent les autres. Deux moteurs sur un meme flux se volent les evenements : la fin d'un titre lue
    /// par le cartwall n'arrive jamais a l'automation, et la ligne reste « a l'antenne » alors que le son est coupe.
    /// </summary>
    public AudioEventSubscription SubscribeEvents()
    {
        var channel = NewEventChannel();
        lock (_subscribersGate) Volatile.Write(ref _subscribers, [.. _subscribers, channel]);
        return new AudioEventSubscription(channel.Reader, () =>
        {
            lock (_subscribersGate) Volatile.Write(ref _subscribers, _subscribers.Where(s => !ReferenceEquals(s, channel)).ToArray());
            channel.Writer.TryComplete();
        });
    }

    private void Publish(in AudioEvent evt)
    {
        _events.Writer.TryWrite(evt);
        foreach (var subscriber in Volatile.Read(ref _subscribers)) subscriber.Writer.TryWrite(evt);
    }

    private readonly Dictionary<MixBus, Stack<Player>> _freePlayers = new();

    public MixBus CreateBus(string name)
    {
        var bus = new MixBus(name, Format, Options.MaxPlayersPerBus, Options.MaxBufferFrames);
        lock (_buses)
        {
            _buses.Add(bus);
            Volatile.Write(ref _busSnapshot, _buses.ToArray());
        }
        return bus;
    }

    /// <summary>Player libre de ce bus s'il y en a un (voir <see cref="ReleasePlayer"/>), sinon un neuf : un bus n'a qu'un nombre borne de places.</summary>
    public Player CreatePlayer(MixBus bus)
    {
        lock (_players)
            if (_freePlayers.TryGetValue(bus, out var free) && free.Count > 0) return free.Pop();
        var player = new Player(Interlocked.Increment(ref _nextPlayerId), Format, Decoders, Options.MaxBufferFrames, Options.PlayerRingSeconds, bus);
        player.NonRtEvent += e => Publish(e);
        bus.Attach(player);
        lock (_players) _players.Add(player);
        return player;
    }

    /// <summary>
    /// Rend un player a son bus, arrete : il y reste attache (le fil audio lit la liste sans verrou) et resservira au prochain <see cref="CreatePlayer"/>. Sans cela, chaque antenne rouverte
    /// dans le meme processus prenait de nouvelles places sur le bus, jusqu'a « nombre maximal de players atteint ».
    /// </summary>
    public void ReleasePlayer(Player player, MixBus bus)
    {
        player.Stop();
        player.ArmOverlay(null);
        player.ArmDuck(null);
        lock (_players)
        {
            if (!_freePlayers.TryGetValue(bus, out var free)) _freePlayers[bus] = free = new Stack<Player>();
            if (!free.Contains(player)) free.Push(player);
        }
    }

    /// <summary>
    /// Ouvre et demarre une sortie sur un bus. Si l'exclusif est refuse (peripherique occupe, format),
    /// repli en partage avec un evenement OutputFailed pour le journal.
    /// </summary>
    public IAudioOutput OpenOutput(MixBus bus, AudioOutputSettings settings)
    {
        if (settings.Format != Format)
            throw new ArgumentException($"Le format de sortie ({settings.Format}) doit etre celui du moteur ({Format}).");
        if (settings.Format.SampleRate * settings.LatencyMs / 1000 > Options.MaxBufferFrames)
            throw new ArgumentException($"Latence {settings.LatencyMs} ms > MaxBufferFrames ({Options.MaxBufferFrames}).");

        IAudioOutput output;
        try
        {
            output = Backend.OpenOutput(settings, bus);
        }
        catch (Exception) when (settings.Api == AudioApi.WasapiExclusive)
        {
            Publish(new AudioEvent(AudioEventKind.OutputFailed, -1, 0, System.Diagnostics.Stopwatch.GetTimestamp(), (long)AudioApi.WasapiExclusive));
            output = Backend.OpenOutput(settings with { Api = AudioApi.WasapiShared }, bus);
        }
        bus.SetBufferBudget(output.BufferFrames);
        output.Start();
        lock (_outputs) _outputs.Add(output);
        Publish(new AudioEvent(AudioEventKind.OutputStarted, -1, 0, System.Diagnostics.Stopwatch.GetTimestamp(), output.BufferFrames));
        return output;
    }

    /// <summary>
    /// Ferme une sortie ouverte par <see cref="OpenOutput"/> (changement de peripherique a chaud). Le bus reste, ses players aussi :
    /// il ne rend simplement plus rien jusqu'a la prochaine ouverture. Jamais appele depuis le thread audio.
    /// </summary>
    public void CloseOutput(IAudioOutput output)
    {
        lock (_outputs) { if (!_outputs.Remove(output)) return; }
        try { output.Stop(); } catch (Exception) { }
        try { output.Dispose(); } catch (Exception) { }
        Publish(new AudioEvent(AudioEventKind.OutputStopped, -1, 0, System.Diagnostics.Stopwatch.GetTimestamp(), 0));
    }

    private void PumpLoop()
    {
        while (!_disposed)
        {
            if (DrainBuses() == 0) Thread.Sleep(Options.EventPumpIntervalMs);
        }
    }

    /// <summary>Republie les evenements RT des bus vers <see cref="Events"/> ; retourne le nombre republie.</summary>
    private int DrainBuses()
    {
        var buffer = _pumpBuffer.AsSpan();
        int total = 0;
        var buses = Volatile.Read(ref _busSnapshot);
        foreach (var bus in buses)
        {
            int n;
            while ((n = bus.Drain(buffer)) > 0)
            {
                total += n;
                for (int i = 0; i < n; i++) Publish(buffer[i]);
            }
        }
        return total;
    }

    /// <summary>
    /// Pompe manuelle (<see cref="AudioEngineOptions.ManualEventPump"/>) : republie tout de suite les evenements RT en attente, sur le
    /// thread appelant (celui qui rend les blocs). Sans l'option, le thread de pompe s'en charge et l'appel est refuse.
    /// </summary>
    public int PumpEvents()
    {
        if (!Options.ManualEventPump) throw new InvalidOperationException("PumpEvents demande ManualEventPump : le thread de pompe tourne deja.");
        return DrainBuses();
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        foreach (var o in _outputs) { try { o.Dispose(); } catch (Exception) { } }
        foreach (var p in _players) p.Dispose();
        if (_pump.IsAlive) _pump.Join(TimeSpan.FromSeconds(1));
        _events.Writer.TryComplete();
        foreach (var subscriber in Volatile.Read(ref _subscribers)) subscriber.Writer.TryComplete();
        try { GCSettings.LatencyMode = _previousLatencyMode; } catch (Exception) { }
    }
}

/// <summary>Abonnement aux evenements du moteur audio (<see cref="AudioEngine.SubscribeEvents"/>), a liberer avec celui qui le lit.</summary>
public sealed class AudioEventSubscription : IDisposable
{
    private Action? _unsubscribe;

    internal AudioEventSubscription(ChannelReader<AudioEvent> reader, Action unsubscribe)
    {
        Reader = reader;
        _unsubscribe = unsubscribe;
    }

    public ChannelReader<AudioEvent> Reader { get; }

    public void Dispose() => Interlocked.Exchange(ref _unsubscribe, null)?.Invoke();
}
