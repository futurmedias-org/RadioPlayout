using System.Runtime.InteropServices;

namespace Radio.Audio.Events;

public enum AudioEventKind : int
{
    None = 0,
    PlayerStarted = 1,        // Data = latence commande->rendu en ticks Stopwatch
    PlayerStopped = 2,
    PlayerEnded = 3,          // fin naturelle (cue-out ou EOF)
    SegueReached = 4,         // point de mix atteint, le suivant (si arme) a demarre
    FadeCompleted = 5,
    Underrun = 6,             // le ring du player etait vide alors que le decodeur n'a pas fini
    DecodeError = 7,          // fichier corrompu / introuvable : le player passe en Error
    CallbackOverrun = 8,      // le rendu a depasse la duree du tampon
    OutputStarted = 9,
    OutputStopped = 10,
    OutputFailed = 11,
    DspFault = 12,            // un etage DSP a leve : la chaine est contournee, le son passe brut
}

/// <summary>
/// Evenement emis depuis le thread audio. Struct blittable de taille fixe :
/// il transite par un ring buffer pre-alloue, puis est republie par le pump vers un Channel&lt;T&gt;.
/// </summary>
[StructLayout(LayoutKind.Sequential)]
public readonly struct AudioEvent
{
    public readonly AudioEventKind Kind;
    public readonly int PlayerId;
    public readonly long FramePosition;
    public readonly long TimestampTicks; // Stopwatch.GetTimestamp()
    public readonly long Data;

    public AudioEvent(AudioEventKind kind, int playerId, long framePosition, long timestampTicks, long data = 0)
    {
        Kind = kind;
        PlayerId = playerId;
        FramePosition = framePosition;
        TimestampTicks = timestampTicks;
        Data = data;
    }

    public override string ToString() => $"{Kind} player={PlayerId} frame={FramePosition} data={Data}";
}
