using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>Acces aux marqueurs d'un element pour l'editeur de cue. Implemente par l'API (jalon 11) ou en memoire (tests, demo).</summary>
public interface ICueStore
{
    Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default);
    Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default);

    /// <summary>
    /// Marqueur « aucun » (contrat 1.37) : null quand le magasin sait l'enregistrer ; sinon la phrase qui dit pourquoi « Supprimer » n'est
    /// pas offert (serveur trop ancien : il ignorerait le drapeau et remettrait l'automatique).
    /// </summary>
    string? NoneUnavailableReason => null;
}

/// <summary>Pre-ecoute (PFL) pour l'editeur de cue : lecture d'un extrait sur le bus casque, jamais a l'antenne.</summary>
public interface ICueAudition
{
    /// <summary>Joue [startMs, endMs[ du fichier (endMs null = jusqu'a la fin). Remplace la lecture en cours.</summary>
    void Play(string path, int startMs, int? endMs, float gainDb);
    void Stop();
    bool IsPlaying { get; }
    /// <summary>Position courante dans le fichier, en ms (startMs + position lue).</summary>
    int PositionMs { get; }
    bool IsAvailable { get; }
    /// <summary>Crete lineaire (1 = 0 dBFS) du dernier bloc joue par la pre-ecoute, par canal ; (0, 0) quand rien ne joue. Lue par le vumetre de l'editeur.</summary>
    (float Left, float Right) Peak { get; }
}
