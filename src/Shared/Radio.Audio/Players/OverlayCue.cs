using Radio.Audio.Fades;

namespace Radio.Audio.Players;

/// <summary>
/// Voix posee sur un element et baisse de son de cet element, declenchees par la position de lecture de l'element, a l'echantillon pres
/// (complement ADR-0014 du 2026-10-01, voice track libre). Positions en frames depuis le depart de la lecture de l'element (cue-in, ou
/// point de reprise) :
///  - de <see cref="DuckStartFrame"/> a <see cref="VoiceStartFrame"/> l'element descend vers <see cref="DuckGain"/> (rampe en S) ;
///  - a <see cref="VoiceStartFrame"/> le player <see cref="Voice"/> demarre (meme bus, comme un segue) ; null = baisse seule (fin du
///    precedent ou debut du suivant sous un voice track pose avant / apres) ;
///  - a <see cref="DuckEndFrame"/> l'element remonte a l'unite en <see cref="UpFrames"/>, ou s'eteint (<see cref="ReleaseToSilence"/> :
///    le player se termine comme a la fin d'un fondu ; armee par <see cref="Player.ArmDuck"/>, une telle baisse remplace le fondu de segue
///    de l'element, qui reste sous la voix au lieu de fondre).
/// Objet immuable construit hors du thread audio et publie par reference (<see cref="Player.ArmOverlay"/>, <see cref="Player.ArmDuck"/>) :
/// le thread audio ne fait que le lire, sans allocation ni verrou.
/// </summary>
public sealed class OverlayCue
{
    public OverlayCue(Player? voice, long voiceStartFrame, long voiceFrames, float duckGain, int downFrames, int upFrames, bool releaseToSilence = false)
    {
        Voice = voice;
        VoiceStartFrame = voiceStartFrame;
        VoiceFrames = Math.Max(0, voiceFrames);
        DuckGain = float.IsFinite(duckGain) ? Math.Clamp(duckGain, 0f, 1f) : 1f;
        DownFrames = Math.Max(0, downFrames);
        UpFrames = Math.Max(0, upFrames);
        ReleaseToSilence = releaseToSilence;
    }

    public Player? Voice { get; }
    public long VoiceStartFrame { get; }
    public long VoiceFrames { get; }
    public float DuckGain { get; }
    public int DownFrames { get; }
    public int UpFrames { get; }
    public bool ReleaseToSilence { get; }
    public long DuckStartFrame => VoiceStartFrame - DownFrames;
    public long DuckEndFrame => VoiceStartFrame + VoiceFrames;

    /// <summary>Meme chose en temps : <paramref name="voiceStart"/> depuis le depart de la lecture, baisse en dB (0 = aucune).</summary>
    public static OverlayCue FromTimes(AudioFormat format, Player? voice, TimeSpan voiceStart, TimeSpan voiceLength, double duckDb, TimeSpan down, TimeSpan up, bool releaseToSilence = false)
        => new(voice, format.FramesFromDuration(voiceStart), format.FramesFromDuration(voiceLength), FadeShapes.DbToLinear((float)Math.Min(0, duckDb)),
            (int)format.FramesFromDuration(down), (int)format.FramesFromDuration(up), releaseToSilence);
}
