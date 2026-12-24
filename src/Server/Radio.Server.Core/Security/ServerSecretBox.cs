using System.Security.Cryptography;
using System.Text;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;

namespace Radio.Server.Core.Security;

/// <summary>
/// Chiffrement au repos d'un secret garde en base (ADR-0057) : AES-256-GCM, cle hors de la base. Une cle rangee dans la meme base ne protegerait de rien (ADR-0053) : elle vient donc de
/// RADIO_SECRETS_KEY, sinon d'un fichier tire au sort au premier besoin et garde a cote du certificat TLS (droits 600 sous Linux). Le but (<c>purpose</c>) entre dans les donnees authentifiees :
/// un secret recopie vers un autre reglage ne se dechiffre pas. Sans cle disponible, rien n'est ecrit en clair : <see cref="Protect"/> leve, l'appelant l'explique.
/// </summary>
public sealed class ServerSecretBox
{
    private const string Version = "v1";
    private const int NonceBytes = 12;
    private const int TagBytes = 16;
    private const int KeyBytes = 32;
    public const string KeyFileName = "secrets.key";

    private readonly byte[]? _key;

    private ServerSecretBox(byte[]? key, string? problem)
    {
        _key = key;
        Problem = problem;
    }

    /// <summary>Pourquoi aucune cle n'est disponible ; null quand tout va bien. Sans valeur secrete.</summary>
    public string? Problem { get; }
    public bool IsAvailable => _key is not null;

    /// <summary>D'ou vient la cle : RADIO_SECRETS_KEY (texte d'au moins 32 caracteres), sinon <paramref name="keyDirectory"/>/secrets.key, cree s'il manque.</summary>
    public static ServerSecretBox FromConfiguration(string? configuredKey, string? keyDirectory, ILogger? log = null)
    {
        log ??= NullLogger.Instance;
        if (!string.IsNullOrWhiteSpace(configuredKey))
        {
            string text = configuredKey.Trim();
            if (text.Length < 32) return new ServerSecretBox(null, "RADIO_SECRETS_KEY est trop courte (32 caractères au moins).");
            return new ServerSecretBox(Derive(Encoding.UTF8.GetBytes(text)), null);
        }
        if (string.IsNullOrWhiteSpace(keyDirectory)) return new ServerSecretBox(null, "Aucune clé de chiffrement : définissez RADIO_SECRETS_KEY.");
        try
        {
            string path = Path.Combine(keyDirectory, KeyFileName);
            if (!File.Exists(path)) CreateKeyFile(keyDirectory, path, log);
            byte[] raw = Convert.FromBase64String(File.ReadAllText(path).Trim());
            if (raw.Length < KeyBytes) return new ServerSecretBox(null, $"Le fichier {KeyFileName} est trop court : définissez RADIO_SECRETS_KEY ou remplacez-le.");
            return new ServerSecretBox(Derive(raw), null);
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or FormatException or NotSupportedException)
        {
            log.LogWarning("Secrets : clé de chiffrement illisible ou impossible à créer ({Error}) ; rien ne sera écrit en clair", ex.GetType().Name);
            return new ServerSecretBox(null, $"Le fichier {KeyFileName} est illisible ou impossible à créer : définissez RADIO_SECRETS_KEY, ou vérifiez les droits du dossier.");
        }
    }

    /// <summary>Cle fournie directement (tests).</summary>
    public static ServerSecretBox FromKey(byte[] key) => new(Derive(key), null);

    /// <summary>Aucune cle, avec la raison a afficher.</summary>
    public static ServerSecretBox Unavailable(string problem) => new(null, problem);

    private static byte[] Derive(byte[] material) => HKDF.DeriveKey(HashAlgorithmName.SHA256, material, KeyBytes, info: Encoding.UTF8.GetBytes("radio-server/secrets/v1"));

    private static void CreateKeyFile(string directory, string path, ILogger log)
    {
        Directory.CreateDirectory(directory);
        string content = Convert.ToBase64String(RandomNumberGenerator.GetBytes(KeyBytes));
        var options = new FileStreamOptions { Mode = FileMode.CreateNew, Access = FileAccess.Write, Share = FileShare.None };
        if (!OperatingSystem.IsWindows()) options.UnixCreateMode = UnixFileMode.UserRead | UnixFileMode.UserWrite;
        try
        {
            using var file = new FileStream(path, options);
            using var writer = new StreamWriter(file, new UTF8Encoding(false));
            writer.Write(content);
        }
        catch (IOException) when (File.Exists(path)) { return; } // un autre processus l'a cree entre-temps : c'est le sien qu'on lit
        log.LogInformation("Secrets : clé de chiffrement créée dans {File} (à sauvegarder à part de la base)", path);
    }

    /// <summary>Texte chiffre : « v1.nonce.tag.chiffre » en base64. Leve <see cref="InvalidOperationException"/> sans cle.</summary>
    public string Protect(string secret, string purpose)
    {
        if (_key is null) throw new InvalidOperationException(Problem ?? "Aucune clé de chiffrement.");
        byte[] plain = Encoding.UTF8.GetBytes(secret);
        byte[] nonce = RandomNumberGenerator.GetBytes(NonceBytes);
        byte[] tag = new byte[TagBytes];
        byte[] cipher = new byte[plain.Length];
        using (var aes = new AesGcm(_key, TagBytes)) aes.Encrypt(nonce, plain, cipher, tag, Encoding.UTF8.GetBytes(purpose));
        return string.Join('.', Version, Convert.ToBase64String(nonce), Convert.ToBase64String(tag), Convert.ToBase64String(cipher));
    }

    /// <summary>Faux sans cle, avec une autre cle, un autre but ou un texte altere : l'appelant le dit et redemande le secret, il ne l'invente jamais.</summary>
    public bool TryUnprotect(string? stored, string purpose, out string secret)
    {
        secret = "";
        if (_key is null || string.IsNullOrEmpty(stored)) return false;
        string[] parts = stored.Split('.');
        if (parts.Length != 4 || parts[0] != Version) return false;
        try
        {
            byte[] nonce = Convert.FromBase64String(parts[1]), tag = Convert.FromBase64String(parts[2]), cipher = Convert.FromBase64String(parts[3]);
            byte[] plain = new byte[cipher.Length];
            using var aes = new AesGcm(_key, TagBytes);
            aes.Decrypt(nonce, cipher, tag, plain, Encoding.UTF8.GetBytes(purpose));
            secret = Encoding.UTF8.GetString(plain);
            return true;
        }
        catch (Exception ex) when (ex is FormatException or CryptographicException or ArgumentException) { return false; }
    }
}
