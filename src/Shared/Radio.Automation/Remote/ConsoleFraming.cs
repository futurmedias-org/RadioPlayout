using System.Globalization;
using System.Text;

namespace Radio.Automation.Remote;

/// <summary>Decoupage du flux TCP d'une console de studio en trames (ADR-0038).</summary>
public enum ConsoleFraming
{
    /// <summary>
    /// Blocs fixes de 16 octets, comme le tunnel CAN des consoles DHD ([longueur 0..8][0][identifiant x 4][donnees x 8][0][0]) :
    /// un bloc est « plausible » quand l'octet 1 et les octets 14-15 sont nuls ; le lecteur se recale d'un octet a la fois quand le flux
    /// n'est plus aligne. Premiere hypothese (fausse) du RM2200D, conservee pour les anciens fichiers.
    /// </summary>
    Blocks16 = 0,
    /// <summary>Aucun decoupage : chaque lecture TCP est une trame ; les signatures se cherchent comme des motifs dans une fenetre glissante.</summary>
    Raw = 1,
    /// <summary>
    /// Protocole reel du RM2200D (capture du 2026-09-24) : chaque message = FD (debut) + LEN (longueur de la charge utile apres
    /// desechappement) + LEN octets ; un octet de charge utile 0xF8..0xFF est transmis « F8 n » (n = son quartet bas) ; FD n'apparait
    /// jamais dans une charge utile, tout FD est un debut de message. La trame livree = FD LEN charge-utile-desechappee. Choix par defaut.
    /// </summary>
    Dhd = 2,
}

/// <summary>Une trame recue de la console : horodatage UTC, octets, mode de decoupage qui l'a produite.</summary>
public sealed record ConsoleFrame(DateTime Utc, byte[] Bytes, ConsoleFraming Framing)
{
    /// <summary>« 0A 00 11 0E … » (lisible a l'ecran).</summary>
    public string Hex => ConsoleHex.Format(Bytes);
    /// <summary>« 0A00110E… » (cles, fichiers, comparaisons).</summary>
    public string CompactHex => ConsoleHex.Compact(Bytes);
}

/// <summary>Octets en hexadecimal et retour ; tolerant aux espaces, tirets et deux-points a la lecture.</summary>
public static class ConsoleHex
{
    public static string Format(ReadOnlySpan<byte> bytes)
    {
        if (bytes.Length == 0) return "";
        var sb = new StringBuilder(bytes.Length * 3);
        for (int i = 0; i < bytes.Length; i++)
        {
            if (i > 0) sb.Append(' ');
            sb.Append(bytes[i].ToString("X2", CultureInfo.InvariantCulture));
        }
        return sb.ToString();
    }

    public static string Compact(ReadOnlySpan<byte> bytes) => Convert.ToHexString(bytes);

    public static bool TryParse(string? text, out byte[] bytes)
    {
        bytes = Array.Empty<byte>();
        if (string.IsNullOrWhiteSpace(text)) return false;
        var sb = new StringBuilder(text.Length);
        foreach (char c in text)
        {
            if (char.IsWhiteSpace(c) || c == '-' || c == ':' || c == ',') continue;
            if (!Uri.IsHexDigit(c)) return false;
            sb.Append(c);
        }
        if (sb.Length == 0 || sb.Length % 2 != 0) return false;
        bytes = Convert.FromHexString(sb.ToString());
        return true;
    }

    public static byte[] Parse(string text) => TryParse(text, out var b) ? b : throw new FormatException($"Hexadécimal illisible : « {text} »");
}

/// <summary>
/// Assemble les octets recus en trames selon le mode choisi. Sans etat partage : une instance par connexion.
/// DHD : automate debut (FD) → longueur → charge utile avec desechappement, un echappement en attente survivant entre deux Push ;
/// les octets avant un FD sont jetes (un recalage par trou), une longueur nulle ou superieure a <see cref="DhdMaxLength"/> est du bruit,
/// un message coupe par un nouveau FD est abandonne. Jamais de message partiel : <see cref="Drain"/> ne livre rien, <see cref="Flush"/> jette.
/// Blocs de 16 : un bloc plausible en tete est livre tout de suite ; une tete non plausible declenche une recherche de recalage (un
/// decalage de 1 a 15 octets suivi de deux blocs plausibles) ; faute de recalage et avec assez de donnees, le bloc est livre tel quel
/// (tous les blocs n'ont pas forcement les marqueurs). <see cref="Drain"/> livre ce qui attend apres un silence du flux.
/// </summary>
public sealed class ConsoleFrameReader
{
    public const int BlockSize = 16;
    /// <summary>Octet de debut de message du RM2200D.</summary>
    public const byte DhdStart = 0xFD;
    /// <summary>Octet d'echappement : « F8 n » transporte 0xF0 | n (les valeurs 0xF8..0xFF de la charge utile).</summary>
    public const byte DhdEscape = 0xF8;
    /// <summary>Longueur de charge utile au-dela de laquelle un en-tete est tenu pour du bruit (le plus long message vu fait 14 octets).</summary>
    public const int DhdMaxLength = 64;
    /// <summary>Octets necessaires pour juger qu'un flux non plausible en tete n'a simplement pas de marqueurs (trois blocs).</summary>
    private const int DecisionBytes = BlockSize * 3;
    private byte[] _buffer = new byte[4096];
    private int _count;
    // Automate DHD.
    private enum DhdState { WaitStart, WaitLength, Payload }
    private DhdState _dhd = DhdState.WaitStart;
    private readonly byte[] _payload = new byte[DhdMaxLength];
    private int _payloadLength;
    private int _payloadCount;
    private bool _escapePending;
    /// <summary>Octets du message en cours tels que lus sur le fil (FD, LEN, charge utile echappee) : jetes si le message n'aboutit pas.</summary>
    private int _wireCount;

    public ConsoleFrameReader(ConsoleFraming framing) => Framing = framing;

    public ConsoleFraming Framing { get; }
    /// <summary>Nombre de recalages effectues (trous d'octets jetes pour retrouver un debut de message ou l'alignement).</summary>
    public long Resyncs { get; private set; }
    public long DiscardedBytes { get; private set; }
    /// <summary>Octets en attente : d'un bloc complet ou d'une decision (blocs de 16), du reste du message en cours (DHD).</summary>
    public int Buffered => Framing == ConsoleFraming.Dhd ? _wireCount : _count;

    /// <summary>[len 0..8][0][id x4][data x8][0][0] : octet 1 et octets 14-15 nuls, longueur de donnees au plus 8.</summary>
    public static bool IsPlausibleBlock(ReadOnlySpan<byte> block)
        => block.Length == BlockSize && block[1] == 0 && block[14] == 0 && block[15] == 0 && block[0] <= 8;

    /// <summary>Ajoute des octets recus et retourne les trames completes (aucune, une ou plusieurs).</summary>
    public IReadOnlyList<byte[]> Push(ReadOnlySpan<byte> data)
    {
        if (data.Length == 0) return Array.Empty<byte[]>();
        switch (Framing)
        {
            case ConsoleFraming.Raw: return new[] { data.ToArray() };
            case ConsoleFraming.Dhd: return PushDhd(data);
            default:
                Append(data);
                return Extract(force: false);
        }
    }

    /// <summary>Apres un silence du flux : livre les blocs complets en attente meme sans marqueurs (un evenement isole ne doit pas attendre le suivant). Rien en DHD ni en brut.</summary>
    public IReadOnlyList<byte[]> Drain() => Framing == ConsoleFraming.Blocks16 ? Extract(force: true) : Array.Empty<byte[]>();

    /// <summary>Fin de connexion : les blocs complets sont livres, le reste (bloc partiel, message DHD inacheve) est jete.</summary>
    public IReadOnlyList<byte[]> Flush()
    {
        var frames = Drain();
        DiscardedBytes += Framing == ConsoleFraming.Dhd ? _wireCount : _count;
        _count = 0;
        ResetDhd();
        return frames;
    }

    public void Reset()
    {
        _count = 0;
        ResetDhd();
    }

    // ------------------------------------------------------------------ DHD : FD LEN charge utile echappee

    private List<byte[]> PushDhd(ReadOnlySpan<byte> data)
    {
        var frames = new List<byte[]>();
        int hole = 0; // octets jetes d'affilee (un seul recalage par trou)
        foreach (byte b in data)
        {
            if (b == DhdStart)
            {
                // Tout FD est un debut : un message en cours qui n'a pas abouti est abandonne (ses octets sont jetes).
                if (_dhd != DhdState.WaitStart) { hole += _wireCount; ResetDhd(); }
                _dhd = DhdState.WaitLength;
                _wireCount = 1;
                continue;
            }
            switch (_dhd)
            {
                case DhdState.WaitStart:
                    hole++;
                    break;
                case DhdState.WaitLength:
                    if (b == 0 || b > DhdMaxLength) { hole += 2; ResetDhd(); break; } // en-tete aberrant : du bruit, on cherche le FD suivant
                    _payloadLength = b;
                    _payloadCount = 0;
                    _wireCount = 2;
                    _dhd = DhdState.Payload;
                    break;
                case DhdState.Payload:
                    _wireCount++;
                    if (_escapePending) { _payload[_payloadCount++] = (byte)(0xF0 | (b & 0x0F)); _escapePending = false; }
                    else if (b == DhdEscape) { _escapePending = true; break; }
                    else _payload[_payloadCount++] = b;
                    if (_payloadCount == _payloadLength)
                    {
                        CloseHole(ref hole);
                        var frame = new byte[_payloadLength + 2];
                        frame[0] = DhdStart;
                        frame[1] = (byte)_payloadLength;
                        _payload.AsSpan(0, _payloadLength).CopyTo(frame.AsSpan(2));
                        frames.Add(frame);
                        ResetDhd();
                    }
                    break;
            }
        }
        CloseHole(ref hole);
        return frames;
    }

    private void CloseHole(ref int hole)
    {
        if (hole == 0) return;
        DiscardedBytes += hole;
        Resyncs++;
        hole = 0;
    }

    private void ResetDhd()
    {
        _dhd = DhdState.WaitStart;
        _payloadLength = 0;
        _payloadCount = 0;
        _escapePending = false;
        _wireCount = 0;
    }

    // ------------------------------------------------------------------ Blocs de 16

    private void Append(ReadOnlySpan<byte> data)
    {
        if (_count + data.Length > _buffer.Length)
        {
            int size = Math.Max(_buffer.Length * 2, _count + data.Length);
            Array.Resize(ref _buffer, size);
        }
        data.CopyTo(_buffer.AsSpan(_count));
        _count += data.Length;
    }

    private List<byte[]> Extract(bool force)
    {
        var frames = new List<byte[]>();
        while (_count >= BlockSize)
        {
            var head = _buffer.AsSpan(0, BlockSize);
            if (IsPlausibleBlock(head)) { frames.Add(Take()); continue; }
            int offset = FindResyncOffset();
            if (offset > 0)
            {
                Buffer.BlockCopy(_buffer, offset, _buffer, 0, _count - offset);
                _count -= offset;
                Resyncs++;
                DiscardedBytes += offset;
                continue;
            }
            // Pas de recalage possible : soit il manque des octets pour juger, soit le flux n'a pas de marqueurs (on livre tel quel).
            if (_count < DecisionBytes && !force) break;
            frames.Add(Take());
        }
        return frames;
    }

    /// <summary>Plus petit decalage 1..15 suivi de deux blocs plausibles consecutifs ; 0 si aucun (ou pas assez d'octets pour le voir).</summary>
    private int FindResyncOffset()
    {
        for (int o = 1; o < BlockSize; o++)
        {
            if (_count < o + 2 * BlockSize) break;
            if (IsPlausibleBlock(_buffer.AsSpan(o, BlockSize)) && IsPlausibleBlock(_buffer.AsSpan(o + BlockSize, BlockSize))) return o;
        }
        return 0;
    }

    private byte[] Take()
    {
        var frame = _buffer.AsSpan(0, BlockSize).ToArray();
        Buffer.BlockCopy(_buffer, BlockSize, _buffer, 0, _count - BlockSize);
        _count -= BlockSize;
        return frame;
    }
}
