using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

namespace Radio.Client.Core;

/// <summary>
/// Session gardee par « Rester connecté » (contrat 1.23, ADR-0016 complement du 2026-11-07) : le serveur et le compte qu'elle ouvre, et de quoi la reprendre sans mot de passe, le jeton
/// de renouvellement (serveur 1.23) ou, face a un serveur plus ancien, le jeton porteur jusqu'a sa fin. Jamais le mot de passe.
/// </summary>
public sealed record RememberedSession(string ServerUrl, string Username, string? RenewalToken, string? BearerToken, DateTime SavedUtc)
{
    /// <summary>Cette session est-elle celle de ce serveur (adresse identique, a la barre finale pres) ?</summary>
    public bool IsFor(string? serverUrl) => string.Equals(Trim(ServerUrl), Trim(serverUrl), StringComparison.OrdinalIgnoreCase);

    private static string Trim(string? url) => (url ?? "").Trim().TrimEnd('/');
}

/// <summary>Protection d'un secret par le systeme : chiffre pour l'utilisateur courant (Windows), ou fichier lisible de lui seul (macOS, Linux).</summary>
public interface ISecretProtector
{
    /// <summary>Ce que la protection garantit, pour l'ecran et le journal.</summary>
    string Description { get; }
    byte[] Protect(byte[] clear);
    /// <summary>Null si les octets ne se dechiffrent pas (autre utilisateur, autre poste, fichier altere).</summary>
    byte[]? Unprotect(byte[] protectedBytes);
}

/// <summary>
/// Le fichier « session.dat », a cote de client.json (donc redirige avec lui : --settings-dir, RADIO_SETTINGS_DIR, tests). Ecrit d'un coup (fichier temporaire puis
/// remplacement), lisible du seul utilisateur. Illisible, corrompu ou d'un autre utilisateur : aucune session, le poste redemande le mot de passe ; jamais d'exception.
/// </summary>
public sealed class SessionVault
{
    public const string FileName = "session.dat";
    private readonly ISecretProtector _protector;

    public SessionVault(string path, ISecretProtector? protector = null)
    {
        Path = path;
        _protector = protector ?? SecretProtection.ForThisSystem();
    }

    /// <summary>Le coffre de ce poste : a cote de son fichier de configuration.</summary>
    public static SessionVault For(ClientConfig config)
        => new(System.IO.Path.Combine(System.IO.Path.GetDirectoryName(config.StoragePath ?? ClientConfig.DefaultPath) ?? ClientFolders.SettingsDir, FileName));

    public string Path { get; }

    /// <summary>« chiffrée pour votre compte Windows », « lisible de votre seul compte ».</summary>
    public string Protection => _protector.Description;

    public bool Exists => File.Exists(Path);

    /// <summary>La session gardee ; null s'il n'y en a pas ou qu'elle ne se lit pas.</summary>
    public RememberedSession? Load()
    {
        try
        {
            if (!File.Exists(Path)) return null;
            byte[]? clear = _protector.Unprotect(File.ReadAllBytes(Path));
            if (clear is null) return null;
            try { return JsonSerializer.Deserialize(clear, ClientFileJson.Default.RememberedSession); }
            finally { Array.Clear(clear); }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException or CryptographicFailure or FormatException) { return null; }
    }

    /// <summary>Garde la session ; un echec d'ecriture n'arrete rien (la session en memoire reste ouverte), il est rendu pour etre dit.</summary>
    public bool Save(RememberedSession session)
    {
        byte[] clear = JsonSerializer.SerializeToUtf8Bytes(session, ClientFileJson.Default.RememberedSession);
        try
        {
            byte[] sealedBytes = _protector.Protect(clear);
            string? dir = System.IO.Path.GetDirectoryName(Path);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            string tmp = Path + ".tmp";
            var options = new FileStreamOptions { Mode = FileMode.Create, Access = FileAccess.Write, Share = FileShare.None };
            if (!OperatingSystem.IsWindows()) options.UnixCreateMode = UnixFileMode.UserRead | UnixFileMode.UserWrite;
            using (var stream = new FileStream(tmp, options)) stream.Write(sealedBytes);
            File.Move(tmp, Path, overwrite: true);
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or CryptographicFailure) { return false; }
        finally { Array.Clear(clear); }
    }

    /// <summary>Oublie la session gardee (« Se déconnecter », case decochee, session terminee par le serveur).</summary>
    public void Clear()
    {
        try { if (File.Exists(Path)) File.Delete(Path); } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        try { if (File.Exists(Path + ".tmp")) File.Delete(Path + ".tmp"); } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
    }
}

/// <summary>Echec de la protection du systeme (DPAPI) : traite comme « pas de session gardee ».</summary>
public sealed class CryptographicFailure(string message) : Exception(message);

/// <summary>
/// Protections du systeme. Windows : DPAPI pour l'utilisateur courant (CryptProtectData, sans dependance ; un autre compte Windows ou une copie du fichier sur un autre poste ne le dechiffre
/// pas). macOS et Linux : fichier en 0600 dans le dossier du poste, comme une cle SSH ; le Trousseau est ecarte (ADR-0016) : le poste est signe ad hoc, chaque mise a jour aurait redemande
/// l'autorisation d'y lire.
/// </summary>
public static class SecretProtection
{
    public static ISecretProtector ForThisSystem() => OperatingSystem.IsWindows() ? new WindowsDataProtection() : new FilePermissionsOnly();

    /// <summary>DPAPI, portee utilisateur, avec une entropie propre au poste : un autre programme qui appellerait DPAPI sans elle ne le dechiffre pas par megarde.</summary>
    public sealed class WindowsDataProtection : ISecretProtector
    {
        private static readonly byte[] Entropy = Encoding.UTF8.GetBytes("RadioPlayout.session.v1");

        public string Description => "chiffrée pour votre compte Windows (DPAPI)";

        public byte[] Protect(byte[] clear) => Run(clear, protect: true) ?? throw new CryptographicFailure("CryptProtectData a échoué (" + Marshal.GetLastPInvokeError() + ")");

        public byte[]? Unprotect(byte[] protectedBytes) => Run(protectedBytes, protect: false);

        private static byte[]? Run(byte[] input, bool protect)
        {
            if (!OperatingSystem.IsWindows()) throw new PlatformNotSupportedException();
            var inHandle = GCHandle.Alloc(input, GCHandleType.Pinned);
            var entropyHandle = GCHandle.Alloc(Entropy, GCHandleType.Pinned);
            var output = default(DataBlob);
            try
            {
                var data = new DataBlob { Length = input.Length, Data = inHandle.AddrOfPinnedObject() };
                var entropy = new DataBlob { Length = Entropy.Length, Data = entropyHandle.AddrOfPinnedObject() };
                bool ok = protect
                    ? Native.CryptProtectData(ref data, IntPtr.Zero, ref entropy, IntPtr.Zero, IntPtr.Zero, Native.UiForbidden, ref output)
                    : Native.CryptUnprotectData(ref data, IntPtr.Zero, ref entropy, IntPtr.Zero, IntPtr.Zero, Native.UiForbidden, ref output);
                if (!ok || output.Data == IntPtr.Zero) return null;
                var result = new byte[output.Length];
                Marshal.Copy(output.Data, result, 0, output.Length);
                return result;
            }
            finally
            {
                if (output.Data != IntPtr.Zero) Native.LocalFree(output.Data);
                inHandle.Free();
                entropyHandle.Free();
            }
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct DataBlob
        {
            public int Length;
            public IntPtr Data;
        }

        private static class Native
        {
            public const int UiForbidden = 0x1;

            [DllImport("crypt32.dll", SetLastError = true)]
            public static extern bool CryptProtectData(ref DataBlob data, IntPtr description, ref DataBlob entropy, IntPtr reserved, IntPtr prompt, int flags, ref DataBlob output);

            [DllImport("crypt32.dll", SetLastError = true)]
            public static extern bool CryptUnprotectData(ref DataBlob data, IntPtr description, ref DataBlob entropy, IntPtr reserved, IntPtr prompt, int flags, ref DataBlob output);

            [DllImport("kernel32.dll")]
            public static extern IntPtr LocalFree(IntPtr memory);
        }
    }

    /// <summary>Sans coffre du systeme utilisable : les octets tels quels, dans un fichier cree lisible du seul utilisateur (0600).</summary>
    public sealed class FilePermissionsOnly : ISecretProtector
    {
        public string Description => "dans un fichier lisible de votre seul compte";
        public byte[] Protect(byte[] clear) => (byte[])clear.Clone();
        public byte[]? Unprotect(byte[] protectedBytes) => (byte[])protectedBytes.Clone();
    }
}
