using CommunityToolkit.Mvvm.ComponentModel;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Ce que dessine la ligne de temps du voice track pendant un element (complement ADR-0014 du 2026-10-01), en millisecondes sur un axe compte
/// depuis le debut (cue-in) de l'element : l'element (son onde, sa fin d'intro, son enchainement, la zone ou il baisse sous la voix) et la voix
/// (colonne 0 de la prise a <see cref="VoiceStartMs"/>, partie gardee <see cref="VoiceTrimInMs"/>..<see cref="VoiceTrimOutMs"/>). Avant la
/// prise, <see cref="CursorMs"/> marque ou la voix commencera. Rempli par le ViewModel, lu par le controle ; sans dependance a un framework d'interface.
/// </summary>
public sealed partial class VoiceOverTimelineModel : ObservableObject
{
    public const int MinViewMs = 30_000;
    public const int ViewMarginMs = 8_000;

    [ObservableProperty] private int _viewStartMs;
    [ObservableProperty] private int _viewLengthMs = MinViewMs;

    // Piste 1 : l'element
    [ObservableProperty] private string _hostLabel = "Élément";
    [ObservableProperty] private byte[]? _hostPeaks;
    [ObservableProperty] private int _hostMsPerColumn = 20;
    [ObservableProperty] private int _hostCueInMs;
    [ObservableProperty] private int _hostCueOutMs;
    /// <summary>Depart du suivant (ms fichier) : au-dela, la voix continue seule sur le suivant.</summary>
    [ObservableProperty] private int _hostNextStartMs;
    [ObservableProperty] private int? _hostIntroEndMs;

    // Piste 2 : la voix
    [ObservableProperty] private string _voiceLabel = "Voix";
    [ObservableProperty] private byte[]? _voicePeaks;
    [ObservableProperty] private int _voiceColumns;
    [ObservableProperty] private int _voiceMsPerColumn = 20;
    [ObservableProperty] private byte[]? _voiceGate;
    [ObservableProperty] private int _voiceVersion;
    /// <summary>Axe de la colonne 0 de la prise (debut audible moins le rognage de tete) ; null sans prise.</summary>
    [ObservableProperty] private int? _voiceStartMs;
    [ObservableProperty] private int _voiceLengthMs;
    [ObservableProperty] private int _voiceTrimInMs;
    [ObservableProperty] private int _voiceTrimOutMs;
    [ObservableProperty] private bool _isRecordingLive;

    // Calage, son, tete de lecture
    /// <summary>Ou commencera la voix (axe) tant qu'il n'y a pas de prise.</summary>
    [ObservableProperty] private int _cursorMs;
    /// <summary>Gain lineaire de l'element sous la voix (1 = pas de baisse).</summary>
    [ObservableProperty] private double _duckGain = 1;
    [ObservableProperty] private int _duckDownMs;
    [ObservableProperty] private int _duckUpMs;
    [ObservableProperty] private int? _playheadMs;
    [ObservableProperty] private bool _canMoveVoice;
    [ObservableProperty] private bool _isVoiceSelected;

    public int ViewEndMs => ViewStartMs + ViewLengthMs;
    public int HostFileMs(int axisMs) => axisMs + HostCueInMs;
    public int HostAxisMs(int fileMs) => fileMs - HostCueInMs;
    /// <summary>Duree d'antenne de l'element (axe du depart du suivant).</summary>
    public int HostAirMs => Math.Max(0, HostNextStartMs - HostCueInMs);
    public int HostEndAxisMs => Math.Max(0, HostCueOutMs - HostCueInMs);
    /// <summary>Debut et fin audibles de la voix sur l'axe ; null sans prise.</summary>
    public int? VoiceAudibleStartMs => VoiceStartMs is { } s ? s + VoiceTrimInMs : null;
    public int? VoiceAudibleEndMs => VoiceStartMs is { } s ? s + VoiceTrimOutMs : null;
    public bool HasVoice => VoiceStartMs is not null && VoiceColumns > 0;

    /// <summary>
    /// Gain de l'element a l'instant <paramref name="axisMs"/> (enveloppe de baisse dessinee) : 1 hors de la voix, descente en S sur
    /// <see cref="DuckDownMs"/> avant le debut audible, <see cref="DuckGain"/> pendant, remontee sur <see cref="DuckUpMs"/> apres la fin.
    /// Meme forme que le moteur (smoothstep). Sans prise (ou pendant la prise) la baisse n'est pas dessinee.
    /// </summary>
    public double DuckAt(int axisMs)
    {
        if (VoiceAudibleStartMs is not { } start || VoiceAudibleEndMs is not { } end || DuckGain >= 1 || IsRecordingLive) return 1;
        double g = Math.Clamp(DuckGain, 0, 1);
        if (axisMs >= start && axisMs <= end) return g;
        if (axisMs < start)
        {
            int from = start - Math.Max(0, DuckDownMs);
            if (axisMs <= from || DuckDownMs <= 0) return 1;
            double t = (axisMs - from) / (double)DuckDownMs;
            return 1 + (g - 1) * Smooth(t);
        }
        int to = end + Math.Max(0, DuckUpMs);
        if (axisMs >= to || DuckUpMs <= 0) return 1;
        double u = (axisMs - end) / (double)DuckUpMs;
        return g + (1 - g) * Smooth(u);
    }

    private static double Smooth(double t) { t = Math.Clamp(t, 0, 1); return t * t * (3 - 2 * t); }

    /// <summary>
    /// Fenetre visible autour d'une voix (ou du curseur) : de <see cref="ViewMarginMs"/> avant la descente a la meme marge apres la remontee,
    /// au moins <see cref="MinViewMs"/>, jamais avant le debut de l'element ; la fin peut deborder (voix plus longue que l'element).
    /// </summary>
    public void FitAround(int startAxisMs, int lengthMs)
    {
        int from = startAxisMs - Math.Max(0, DuckDownMs) - ViewMarginMs;
        int to = startAxisMs + Math.Max(0, lengthMs) + Math.Max(0, DuckUpMs) + ViewMarginMs;
        int len = Math.Max(MinViewMs, to - from);
        if (to - from < MinViewMs) from = startAxisMs + lengthMs / 2 - len / 2;
        from = Math.Max(0, from);
        ViewStartMs = from;
        ViewLengthMs = len;
    }

    /// <summary>La tete de lecture sort de la fenetre (ecoute, prise) : la fenetre glisse pour la garder au premier tiers.</summary>
    public void Follow(int axisMs)
    {
        if (axisMs >= ViewStartMs && axisMs <= ViewEndMs - ViewLengthMs / 6) return;
        ViewStartMs = Math.Max(0, axisMs - ViewLengthMs / 3);
    }
}
