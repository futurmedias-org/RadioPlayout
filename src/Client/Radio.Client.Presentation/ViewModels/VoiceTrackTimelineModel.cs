using CommunityToolkit.Mvvm.ComponentModel;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Poignees du resultat : le debut de la voix (par rapport a A) et le depart de B (par rapport a la voix).</summary>
public enum VoiceTrackHandle { Voice, Next }

/// <summary>Glisser d'une poignee : nouvelle abscisse (ms sur l'axe de la ligne de temps) du debut du bloc deplace.</summary>
public sealed record VoiceTrackHandleMove(VoiceTrackHandle Handle, int AxisMs);

/// <summary>
/// Ce que la ligne de temps dessine, en millisecondes sur un axe commun aux trois pistes (« l'axe ») : la fin de A (son fichier decale
/// de <see cref="PreviousOffsetMs"/> : axe = ms fichier − decalage), la voix (colonne 0 de l'historique a <see cref="VoiceStartMs"/>),
/// le debut de B (son cue-in pose a <see cref="NextStartMs"/>, ou en fantome a <see cref="NextGhostMs"/> tant qu'il n'est pas lance).
/// Rempli par le ViewModel a chaque tic, lu par le controle ; sans dependance a un framework d'interface pour etre teste tel quel.
/// </summary>
public sealed partial class VoiceTrackTimelineModel : ObservableObject
{
    // Fenetre visible sur l'axe et origine ecrite de la regle (« 0 » = l'enchainement de A, ou le debut de la voix sans A)
    [ObservableProperty] private int _viewStartMs = -20_000;
    [ObservableProperty] private int _viewLengthMs = 45_000;
    [ObservableProperty] private int _rulerZeroMs;

    // Piste 1 : A — fin
    [ObservableProperty] private bool _hasPrevious;
    [ObservableProperty] private string _previousLabel = "A — fin";
    [ObservableProperty] private byte[]? _previousPeaks;
    [ObservableProperty] private int _previousMsPerColumn = 20;
    [ObservableProperty] private int _previousDurationMs;
    [ObservableProperty] private int _previousOffsetMs;
    [ObservableProperty] private int _previousCueInMs;
    [ObservableProperty] private int _previousCueOutMs;
    /// <summary>Enchainement d'origine de A (ms fichier) : marqueur « enchaînement ».</summary>
    [ObservableProperty] private int _previousSegueMs;
    /// <summary>Ou A baisse sous la voix (ms fichier : l'enchainement revise) ; null tant que la voix n'a pas commence.</summary>
    [ObservableProperty] private int? _previousFadeStartMs;
    [ObservableProperty] private int _previousFadeMs = 2000;

    // Piste 2 : VOIX
    [ObservableProperty] private string _voiceLabel = "Voix";
    [ObservableProperty] private byte[]? _voicePeaks;
    [ObservableProperty] private int _voiceColumns;
    [ObservableProperty] private int _voiceMsPerColumn = 20;
    [ObservableProperty] private byte[]? _voiceGate;
    [ObservableProperty] private int _voiceVersion;
    /// <summary>Axe de la colonne 0 de la prise ; null tant que rien n'est enregistre.</summary>
    [ObservableProperty] private int? _voiceStartMs;
    [ObservableProperty] private int _voiceLengthMs;
    /// <summary>Plage gardee apres rognage (ms dans la prise) ; toute la prise avant le STOP.</summary>
    [ObservableProperty] private int _voiceTrimInMs;
    [ObservableProperty] private int _voiceTrimOutMs;
    [ObservableProperty] private bool _isRecordingLive;

    // Piste 3 : B — intro
    [ObservableProperty] private bool _hasNext;
    [ObservableProperty] private string _nextLabel = "B — intro";
    [ObservableProperty] private byte[]? _nextPeaks;
    [ObservableProperty] private int _nextMsPerColumn = 20;
    [ObservableProperty] private int _nextDurationMs;
    /// <summary>Axe ou tombe le cue-in de B une fois lance (ou pose par le plan) ; null avant.</summary>
    [ObservableProperty] private int? _nextStartMs;
    /// <summary>Axe du fantome de B tant qu'il n'est pas lance (suit la tete de lecture pendant la prise).</summary>
    [ObservableProperty] private int? _nextGhostMs;
    [ObservableProperty] private int _nextCueInMs;
    [ObservableProperty] private int? _nextIntroEndMs;
    [ObservableProperty] private int _nextCueOutMs;

    // Tete de lecture unique, ducking, poignees
    [ObservableProperty] private int? _playheadMs;
    [ObservableProperty] private bool _isDucking;
    [ObservableProperty] private bool _canMoveVoice;
    [ObservableProperty] private bool _canMoveNext;
    [ObservableProperty] private VoiceTrackHandle? _selectedHandle;

    /// <summary>Axe → ms dans le fichier de A.</summary>
    public int PreviousFileMs(int axisMs) => axisMs + PreviousOffsetMs;
    /// <summary>ms dans le fichier de A → axe.</summary>
    public int PreviousAxisMs(int fileMs) => fileMs - PreviousOffsetMs;
    /// <summary>Axe de la fin de la voix (debut + longueur), null sans prise.</summary>
    public int? VoiceEndMs => VoiceStartMs is { } s ? s + VoiceLengthMs : null;
    /// <summary>Axe de la fin d'intro de B (posee ou fantome), null sans intro.</summary>
    public int? NextIntroEndAxisMs => NextIntroEndMs is { } i && (NextStartMs ?? NextGhostMs) is { } s ? s + Math.Max(0, i - NextCueInMs) : null;
    public int ViewEndMs => ViewStartMs + ViewLengthMs;
}
