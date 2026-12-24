using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Players;

namespace Radio.Client.Core;

/// <summary>Ce que l'editeur de mix demande a entendre : la fin du precedent et le debut du suivant, enchaines comme a l'antenne.</summary>
public sealed record MixAuditionRequest(
    string PreviousPath, int PreviousStartMs, int PreviousCueOutMs, int PreviousSegueMs, int PreviousFadeOutMs, float PreviousGainDb,
    string NextPath, int NextCueInMs, int? NextCueOutMs, int NextFadeInMs, float NextGainDb,
    /// <summary>Arret automatique tant de ms apres le depart du suivant (0 = jusqu'a la fin du suivant).</summary>
    int StopAfterNextMs = 15_000);

/// <summary>Pre-ecoute d'une transition sur le bus PFL : deux players, le second arme sur le segue du premier (a l'echantillon pres).</summary>
public interface IMixAudition
{
    bool IsAvailable { get; }
    /// <summary>Vrai de PlayTransition jusqu'a Stop, la limite apres le depart du suivant ou la fin du suivant, releve entre les deux players comprise.</summary>
    bool IsPlaying { get; }
    /// <summary>Position dans le fichier precedent (ms), null quand il ne joue pas ou plus.</summary>
    int? PreviousPositionMs { get; }
    /// <summary>Position dans le fichier suivant (ms), null tant qu'il n'est pas parti.</summary>
    int? NextPositionMs { get; }
    /// <summary>Crete lineaire (1 = 0 dBFS) de la transition entendue, par canal : les deux players additionnes ; (0, 0) quand rien ne joue.</summary>
    (float Left, float Right) Peak { get; }
    void PlayTransition(MixAuditionRequest request);
    /// <summary>Arrete toujours les deux players, meme si l'ecoute semblait deja finie ; idempotent.</summary>
    void Stop();
}

/// <summary>
/// Deux players sur le bus PFL : le precedent est charge de PreviousStartMs a son cue-out avec son segue et son fondu ; le suivant est
/// charge a son cue-in avec son fondu d'entree et arme sur le precedent : le thread audio le demarre a l'echantillon exact du segue,
/// exactement comme l'automation. Aucun timer pour l'enchainement, aucune derive.
/// Une surveillance interne (minuteur de 40 ms, independant de l'interface) applique l'arret StopAfterNextMs apres le depart du suivant et
/// constate la fin de l'ecoute : avant elle, la limite n'etait verifiee que lorsque l'editeur lisait la position du suivant, et l'editeur
/// cessait de la lire des que la releve entre les deux players le faisait croire a l'arret ; le suivant jouait alors jusqu'a sa fin,
/// meme fenetre fermee. Stop et Dispose sont idempotents et sans danger depuis n'importe quel thread.
/// </summary>
public sealed class MixAuditioner : IMixAudition, IDisposable
{
    /// <summary>Periode de la surveillance interne : l'arret tombe au plus 40 ms apres la limite.</summary>
    internal const int WatchPeriodMs = 40;

    private readonly AudioEngine _audio;
    private readonly MixBus _pfl;
    private readonly object _gate = new();
    private readonly Timer _watch;
    private Player? _previous;
    private Player? _next;
    private int _previousStartMs;
    private int _nextStartMs;
    private volatile int _stopAfterMs;
    // PlayTransition demande ; retombe sur Stop, sur la limite apres le depart du suivant et a la fin naturelle de l'ecoute.
    private volatile bool _active;
    private bool _disposed;

    public MixAuditioner(AudioEngine audio, MixBus pflBus)
    {
        _audio = audio;
        _pfl = pflBus;
        _watch = new Timer(_ => Watch(), null, Timeout.Infinite, Timeout.Infinite);
    }

    public bool IsAvailable => true;

    /// <summary>
    /// Vrai tant que l'ecoute est demandee et qu'il reste quelque chose a entendre : precedent en ouverture ou en lecture, suivant en lecture,
    /// ou suivant en attente de son depart alors que le segue du precedent est passe (la releve : le precedent vient de finir, le thread audio
    /// n'a pas encore rendu le premier bloc du suivant, ou le suivant finit de s'ouvrir).
    /// </summary>
    public bool IsPlaying => _active && Sounding();

    public int? PreviousPositionMs => _active && _previous is { State: PlayerState.Playing } p ? _previousStartMs + (int)p.Position.TotalMilliseconds : null;

    public int? NextPositionMs
    {
        get
        {
            if (!_active || _next is not { State: PlayerState.Playing } n) return null;
            int pos = (int)n.Position.TotalMilliseconds;
            if (LimitReached(n)) { Stop(); return null; }
            return _nextStartMs + pos;
        }
    }

    /// <summary>
    /// Crete du bus PFL pendant l'ecoute : la somme des deux players telle qu'on l'entend au casque (une saturation pendant le chevauchement
    /// se voit, la ou la plus forte des deux cretes la cacherait) ; (0, 0) hors ecoute.
    /// </summary>
    public (float Left, float Right) Peak => IsPlaying ? (_pfl.PeakLeft, _pfl.PeakRight) : (0f, 0f);

    public void PlayTransition(MixAuditionRequest r)
    {
        lock (_gate)
        {
            if (_disposed) return; // poste en cours de fermeture : plus de pre-ecoute
            _previous ??= _audio.CreatePlayer(_pfl);
            _next ??= _audio.CreatePlayer(_pfl);
            _previous.ArmNext(null);
            _previous.Stop();
            _next.Stop();
            _previousStartMs = Math.Max(0, r.PreviousStartMs);
            _nextStartMs = Math.Max(0, r.NextCueInMs);
            _stopAfterMs = r.StopAfterNextMs;

            var prevItem = new PlayerItem(r.PreviousPath, TimeSpan.FromMilliseconds(_previousStartMs),
                r.PreviousCueOutMs > _previousStartMs ? TimeSpan.FromMilliseconds(r.PreviousCueOutMs) : null,
                TimeSpan.FromMilliseconds(Math.Max(_previousStartMs, r.PreviousSegueMs)),
                TimeSpan.FromMilliseconds(Math.Max(0, r.PreviousFadeOutMs)), r.PreviousGainDb);
            var nextItem = new PlayerItem(r.NextPath, TimeSpan.FromMilliseconds(_nextStartMs),
                r.NextCueOutMs is { } nco && nco > _nextStartMs ? TimeSpan.FromMilliseconds(nco) : null,
                null, TimeSpan.Zero, r.NextGainDb);

            _next.Load(nextItem);
            if (r.NextFadeInMs > 0) _next.SetStartFadeIn(TimeSpan.FromMilliseconds(r.NextFadeInMs));
            _previous.Load(prevItem);
            _previous.ArmNext(_next);
            _previous.Play();
            _active = true;
            _watch.Change(WatchPeriodMs, WatchPeriodMs);
        }
    }

    public void Stop()
    {
        lock (_gate)
        {
            if (_disposed) return;
            Halt();
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            Halt();
            _disposed = true;
            _watch.Dispose();
            if (_previous is { } previous) _audio.ReleasePlayer(previous, _pfl);
            if (_next is { } next) _audio.ReleasePlayer(next, _pfl);
        }
    }

    /// <summary>Tic de la surveillance (pool de threads) : limite apres le depart du suivant, ou plus rien a entendre.</summary>
    private void Watch()
    {
        lock (_gate)
        {
            if (_disposed || !_active) return;
            if ((_next is { State: PlayerState.Playing } n && LimitReached(n)) || !Sounding()) Halt();
        }
    }

    private bool LimitReached(Player next) => _stopAfterMs > 0 && next.Position.TotalMilliseconds >= _stopAfterMs;

    /// <summary>
    /// Il reste quelque chose a entendre. Un precedent fini avant son segue (fichier plus court que prevu) ou illisible ne fera jamais
    /// partir le suivant : l'ecoute est finie, meme si le suivant attend encore, pret.
    /// </summary>
    private bool Sounding()
    {
        var prev = _previous;
        var next = _next;
        if (prev is null || next is null) return false;
        var ns = next.State;
        if (ns == PlayerState.Playing) return true;
        var ps = prev.State;
        if (ps is PlayerState.Loading or PlayerState.Ready or PlayerState.Playing) return true;
        return ps == PlayerState.Ended && (ns is PlayerState.Loading or PlayerState.Ready) && SegueReached(prev);
    }

    /// <summary>Le precedent a joue jusqu'a son segue : le thread audio a donc demande le depart du suivant.</summary>
    private static bool SegueReached(Player prev)
        => prev.SegueAt is { } segue && prev.CurrentItem is { } item && prev.Position + item.CueIn >= segue;

    /// <summary>Desarme puis arrete les deux players et la surveillance. Appele sous le verrou.</summary>
    private void Halt()
    {
        _active = false;
        _watch.Change(Timeout.Infinite, Timeout.Infinite);
        _previous?.ArmNext(null);
        Quiet(_previous);
        Quiet(_next);
    }

    /// <summary>File de commandes saturee = thread audio arrete : plus rien ne sonne, et une fermeture ne doit pas echouer pour autant.</summary>
    private static void Quiet(Player? p)
    {
        try { p?.Stop(); } catch (InvalidOperationException) { }
    }
}
