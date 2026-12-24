namespace Radio.Audio.Players;

public enum PlayerState
{
    Empty = 0,
    Loading = 1,
    Ready = 2,
    Playing = 3,
    Ended = 4,     // fin naturelle ou stop
    Error = 5,     // fichier illisible : l'element est a sauter
}

internal enum PlayerCommandKind
{
    Play = 1,
    Stop = 2,
    FadeOut = 3,
    SetGain = 4,
    Pause = 5,
    Resume = 6,
    /// <summary>Rampe de l'enveloppe de baisse (voix posee) : IntArg = frames, FloatArg = gain lineaire vise.</summary>
    RampGain = 7,
}

/// <summary>Commande controle -> thread audio. Struct blittable, transporte par ring buffer.</summary>
internal readonly struct PlayerCommand
{
    public readonly PlayerCommandKind Kind;
    public readonly long IssuedTicks;
    public readonly int IntArg;    // frames de fade, ou curve
    public readonly float FloatArg; // gain lineaire
    public readonly int IntArg2;

    public PlayerCommand(PlayerCommandKind kind, long issuedTicks, int intArg = 0, float floatArg = 0f, int intArg2 = 0)
    {
        Kind = kind;
        IssuedTicks = issuedTicks;
        IntArg = intArg;
        FloatArg = floatArg;
        IntArg2 = intArg2;
    }
}
