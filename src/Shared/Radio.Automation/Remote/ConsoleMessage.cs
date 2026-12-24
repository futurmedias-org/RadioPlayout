using System.Globalization;

namespace Radio.Automation.Remote;

/// <summary>
/// Message decode du RM2200D (protocole releve sur la capture du 2026-09-24, ADR-0038). La charge utile commence par son type :
/// 0x50 mesureurs (14 octets, ~25/s), 0x47 touche (4 octets : identifiant 16 bits, 01 appuyee / 00 relachee), 0xC9 etat d'une tranche
/// (6 octets : fader, etat 16 bits — 0x2000 voie ON, 0x4000 fader ouvert —, drapeaux), 0xC8 valeur d'un fader (6 octets, sens inconnu) ;
/// tout autre type est conserve brut. <see cref="Parse"/> accepte la trame avec ou sans son prefixe FD LEN.
/// </summary>
public abstract record ConsoleMessage(byte Type)
{
    public const byte MetersType = 0x50;
    public const byte KeyType = 0x47;
    public const byte FaderStateType = 0xC9;
    public const byte FaderValueType = 0xC8;

    /// <summary>Phrase francaise pour l'ecran et le journal (« Fader 2 : à l'antenne (ON, ouvert) »).</summary>
    public abstract string Describe();

    public static ConsoleMessage? Parse(ConsoleFrame frame) => Parse(frame.Bytes);

    /// <summary>Decode une trame ; null si elle est vide. Une trame FD LEN … est reconnue a son prefixe (LEN = longueur du reste).</summary>
    public static ConsoleMessage? Parse(ReadOnlySpan<byte> frame)
    {
        if (frame.Length >= 2 && frame[0] == ConsoleFrameReader.DhdStart && frame.Length == frame[1] + 2) frame = frame[2..];
        if (frame.Length == 0) return null;
        byte type = frame[0];
        switch (type)
        {
            case MetersType when frame.Length == 14 && frame[1] == 0 && frame[2] == 0x80 && frame[6] == 0x80 && frame[10] == 0x80:
                return new ConsoleMeters(High12(frame, 3), Low12(frame, 3), High12(frame, 7), Low12(frame, 7), High12(frame, 11), Low12(frame, 11));
            case KeyType when frame.Length == 4:
                return new ConsoleKey((ushort)((frame[1] << 8) | frame[2]), frame[3] != 0);
            case FaderStateType when frame.Length == 6 && frame[1] != 0:
                return new ConsoleFaderState(frame[1], (ushort)((frame[2] << 8) | frame[3]), (ushort)((frame[4] << 8) | frame[5]));
            case FaderValueType when frame.Length == 6 && frame[1] != 0:
                return new ConsoleFaderValue(frame[1], (ushort)((frame[2] << 8) | frame[3]), (ushort)((frame[4] << 8) | frame[5]));
            default:
                return new ConsoleUnknown(type, frame.ToArray());
        }
    }

    /// <summary>12 bits hauts de trois octets « LL LR RR ».</summary>
    private static ushort High12(ReadOnlySpan<byte> b, int at) => (ushort)((b[at] << 4) | (b[at + 1] >> 4));
    /// <summary>12 bits bas de trois octets « LL LR RR ».</summary>
    private static ushort Low12(ReadOnlySpan<byte> b, int at) => (ushort)(((b[at + 1] & 0x0F) << 8) | b[at + 2]);

    internal static string Hex3(int value) => value.ToString("X3", CultureInfo.InvariantCulture);
    internal static string Hex4(int value) => value.ToString("X4", CultureInfo.InvariantCulture);
}

/// <summary>
/// Mesureurs (type 0x50) : trois paires gauche / droite sur 12 bits, envoyees en continu (~25 par seconde). Repos 0xBA6 (2982) ; avec du
/// signal, jusqu'a ~0xD2A observe. Echelle inconnue : la valeur brute fait foi, <see cref="Percent"/> donne une proportion bornee entre
/// <see cref="Rest"/> (0 %) et <see cref="Full"/> (100 %).
/// </summary>
public sealed record ConsoleMeters(ushort Left1, ushort Right1, ushort Left2, ushort Right2, ushort Left3, ushort Right3) : ConsoleMessage(MetersType)
{
    public const int Rest = 0xBA6;
    public const int Full = 0xE00;

    /// <summary>Les trois paires, dans l'ordre du message.</summary>
    public IReadOnlyList<(ushort Left, ushort Right)> Pairs => new[] { (Left1, Right1), (Left2, Right2), (Left3, Right3) };

    /// <summary>Proportion 0..100 entre le repos (0xBA6) et 0xE00, bornee.</summary>
    public static double Percent(int value) => Math.Clamp((value - Rest) * 100.0 / (Full - Rest), 0, 100);

    /// <summary>« BDD/BDD · BA6/BA6 · BA6/BA6 ».</summary>
    public string Values => $"{Hex3(Left1)}/{Hex3(Right1)} · {Hex3(Left2)}/{Hex3(Right2)} · {Hex3(Left3)}/{Hex3(Right3)}";

    public override string Describe() => "Mesureurs : " + Values;
}

/// <summary>
/// Touche (type 0x47) : identifiant 16 bits et etat (appuyee / relachee). Les tranches de faders portent dix identifiants chacune, quatre
/// tranches par module, 296 identifiants par module : la touche ON du fader n vaut 5 + 296·((n−1) div 4) + 10·((n−1) mod 4)
/// (fader 1 → 0x0005, 2 → 0x000F, 5 → 0x012D, 16 → 0x039B). Les autres touches d'une tranche (decalage 0..9 sauf 5) ne sont pas
/// identifiees ; un identifiant hors des tranches est une touche de la section centrale.
/// </summary>
public sealed record ConsoleKey(ushort Id, bool Pressed) : ConsoleMessage(KeyType)
{
    public const int KeysPerStrip = 10;
    public const int IdsPerModule = 296;
    public const int StripsPerModule = 4;
    public const int OnKeyOffset = 5;
    public const int FaderCount = 16;

    /// <summary>Numero de fader (1..16) quand la touche appartient a une tranche ; null pour la section centrale.</summary>
    public int? Fader => StripOf(Id)?.Fader;
    /// <summary>Position de la touche dans sa tranche (0..9 ; 5 = ON) ; null pour la section centrale.</summary>
    public int? KeyOffset => StripOf(Id)?.Offset;
    public bool IsOnKey => KeyOffset == OnKeyOffset;

    /// <summary>Identifiant de la touche ON du fader <paramref name="fader"/> (1..16).</summary>
    public static ushort OnKeyId(int fader)
    {
        if (fader is < 1 or > FaderCount) throw new ArgumentOutOfRangeException(nameof(fader), fader, "Fader entre 1 et 16");
        int index = fader - 1;
        return (ushort)(OnKeyOffset + IdsPerModule * (index / StripsPerModule) + KeysPerStrip * (index % StripsPerModule));
    }

    /// <summary>Tranche (fader 1..16) et decalage (0..9) d'un identifiant de touche ; null hors des tranches.</summary>
    public static (int Fader, int Offset)? StripOf(ushort id)
    {
        for (int module = 0; module < FaderCount / StripsPerModule; module++)
        {
            for (int strip = 0; strip < StripsPerModule; strip++)
            {
                int offset = id - IdsPerModule * module - KeysPerStrip * strip;
                if (offset is >= 0 and < KeysPerStrip) return (module * StripsPerModule + strip + 1, offset);
            }
        }
        return null;
    }

    /// <summary>« Touche ON du fader 2 », « Touche 3 du fader 2 », « Touche 0x0123 ».</summary>
    public string Name => StripOf(Id) is { } strip
        ? strip.Offset == OnKeyOffset ? $"Touche ON du fader {strip.Fader}" : $"Touche {strip.Offset} du fader {strip.Fader}"
        : $"Touche 0x{Hex4(Id)}";

    public override string Describe() => Name + (Pressed ? " appuyée" : " relâchée");
}

/// <summary>
/// Etat d'une tranche (type 0xC9), envoye a chaque changement : voie ON (bit 0x2000 de l'etat, la touche ON est allumee) et fader ouvert
/// (bit 0x4000, signal a l'antenne ; toujours vu avec 0x2000). Les 12 bits bas de l'etat et les drapeaux sont une configuration constante
/// par fader (0x028 / 0x000C sur la plupart).
/// </summary>
public sealed record ConsoleFaderState(int Fader, ushort State, ushort Flags) : ConsoleMessage(FaderStateType)
{
    public const ushort OnBit = 0x2000;
    public const ushort OnAirBit = 0x4000;

    /// <summary>La voie est ON (touche ON allumee), fader ouvert ou non.</summary>
    public bool IsOn => (State & OnBit) != 0;
    /// <summary>Fader ouvert et voie ON : le signal est a l'antenne.</summary>
    public bool IsOnAir => (State & OnAirBit) != 0;

    /// <summary>« à l'antenne (ON, ouvert) », « ON, fermé », « OFF ».</summary>
    public string StateText => IsOnAir && IsOn ? "à l'antenne (ON, ouvert)" : IsOn ? "ON, fermé" : IsOnAir ? "ouvert, OFF" : "OFF";

    /// <summary>Forme courte pour un statut (« à l'antenne », « ON, fermé », « OFF »).</summary>
    public string ShortStateText => IsOnAir && IsOn ? "à l'antenne" : StateText;

    public override string Describe() => $"Fader {Fader} : {StateText}";
}

/// <summary>Valeur d'un fader (type 0xC8), vue repetee ~25 fois par seconde pour le fader 2 (0x344, X = 0x12) : sens inconnu, informatif seulement.</summary>
public sealed record ConsoleFaderValue(int Fader, ushort Value, ushort Extra) : ConsoleMessage(FaderValueType)
{
    public override string Describe() => $"Fader {Fader} : valeur 0x{Value.ToString("X3", CultureInfo.InvariantCulture)} (message C8)";
}

/// <summary>Type non identifie : la charge utile entiere (type compris) est conservee telle quelle.</summary>
public sealed record ConsoleUnknown(byte Type, byte[] Payload) : ConsoleMessage(Type)
{
    public override string Describe() => $"Message 0x{Type.ToString("X2", CultureInfo.InvariantCulture)} ({Payload.Length} octets) : {ConsoleHex.Format(Payload)}";
}
