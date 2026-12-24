using System.Globalization;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using Radio.Contracts;
using Radio.Server.Encoders.Processing;

namespace Radio.Server.Core.Encoders;

/// <summary>
/// Fichiers du traitement Stereo Tool integre d'une station (ADR-0041), sous <c>/var/lib/radio-server/stereotool/&lt;STATION&gt;/</c> (dossier 0700) :
/// <list type="bullet">
/// <item><c>sts/</c> : les presets deposes (nom horodate, les 10 derniers gardes, l'actif jamais supprime) ; <c>index.json</c> : nom d'origine,
/// depot, auteur, taille, SHA-256 de chacun et le preset actif.</item>
/// <item><c>licence.key</c> (0600) : la licence, ecrite par l'API ou la ligne de commande, lue par le seul serveur pour la passer a
/// stereo_tool_cmd a chaque demarrage. Jamais en base (les sauvegardes de la base circulent), comme la cle privee TLS (ADR-0039).</item>
/// <item><c>home/</c> : HOME du processus Stereo Tool ; <c>status.json</c> : dernier etat ecrit par le serveur, lu par
/// <c>radio-server stereotool status</c>.</item>
/// </list>
/// Ecritures atomiques (fichier temporaire puis renommage) : la ligne de commande et le serveur peuvent ecrire sans se marcher dessus.
/// </summary>
public sealed class StereoToolStore
{
    public const int HistoryKept = 10;
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web) { WriteIndented = true };
    private readonly object _gate = new();

    public StereoToolStore(string root, string stationCode)
    {
        StationCode = stationCode;
        StationDirectory = Path.Combine(root, stationCode);
    }

    public string StationCode { get; }
    public string StationDirectory { get; }
    public string StsDirectory => Path.Combine(StationDirectory, "sts");
    public string HomeDirectory => Path.Combine(StationDirectory, "home");
    public string LicencePath => Path.Combine(StationDirectory, "licence.key");
    public string IndexPath => Path.Combine(StationDirectory, "index.json");
    public string StatusPath => Path.Combine(StationDirectory, "status.json");

    /// <summary>Racine par defaut : RADIO_STEREOTOOL_DIR (image Docker : /var/lib/radio-server/stereotool), sinon a cote du binaire.</summary>
    public static string DefaultRoot(string? configured, string baseDirectory)
        => !string.IsNullOrWhiteSpace(configured) ? configured : Path.Combine(baseDirectory, "stereotool");

    private sealed record IndexEntry(string FileName, string Name, DateTime UploadedAtUtc, string? UploadedBy, long SizeBytes, string Sha256);
    private sealed record IndexFile(string? Active, List<IndexEntry> Entries, DateTime? LicenceUpdatedUtc);

    public void EnsureDirectories()
    {
        CreatePrivate(StationDirectory);
        CreatePrivate(StsDirectory);
        CreatePrivate(HomeDirectory);
    }

    private static void CreatePrivate(string dir)
    {
        if (OperatingSystem.IsWindows()) Directory.CreateDirectory(dir);
        else Directory.CreateDirectory(dir, UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.UserExecute);
    }

    private IndexFile ReadIndex()
    {
        try
        {
            if (File.Exists(IndexPath)) return JsonSerializer.Deserialize<IndexFile>(File.ReadAllText(IndexPath), Json) ?? new IndexFile(null, new(), null);
        }
        catch (Exception) { /* index illisible : on repart des fichiers presents */ }
        var entries = Directory.Exists(StsDirectory)
            ? Directory.EnumerateFiles(StsDirectory, "*.sts").Select(f => new FileInfo(f)).OrderByDescending(f => f.Name, StringComparer.Ordinal)
                .Select(f => new IndexEntry(f.Name, f.Name, f.LastWriteTimeUtc, null, f.Length, Sha256File(f.FullName))).ToList()
            : new List<IndexEntry>();
        return new IndexFile(entries.FirstOrDefault()?.FileName, entries, null);
    }

    private void WriteIndex(IndexFile index) => WriteAtomic(IndexPath, Encoding.UTF8.GetBytes(JsonSerializer.Serialize(index, Json)), secret: false);

    private static StereoToolStsDto ToDto(IndexEntry e, string? active) => new(e.Name, e.FileName, e.UploadedAtUtc, e.UploadedBy, e.SizeBytes, e.Sha256, e.FileName == active);

    /// <summary>Preset actif (null : aucun depose, Stereo Tool tourne avec ses reglages par defaut).</summary>
    public StereoToolStsDto? Active()
    {
        lock (_gate)
        {
            var index = ReadIndex();
            var entry = index.Entries.FirstOrDefault(e => e.FileName == index.Active);
            return entry is null || !File.Exists(Path.Combine(StsDirectory, entry.FileName)) ? null : ToDto(entry, index.Active);
        }
    }

    public string? ActiveFilePath => Active() is { } a ? Path.Combine(StsDirectory, a.FileName) : null;

    /// <summary>Presets gardes, le plus recent d'abord.</summary>
    public IReadOnlyList<StereoToolStsDto> History()
    {
        lock (_gate)
        {
            var index = ReadIndex();
            return index.Entries.Where(e => File.Exists(Path.Combine(StsDirectory, e.FileName))).Select(e => ToDto(e, index.Active)).ToList();
        }
    }

    /// <summary>
    /// Verifie (indulgent, <see cref="StsValidator"/>), garde et active un preset. Leve <see cref="ArgumentException"/> (message francais) pour un
    /// fichier refuse ou une taille recue differente de celle annoncee. Les 10 derniers presets restent, l'actif n'est jamais supprime.
    /// </summary>
    public async Task<(StereoToolStsDto Sts, StsCheck Check)> SaveStsAsync(Stream content, string originalName, string? uploadedBy, long? declaredLength, CancellationToken ct = default)
    {
        using var buffer = new MemoryStream();
        var chunk = new byte[81920];
        int n;
        while ((n = await content.ReadAsync(chunk, ct)) > 0)
        {
            buffer.Write(chunk, 0, n);
            if (buffer.Length > StsValidator.MaxBytes) break;
        }
        var bytes = buffer.ToArray();
        if (declaredLength is long declared && declared != bytes.Length && bytes.Length <= StsValidator.MaxBytes)
            throw new ArgumentException($"Envoi incomplet : {bytes.Length} octets reçus sur {declared} annoncés. Recommencez.");
        string name = SafeName(originalName);
        var check = StsValidator.Check(bytes.AsSpan(0, Math.Min(bytes.Length, StsValidator.HeadBytes)), bytes.Length > StsValidator.MaxBytes ? StsValidator.MaxBytes + 1 : bytes.Length, name);
        if (!check.Accepted) throw new ArgumentException($"Preset refusé : {check.Refusal}.");
        EnsureDirectories();
        lock (_gate)
        {
            var now = DateTime.UtcNow;
            string stem = Path.GetFileNameWithoutExtension(name);
            string fileName = $"{now:yyyyMMdd-HHmmss}-{Slug(stem)}.sts";
            for (int i = 2; File.Exists(Path.Combine(StsDirectory, fileName)); i++) fileName = $"{now:yyyyMMdd-HHmmss}-{Slug(stem)}-{i}.sts";
            WriteAtomic(Path.Combine(StsDirectory, fileName), bytes, secret: false);
            var entry = new IndexEntry(fileName, name, now, uploadedBy, bytes.Length, Convert.ToHexString(SHA256.HashData(bytes)).ToLowerInvariant());
            var index = ReadIndex();
            var entries = new List<IndexEntry> { entry };
            entries.AddRange(index.Entries.Where(e => e.FileName != fileName));
            // Garde : les 10 plus recents ; l'actif (le nouveau) est le premier.
            foreach (var old in entries.Skip(HistoryKept).ToList())
            {
                try { File.Delete(Path.Combine(StsDirectory, old.FileName)); } catch (Exception) { }
                entries.Remove(old);
            }
            WriteIndex(new IndexFile(fileName, entries, index.LicenceUpdatedUtc));
            return (ToDto(entry, fileName), check);
        }
    }

    /// <summary>Reactive un preset garde (retour arriere). Leve si le fichier n'est plus la.</summary>
    public StereoToolStsDto Activate(string fileName)
    {
        lock (_gate)
        {
            var index = ReadIndex();
            var entry = index.Entries.FirstOrDefault(e => string.Equals(e.FileName, fileName, StringComparison.Ordinal))
                ?? throw new ArgumentException($"Preset inconnu : {fileName}.");
            if (!File.Exists(Path.Combine(StsDirectory, entry.FileName))) throw new ArgumentException($"Le fichier du preset {fileName} a disparu du serveur.");
            WriteIndex(index with { Active = entry.FileName });
            return ToDto(entry, entry.FileName);
        }
    }

    // ------------------------------------------------------------------ licence (ecriture seule vue de l'exterieur)

    /// <summary>Forme d'une cle Stereo Tool : une ligne, « &lt; » au debut, « &gt; » a la fin (aide de stereo_tool_cmd). Message francais si invalide.</summary>
    public static string? LicenceError(string? key)
    {
        string k = (key ?? "").Trim();
        if (k.Length == 0) return "Clé vide : collez la clé de licence Stereo Tool reçue de Thimeo.";
        if (k.Contains('\n') || k.Contains('\r')) return "La clé tient sur une seule ligne.";
        if (!k.StartsWith('<') || !k.EndsWith('>')) return "Une clé Stereo Tool commence par « < » et finit par « > » : copiez-la en entier, chevrons compris.";
        if (k.Length < 8 || k.Length > 4096) return "Longueur de clé inattendue : vérifiez la copie.";
        return null;
    }

    public void SetLicence(string key)
    {
        if (LicenceError(key) is { } error) throw new ArgumentException(error);
        EnsureDirectories();
        lock (_gate)
        {
            WriteAtomic(LicencePath, Encoding.UTF8.GetBytes(key.Trim()), secret: true);
            var index = ReadIndex();
            WriteIndex(index with { LicenceUpdatedUtc = DateTime.UtcNow });
        }
    }

    public bool ClearLicence()
    {
        lock (_gate)
        {
            if (!File.Exists(LicencePath)) return false;
            File.Delete(LicencePath);
            var index = ReadIndex();
            WriteIndex(index with { LicenceUpdatedUtc = DateTime.UtcNow });
            return true;
        }
    }

    /// <summary>La licence, pour la ligne de commande de stereo_tool_cmd seulement (jamais renvoyee par l'API).</summary>
    internal string? ReadLicence()
    {
        try { return File.Exists(LicencePath) ? File.ReadAllText(LicencePath).Trim() is { Length: > 0 } k ? k : null : null; }
        catch (Exception) { return null; }
    }

    /// <summary>Ce qu'on peut dire de la licence sans la montrer : enregistree ou non, ses quatre derniers caracteres, sa date.</summary>
    public (bool Registered, string? Suffix, DateTime? UpdatedUtc) LicenceInfo()
    {
        var key = ReadLicence();
        DateTime? updated = null;
        try { if (File.Exists(LicencePath)) updated = File.GetLastWriteTimeUtc(LicencePath); } catch (Exception) { }
        return key is null ? (false, null, null) : (true, StereoToolLaunch.KeySuffix(key), updated);
    }

    public static string LicenceText(bool registered, string? suffix) => registered
        ? $"Licence enregistrée (se termine par …{suffix})"
        : "Licence non enregistrée (Stereo Tool ajoute son annonce)";

    /// <summary>Marqueur de changement (index et licence) : le serveur relance Stereo Tool quand il bouge (depot par la ligne de commande).</summary>
    public string ChangeStamp()
    {
        static string Stamp(string p) { try { return File.Exists(p) ? File.GetLastWriteTimeUtc(p).Ticks.ToString(CultureInfo.InvariantCulture) : "-"; } catch (Exception) { return "?"; } }
        return Stamp(IndexPath) + "/" + Stamp(LicencePath);
    }

    public void WriteStatus(string json)
    {
        try
        {
            EnsureDirectories();
            WriteAtomic(StatusPath, Encoding.UTF8.GetBytes(json), secret: false);
        }
        catch (Exception) { /* etat informatif : jamais bloquant */ }
    }

    // ------------------------------------------------------------------ outils

    /// <summary>Nom affichable d'origine, sans chemin ni caracteres de controle ; « preset.sts » si vide.</summary>
    public static string SafeName(string? name)
    {
        string n = Path.GetFileName((name ?? "").Replace('\\', '/').Split('/').Last()).Trim();
        n = new string(n.Where(c => !char.IsControl(c)).ToArray());
        if (n.Length > 120) n = n[..120];
        return n.Length == 0 ? "preset.sts" : n;
    }

    private static string Slug(string s)
    {
        var sb = new StringBuilder();
        foreach (char c in s.Normalize(NormalizationForm.FormD))
        {
            if (char.IsAsciiLetterOrDigit(c)) sb.Append(char.ToLowerInvariant(c));
            else if (c is ' ' or '-' or '_' or '.' && sb.Length > 0 && sb[^1] != '-') sb.Append('-');
        }
        string slug = sb.ToString().Trim('-');
        if (slug.Length > 60) slug = slug[..60].Trim('-');
        return slug.Length == 0 ? "preset" : slug;
    }

    private static string Sha256File(string path)
    {
        try { using var fs = File.OpenRead(path); return Convert.ToHexString(SHA256.HashData(fs)).ToLowerInvariant(); }
        catch (Exception) { return ""; }
    }

    private static void WriteAtomic(string path, byte[] content, bool secret)
    {
        string tmp = path + "." + Guid.NewGuid().ToString("N")[..8] + ".tmp";
        var options = new FileStreamOptions { Mode = FileMode.CreateNew, Access = FileAccess.Write, Share = FileShare.None };
        if (!OperatingSystem.IsWindows()) options.UnixCreateMode = secret ? UnixFileMode.UserRead | UnixFileMode.UserWrite : UnixFileMode.UserRead | UnixFileMode.UserWrite | UnixFileMode.GroupRead;
        using (var fs = new FileStream(tmp, options)) fs.Write(content, 0, content.Length);
        File.Move(tmp, path, overwrite: true);
        if (secret && !OperatingSystem.IsWindows()) File.SetUnixFileMode(path, UnixFileMode.UserRead | UnixFileMode.UserWrite);
    }
}
