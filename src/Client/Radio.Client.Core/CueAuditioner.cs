using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Players;

namespace Radio.Client.Core;

/// <summary>
/// Pre-ecoute de l'editeur de cue sur un bus PFL : un player dedie, un extrait a la fois.
/// Le bus PFL est une sortie distincte (casque) : rien de ce qui est joue ici ne part a l'antenne.
/// Stop et Dispose sont idempotents et peuvent etre appeles de n'importe quel thread (fermeture de fenetre, sortie du poste).
/// </summary>
public sealed class CueAuditioner : ICueAudition, IDisposable
{
    private readonly AudioEngine _audio;
    private readonly MixBus _pfl;
    private readonly object _gate = new();
    private Player? _player;
    private int _startMs;
    private volatile bool _armed; // Play() demande et pas de Stop depuis (le thread audio peut ne pas avoir encore confirme le depart : chargement, pret)
    private bool _disposed;

    public CueAuditioner(AudioEngine audio, MixBus pflBus)
    {
        _audio = audio;
        _pfl = pflBus;
    }

    public bool IsAvailable => true;

    /// <summary>
    /// Vrai des Play() et tant que la lecture n'est pas finie : pendant l'ouverture du fichier le player est encore Loading / Ready ; sans cela
    /// l'editeur de cue croyait la lecture arretee au premier tic (tete de lecture figee, Espace relancait au lieu de mettre en pause).
    /// </summary>
    public bool IsPlaying => _player is { } p && (p.State == PlayerState.Playing || (_armed && p.State is PlayerState.Loading or PlayerState.Ready));
    public int PositionMs => _player is null ? 0 : _startMs + (int)_player.Position.TotalMilliseconds;

    /// <summary>
    /// Crete du player de pre-ecoute (avant le bus : ce que joue l'editeur, pas les autres sources du casque) ; (0, 0) hors lecture, en
    /// pause et des Stop (sans attendre que le thread audio ait traite l'arret).
    /// </summary>
    public (float Left, float Right) Peak => _armed && _player is { State: PlayerState.Playing, IsPaused: false } p ? (p.PeakLeft, p.PeakRight) : (0f, 0f);

    public void Play(string path, int startMs, int? endMs, float gainDb)
    {
        lock (_gate)
        {
            if (_disposed) return; // poste en cours de fermeture : plus de pre-ecoute
            _player ??= _audio.CreatePlayer(_pfl);
            _startMs = Math.Max(0, startMs);
            var item = new PlayerItem(path, TimeSpan.FromMilliseconds(_startMs),
                endMs is { } e && e > _startMs ? TimeSpan.FromMilliseconds(e) : null,
                null, TimeSpan.Zero, gainDb);
            _armed = true;
            _player.Load(item);
            _player.Play();
        }
    }

    /// <summary>Arrete toujours, que la lecture ait ete vue ou non (fermeture de l'editeur, Echap) : sans effet si rien ne joue.</summary>
    public void Stop()
    {
        lock (_gate)
        {
            _armed = false;
            if (_player is null) return;
            // File de commandes saturee = thread audio arrete : plus rien ne sonne, la fermeture ne doit pas echouer pour autant.
            try { _player.Stop(); } catch (InvalidOperationException) { }
        }
    }

    public void Dispose()
    {
        lock (_gate)
        {
            if (_disposed) return;
            _disposed = true;
        }
        Stop();
        if (_player is { } player) _audio.ReleasePlayer(player, _pfl);
    }
}
