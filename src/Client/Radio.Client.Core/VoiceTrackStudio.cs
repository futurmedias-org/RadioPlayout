using Radio.Automation;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Crete reelle du signal traite depuis le dernier appel (0..1 lineaire), remise a zero a chaque lecture : la piste VOIX de la
/// fenetre de voice tracking se dessine a chaque tic d'interface sans rater une crete entre deux tics. Implementee par
/// <see cref="VoiceTrackAudio"/> (micro reel) et par la session de demonstration.
/// </summary>
public interface IVoiceTrackLiveWave
{
    float TakePeak();
}

/// <summary>
/// Ce que la fenetre demande a entendre apres la prise : le resultat comme il passera a l'antenne, depuis <see cref="LeadInMs"/> avant
/// le debut de la voix (fin de A avec son enchainement revise et son fondu, puis la voix, puis B lance au segue du VT). Previous et
/// Next suivent le plan (null quand la voix se pose sur un seul element). StopAfterNextMs : arret automatique tant de ms apres le
/// depart de B (0 = jusqu'a la fin de B).
/// </summary>
public sealed record VoiceTrackReplayRequest(PlaylistEntry? Previous, CuePointsDto? PreviousCues, PlaylistEntry VoiceTrack, PlaylistEntry? Next, int LeadInMs = 3000, int StopAfterNextMs = 15_000);

/// <summary>
/// Reecoute du resultat d'une prise sur le bus d'ecoute : trois players chaines par le segue (A arme la voix, la voix arme B), a
/// l'echantillon pres, comme l'automation. Positions en ms dans chaque fichier, null quand le fichier ne joue pas (encore ou plus).
/// </summary>
public interface IVoiceTrackReplay
{
    bool IsReplaying { get; }
    int? PreviousPositionMs { get; }
    int? VoicePositionMs { get; }
    int? NextPositionMs { get; }
    void PlayResult(VoiceTrackReplayRequest request);
    void StopReplay();
}

/// <summary>
/// Reecoute d'une voix posee pendant un element (complement ADR-0014 du 2026-10-01) : l'hote depuis <c>leadInMs</c> avant la voix, la voix armee
/// sur lui a l'echantillon pres et l'hote baisse dessous, par le mecanisme de l'antenne (<c>OverlayCue</c>) sur le bus d'ecoute. Positions en ms
/// dans chaque fichier, null quand il ne joue pas.
/// </summary>
public interface IVoiceOverReplay
{
    bool IsReplaying { get; }
    int? HostReplayPositionMs { get; }
    int? VoiceReplayPositionMs { get; }
    void PlayOverlay(PlaylistEntry host, VoiceOverlayDto overlay, int leadInMs);
    void StopReplay();
}
