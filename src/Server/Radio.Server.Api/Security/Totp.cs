using System.Security.Cryptography;
using System.Text;
using QRCoder;
using Radio.Contracts;

namespace Radio.Server.Api.Security;

/// <summary>
/// L'algorithme, sans etat ni base (ADR-0056) : RFC 6238 avec SHA-1, pas de 30 s, 6 chiffres, tolerance d'un pas de chaque cote ; base32 (RFC 4648) pour la cle a recopier ;
/// adresse otpauth:// et matrice du QR code. SHA-1 parce que c'est ce que comprennent toutes les applis (Google Authenticator ignore le reste), et que HMAC-SHA-1 reste sur ici.
/// </summary>
public static class Totp
{
    public const int Digits = 6;
    public const int PeriodSeconds = 30;
    /// <summary>Tolerance : le pas courant, le precedent et le suivant (telephone ou serveur un peu decales).</summary>
    public const int WindowSteps = 1;
    /// <summary>160 bits, la taille conseillee par la RFC 4226 pour HMAC-SHA-1.</summary>
    public const int SecretBytes = 20;

    public static byte[] NewSecret() => RandomNumberGenerator.GetBytes(SecretBytes);

    public static long StepAt(DateTime utc) => new DateTimeOffset(DateTime.SpecifyKind(utc, DateTimeKind.Utc)).ToUnixTimeSeconds() / PeriodSeconds;

    /// <summary>Code du pas <paramref name="step"/> (RFC 4226, troncature dynamique), complete a gauche par des zeros.</summary>
    public static string Code(byte[] secret, long step, int digits = Digits)
    {
        Span<byte> counter = stackalloc byte[8];
        System.Buffers.Binary.BinaryPrimitives.WriteInt64BigEndian(counter, step);
        Span<byte> mac = stackalloc byte[20];
        HMACSHA1.HashData(secret, counter, mac);
        int offset = mac[^1] & 0x0F;
        uint value = System.Buffers.Binary.BinaryPrimitives.ReadUInt32BigEndian(mac.Slice(offset, 4)) & 0x7FFFFFFF;
        uint modulo = 1;
        for (int i = 0; i < digits; i++) modulo *= 10;
        return (value % modulo).ToString("D" + digits, System.Globalization.CultureInfo.InvariantCulture);
    }

    /// <summary>
    /// Pas auquel <paramref name="code"/> correspond dans la fenetre autour de <paramref name="utc"/>, le plus recent s'il y en a plusieurs ; null sinon. Tous les pas sont compares,
    /// a temps constant : le temps de reponse ne dit ni si le code est presque bon, ni lequel a correspondu.
    /// </summary>
    public static long? Match(byte[] secret, string code, DateTime utc)
    {
        if (code.Length != Digits) return null;
        Span<byte> given = stackalloc byte[Digits];
        for (int i = 0; i < Digits; i++)
        {
            // Hors chiffres ASCII : refuse, sans encodage qui puisse rapprocher deux saisies differentes.
            if (!char.IsAsciiDigit(code[i])) return null;
            given[i] = (byte)code[i];
        }
        long now = StepAt(utc);
        long? matched = null;
        for (long step = now - WindowSteps; step <= now + WindowSteps; step++)
        {
            bool same = CryptographicOperations.FixedTimeEquals(given, Encoding.ASCII.GetBytes(Code(secret, step)));
            if (same) matched = step;
        }
        return matched;
    }

    private const string Base32Alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

    /// <summary>Base32 de la RFC 4648, sans bourrage : ce que les applis attendent.</summary>
    public static string ToBase32(ReadOnlySpan<byte> data)
    {
        var sb = new StringBuilder((data.Length * 8 + 4) / 5);
        int buffer = 0, bits = 0;
        foreach (byte b in data)
        {
            buffer = (buffer << 8) | b;
            bits += 8;
            while (bits >= 5)
            {
                sb.Append(Base32Alphabet[(buffer >> (bits - 5)) & 31]);
                bits -= 5;
            }
            buffer &= (1 << bits) - 1;
        }
        if (bits > 0) sb.Append(Base32Alphabet[(buffer << (5 - bits)) & 31]);
        return sb.ToString();
    }

    public static byte[] FromBase32(string text)
    {
        var bytes = new List<byte>(text.Length * 5 / 8);
        int buffer = 0, bits = 0;
        foreach (char raw in text)
        {
            if (raw is '=' or ' ' or '-') continue;
            int v = Base32Alphabet.IndexOf(char.ToUpperInvariant(raw));
            if (v < 0) throw new FormatException("Base32 illisible");
            buffer = (buffer << 5) | v;
            bits += 5;
            if (bits >= 8)
            {
                bytes.Add((byte)(buffer >> (bits - 8)));
                bits -= 8;
                buffer &= (1 << bits) - 1;
            }
        }
        return bytes.ToArray();
    }

    /// <summary>Adresse que scanne l'appli. SHA-1, 6 chiffres et 30 s sont les valeurs par defaut de ce format : les taire donne un QR code plus petit, donc des modules plus gros, plus faciles a viser.</summary>
    public static string OtpAuthUri(string account, string secretBase32)
    {
        string issuer = Uri.EscapeDataString(TotpGuide.Issuer);
        return $"otpauth://totp/{issuer}:{Uri.EscapeDataString(account)}?secret={secretBase32}&issuer={issuer}";
    }

    /// <summary>Clé groupee par quatre, plus facile a recopier : les applis ignorent les espaces.</summary>
    public static string GroupKey(string base32) => string.Join(' ', base32.Chunk(4).Select(c => new string(c)));

    /// <summary>
    /// Matrice du QR code d'un texte : une chaine par ligne, « 1 » pour un module sombre, sans la marge blanche (a poser au dessin). Correction d'erreur M : le code reste
    /// lisible sur un ecran qui brille, sans grossir assez pour gener la visee.
    /// </summary>
    public static IReadOnlyList<string> QrRows(string text)
    {
        using var generator = new QRCodeGenerator();
        using var data = generator.CreateQrCode(text, QRCodeGenerator.ECCLevel.M);
        var matrix = data.ModuleMatrix;
        int quiet = (matrix.Count - (17 + 4 * data.Version)) / 2;
        int size = matrix.Count - 2 * quiet;
        var rows = new List<string>(size);
        for (int y = 0; y < size; y++)
        {
            var row = new char[size];
            for (int x = 0; x < size; x++) row[x] = matrix[y + quiet][x + quiet] ? '1' : '0';
            rows.Add(new string(row));
        }
        return rows;
    }
}

/// <summary>
/// Codes de secours (ADR-0056) : dix codes de 16 caracteres, soit 80 bits tires au sort. A cette longueur une recherche exhaustive d'une empreinte est hors de portee : un hachage
/// rapide suffit, et evite que chaque essai coute dix PBKDF2 a un serveur d'antenne. Alphabet base32 de Crockford (ni I, ni L, ni O, ni U), saisie tolerante.
/// </summary>
public static class RecoveryCodes
{
    public const int Count = 10;
    private const int Length = 16;
    private const string Alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

    /// <summary>« 7KQ2-M9XA-4TPF-H3ZC » : 256 est multiple de 32, le tirage n'est pas biaise.</summary>
    public static IReadOnlyList<string> New()
    {
        var codes = new List<string>(Count);
        for (int n = 0; n < Count; n++)
        {
            var random = RandomNumberGenerator.GetBytes(Length);
            var chars = random.Select(b => Alphabet[b % Alphabet.Length]);
            codes.Add(string.Join('-', chars.Chunk(4).Select(c => new string(c))));
        }
        return codes;
    }

    /// <summary>Saisie ramenee a sa forme canonique : sans espaces ni tirets, majuscules, O lu 0, I et L lus 1 (le papier ne fait pas la difference).</summary>
    public static string Normalize(string input)
    {
        var sb = new StringBuilder(input.Length);
        foreach (char c in input)
        {
            if (c is ' ' or '-' or ' ' or '\t') continue;
            char u = char.ToUpperInvariant(c);
            sb.Append(u switch { 'O' => '0', 'I' or 'L' => '1', _ => u });
        }
        return sb.ToString();
    }

    public static bool LooksLikeRecoveryCode(string normalized) => normalized.Length == Length && normalized.All(c => Alphabet.Contains(c));

    public static string Hash(int userId, string normalized)
        => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(userId.ToString(System.Globalization.CultureInfo.InvariantCulture) + "|" + normalized)));
}
