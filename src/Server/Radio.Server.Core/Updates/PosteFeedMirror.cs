using System.Globalization;
using System.Net.Http.Headers;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Core.Updates;

/// <summary>Un fichier d'une version du poste : nom simple, taille et empreinte, lus dans <c>poste.&lt;canal&gt;.json</c>.</summary>
public sealed record PosteFeedFile(string Name, long Size, string Sha256);

/// <summary>Ce que publie la CI du poste pour un canal (win, osx) : la version, le contrat d'API avec lequel elle a ete construite, ses fichiers (paquets d'abord, manifestes de Velopack ensuite).</summary>
public sealed record PosteFeedManifest(string Channel, string Version, string? Commit, DateTime? BuiltUtc, int ContractMajor, int ContractMinor, IReadOnlyList<PosteFeedFile> Files);

/// <summary>Etat d'un canal : ce que le serveur sert, ce que la source propose, ce qui retient une version plus recente, et la derniere erreur.</summary>
public sealed record PosteFeedStatus(string Channel, string? ServedVersion, string? ServedCommit, string? SetupFile, string? AvailableVersion, string? HeldBecause, string? LastError, DateTime? LastCheckUtc);

public sealed record PosteFeedMirrorOptions(
    /// <summary>Dossier HTTP de la source (le site de telechargement) ; aucun identifiant dans l'adresse : <see cref="User"/> et <see cref="Password"/>.</summary>
    Uri Source,
    /// <summary>Dossier du flux, celui que le serveur sert sous /updates/.</summary>
    string Root,
    string? User = null,
    string? Password = null,
    TimeSpan? Interval = null,
    TimeSpan? FirstDelay = null,
    IReadOnlyList<string>? Channels = null,
    /// <summary>Espace libre a garder sur le volume en plus des fichiers a reprendre : les piges passent avant le flux.</summary>
    long MinFreeBytes = 2L * 1024 * 1024 * 1024,
    /// <summary>Contrat du serveur ; null = <see cref="ContractVersion"/> (tests).</summary>
    (int Major, int Minor)? Contract = null,
    HttpMessageHandler? Handler = null)
{
    public TimeSpan IntervalValue => Interval ?? TimeSpan.FromMinutes(15);
    public TimeSpan FirstDelayValue => FirstDelay ?? TimeSpan.FromSeconds(20);
    public IReadOnlyList<string> ChannelsValue => Channels ?? new[] { "win", "osx" };
    public (int Major, int Minor) ContractValue => Contract ?? (ContractVersion.Major, ContractVersion.Minor);
}

/// <summary>
/// Le serveur reprend lui-meme les versions du poste (ADR-0055) : il lit <c>poste.&lt;canal&gt;.json</c> sur la source, et prend la version si elle est plus recente et compatible avec lui
/// (meme contrat majeur, mineur pas plus recent que le sien). Une version qui attend un serveur plus recent reste de cote jusqu'au deploiement de ce serveur : c'est ce qui fait qu'un poste
/// n'arrive jamais avant son serveur. Fichiers verifies (taille, SHA-256) puis mis en place du plus inerte au plus visible : paquets, manifestes de Velopack, <c>poste.&lt;canal&gt;.json</c> en
/// dernier ; un poste qui lit le flux pendant la copie voit l'ancienne version ou la nouvelle, jamais un paquet absent. Les fichiers de la version d'avant restent jusqu'a la suivante, pour un
/// poste qui venait de lire l'ancien manifeste. Jamais de retour en arriere. Tout echec s'arrete au journal : le flux reste tel quel, l'antenne n'en sait rien.
/// </summary>
public sealed class PosteFeedMirror : IAsyncDisposable
{
    private const string IncomingFolder = ".incoming";
    private const int MaxFiles = 32;
    private const long MaxFileBytes = 2L * 1024 * 1024 * 1024;
    private static readonly Regex SafeName = new("^[A-Za-z0-9][A-Za-z0-9._-]{0,199}$", RegexOptions.CultureInvariant);
    private static readonly Regex SafeVersion = new(@"^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$", RegexOptions.CultureInvariant);
    private static readonly Regex SafeChannel = new("^[a-z0-9-]{1,32}$", RegexOptions.CultureInvariant);
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    private readonly PosteFeedMirrorOptions _opt;
    private readonly ILogger _log;
    private readonly HttpClient _http;
    private readonly string _root;
    private readonly Uri _source;
    private readonly CancellationTokenSource _stop = new();
    private readonly SemaphoreSlim _busy = new(1, 1);
    private readonly Dictionary<string, Channel> _channels = new(StringComparer.Ordinal);
    private Task? _loop;

    private sealed class Channel
    {
        public string? Available;
        public string? Held;
        public string? Error;
        public DateTime? LastCheckUtc;
    }

    public PosteFeedMirror(PosteFeedMirrorOptions options, ILogger? log = null)
    {
        _opt = options;
        _log = log ?? NullLogger.Instance;
        _root = Path.GetFullPath(options.Root);
        // L'adresse sert de base aux noms de fichiers : toujours un dossier. Des identifiants dans l'adresse finiraient au journal : refuses, ils ont leurs options.
        if (!string.IsNullOrEmpty(options.Source.UserInfo)) throw new ArgumentException("RADIO_UPDATES_SOURCE : pas d'identifiants dans l'adresse (RADIO_UPDATES_SOURCE_USER, RADIO_UPDATES_SOURCE_PASSWORD).", nameof(options));
        if (options.Source.Scheme is not ("https" or "http")) throw new ArgumentException("RADIO_UPDATES_SOURCE : adresse http ou https attendue.", nameof(options));
        _source = options.Source.AbsoluteUri.EndsWith('/') ? options.Source : new Uri(options.Source.AbsoluteUri + "/");
        _http = options.Handler is null ? new HttpClient() : new HttpClient(options.Handler, disposeHandler: false);
        _http.Timeout = Timeout.InfiniteTimeSpan;
        _http.DefaultRequestHeaders.UserAgent.ParseAdd("RadioPlayoutServer");
        if (!string.IsNullOrEmpty(options.User))
            _http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Basic", Convert.ToBase64String(Encoding.UTF8.GetBytes(options.User + ":" + options.Password)));
        foreach (var c in options.ChannelsValue) _channels[c] = new Channel();
    }

    /// <summary>La source, telle qu'on peut l'ecrire au journal et dans l'administration.</summary>
    public string SourceLabel => _source.GetLeftPart(UriPartial.Path);

    /// <summary>Boucle de fond : une reprise peu apres le demarrage (l'antenne d'abord), puis a chaque periode.</summary>
    public void Start()
    {
        _loop ??= Task.Run(async () =>
        {
            try
            {
                await Task.Delay(_opt.FirstDelayValue, _stop.Token);
                while (!_stop.IsCancellationRequested)
                {
                    await RunOnceAsync(_stop.Token);
                    await Task.Delay(_opt.IntervalValue, _stop.Token);
                }
            }
            catch (OperationCanceledException) { }
        });
    }

    /// <summary>Etat de chaque canal, pour l'administration ; lit ce qui est servi sur le disque, source configuree ou non.</summary>
    public IReadOnlyList<PosteFeedStatus> Status()
    {
        var served = ReadServed(_root, _opt.ChannelsValue);
        lock (_channels)
            return served.Select(s => _channels.TryGetValue(s.Channel, out var c) ? s with { AvailableVersion = c.Available, HeldBecause = c.Held, LastError = c.Error, LastCheckUtc = c.LastCheckUtc } : s).ToList();
    }

    /// <summary>Ce que le dossier du flux sert, canal par canal, sans source : l'administration s'en sert aussi quand les versions y sont deposees a la main.</summary>
    public static IReadOnlyList<PosteFeedStatus> ReadServed(string root, IReadOnlyList<string>? channels = null)
    {
        var list = new List<PosteFeedStatus>();
        foreach (var channel in channels ?? new[] { "win", "osx" })
        {
            var m = TryReadLocal(Path.Combine(root, ManifestName(channel)));
            string? setup = m?.Files.Select(f => f.Name).FirstOrDefault(n => n.Contains("-Setup.", StringComparison.OrdinalIgnoreCase));
            list.Add(new PosteFeedStatus(channel, m?.Version, m?.Commit, setup, null, null, null, null));
        }
        return list;
    }

    /// <summary>Une reprise, tous les canaux ; un canal en echec n'empeche pas l'autre. Une reprise deja en cours (boucle, bouton de l'administration) suffit : celle-ci ne fait rien.</summary>
    public async Task RunOnceAsync(CancellationToken ct = default)
    {
        if (!await _busy.WaitAsync(0, ct)) return;
        try
        {
            foreach (var channel in _opt.ChannelsValue)
            {
                string? error = null;
                try { await SyncChannelAsync(channel, ct); }
                catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
                catch (Exception ex) { error = ex.Message.Replace(_source.Host, "la source", StringComparison.OrdinalIgnoreCase); } // affiche dans l'administration : l'etat, pas l'adresse
                lock (_channels)
                {
                    var state = _channels[channel];
                    if (error is not null && error != state.Error) _log.LogWarning("Versions du poste, canal {Channel} : {Error} ; le flux reste tel quel", channel, error);
                    else if (error is null && state.Error is not null) _log.LogInformation("Versions du poste, canal {Channel} : la source repond de nouveau", channel);
                    state.Error = error;
                    state.LastCheckUtc = DateTime.UtcNow;
                }
            }
        }
        finally { _busy.Release(); }
    }

    /// <summary>Lance une reprise sans l'attendre (bouton de l'administration) ; son resultat se lit dans <see cref="Status"/>.</summary>
    public void RunNow() => _ = Task.Run(async () =>
    {
        try { await RunOnceAsync(_stop.Token); }
        catch (OperationCanceledException) { }
        catch (ObjectDisposedException) { }
    });

    private async Task SyncChannelAsync(string channel, CancellationToken ct)
    {
        if (!SafeChannel.IsMatch(channel)) throw new InvalidOperationException($"canal invalide : {channel}");
        string raw;
        try { raw = await GetStringAsync(ManifestName(channel), ct); }
        catch (HttpRequestException ex) when (ex.StatusCode == System.Net.HttpStatusCode.NotFound)
        {
            lock (_channels) { _channels[channel].Available = null; _channels[channel].Held = null; }
            return; // ce canal n'a encore rien de publie
        }
        var incoming = Parse(raw, channel);
        var local = TryReadLocal(Path.Combine(_root, ManifestName(channel)));

        string? held = HeldBecause(incoming);
        bool holdNews;
        lock (_channels)
        {
            var state = _channels[channel];
            holdNews = held is not null && (state.Held != held || state.Available != incoming.Version);
            state.Available = incoming.Version;
            state.Held = held;
        }
        if (held is not null)
        {
            if (holdNews) _log.LogInformation("Versions du poste, canal {Channel} : {Version} reste de cote ({Reason})", channel, incoming.Version, held);
            return;
        }
        if (local is not null && Compare(incoming.Version, local.Version) < 0) return; // jamais de retour en arriere
        if (local is not null && incoming.Version == local.Version && IsComplete(incoming)) return;

        await InstallAsync(incoming, raw, local, ct);
        _log.LogInformation("Versions du poste, canal {Channel} : {Version} reprise de la source, servie sous /updates/ (avant : {Previous})", channel, incoming.Version, local?.Version ?? "aucune");
    }

    /// <summary>Compatible : meme contrat majeur (sinon le serveur refuserait le poste), et rien que ce serveur ne saurait pas encore servir.</summary>
    private string? HeldBecause(PosteFeedManifest m)
    {
        var (major, minor) = _opt.ContractValue;
        if (m.ContractMajor != major) return $"construite pour le contrat {m.ContractMajor}.{m.ContractMinor}, ce serveur est en {major}.{minor}";
        if (m.ContractMinor > minor) return $"attend un serveur en contrat {m.ContractMajor}.{m.ContractMinor}, celui-ci est en {major}.{minor} : à déployer d'abord";
        return null;
    }

    private async Task InstallAsync(PosteFeedManifest m, string raw, PosteFeedManifest? previous, CancellationToken ct)
    {
        Directory.CreateDirectory(_root);
        // Dossier a point : le serveur de fichiers ne le sert pas.
        string incoming = Path.Combine(_root, IncomingFolder, m.Channel);
        if (Directory.Exists(incoming)) Directory.Delete(incoming, recursive: true);
        Directory.CreateDirectory(incoming);
        try
        {
            long needed = m.Files.Sum(f => f.Size);
            long free = Radio.Server.Encoders.AircheckCatalog.FreeBytesFor(_root);
            if (free >= 0 && free < needed + _opt.MinFreeBytes)
                throw new IOException($"espace disque insuffisant : {free / 1_048_576} Mo libres, {(needed + _opt.MinFreeBytes) / 1_048_576} Mo demandés");

            var fresh = new List<PosteFeedFile>();
            foreach (var file in m.Files)
            {
                if (await IsAlreadyHereAsync(file, ct)) continue;
                await DownloadAsync(file, Path.Combine(incoming, file.Name), ct);
                fresh.Add(file);
            }
            // Tout est verifie : mise en place, dans l'ordre du manifeste de la CI (paquets, manifestes de Velopack).
            foreach (var file in fresh) File.Move(Path.Combine(incoming, file.Name), Path.Combine(_root, file.Name), overwrite: true);
            string manifestTmp = Path.Combine(incoming, ManifestName(m.Channel));
            await File.WriteAllTextAsync(manifestTmp, raw, ct);
            RotatePrevious(m, previous);
            File.Move(manifestTmp, Path.Combine(_root, ManifestName(m.Channel)), overwrite: true);
        }
        finally
        {
            try { Directory.Delete(incoming, recursive: true); } catch (Exception) { }
        }
    }

    /// <summary>La version d'avant reste servie jusqu'a la suivante ; celle d'avant encore s'en va. Un fichier commun (installateur a nom fixe) reste.</summary>
    private void RotatePrevious(PosteFeedManifest next, PosteFeedManifest? current)
    {
        if (current is null || current.Version == next.Version) return;
        string previousPath = Path.Combine(_root, $"poste.{next.Channel}.previous.json");
        var older = TryReadLocal(previousPath);
        if (older is not null)
        {
            var keep = next.Files.Concat(current.Files).Select(f => f.Name).ToHashSet(StringComparer.Ordinal);
            foreach (var name in older.Files.Select(f => f.Name).Where(n => !keep.Contains(n) && SafeName.IsMatch(n)))
            {
                try { File.Delete(Path.Combine(_root, name)); }
                catch (Exception ex) { _log.LogWarning("Versions du poste : {Name} non supprimé ({Error})", name, ex.Message); }
            }
        }
        File.Copy(Path.Combine(_root, ManifestName(next.Channel)), previousPath, overwrite: true);
    }

    private bool IsComplete(PosteFeedManifest m)
        => m.Files.All(f => new FileInfo(Path.Combine(_root, f.Name)) is { Exists: true } info && info.Length == f.Size);

    private async Task<bool> IsAlreadyHereAsync(PosteFeedFile file, CancellationToken ct)
    {
        var info = new FileInfo(Path.Combine(_root, file.Name));
        if (!info.Exists || info.Length != file.Size) return false;
        await using var stream = info.OpenRead();
        return string.Equals(Convert.ToHexString(await SHA256.HashDataAsync(stream, ct)), file.Sha256, StringComparison.OrdinalIgnoreCase);
    }

    private async Task DownloadAsync(PosteFeedFile file, string target, CancellationToken ct)
    {
        // Debit plancher large : un fichier de 100 Mo a 30 min, un serveur muet n'immobilise pas la reprise suivante pour toujours.
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
        deadline.CancelAfter(TimeSpan.FromMinutes(30));
        using var response = await _http.GetAsync(new Uri(_source, Uri.EscapeDataString(file.Name)), HttpCompletionOption.ResponseHeadersRead, deadline.Token);
        response.EnsureSuccessStatusCode();
        await using var body = await response.Content.ReadAsStreamAsync(deadline.Token);
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        long total = 0;
        await using (var output = new FileStream(target, FileMode.CreateNew, FileAccess.Write, FileShare.None, 1 << 16, useAsync: true))
        {
            var buffer = new byte[1 << 16];
            int n;
            while ((n = await body.ReadAsync(buffer, deadline.Token)) > 0)
            {
                total += n;
                if (total > file.Size) throw new InvalidDataException($"{file.Name} : plus long que les {file.Size} octets annoncés");
                hash.AppendData(buffer, 0, n);
                await output.WriteAsync(buffer.AsMemory(0, n), deadline.Token);
            }
        }
        if (total != file.Size) throw new InvalidDataException($"{file.Name} : {total} octets reçus, {file.Size} annoncés");
        string actual = Convert.ToHexString(hash.GetHashAndReset());
        if (!string.Equals(actual, file.Sha256, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException($"{file.Name} : empreinte SHA-256 différente de celle annoncée");
    }

    private async Task<string> GetStringAsync(string name, CancellationToken ct)
    {
        using var deadline = CancellationTokenSource.CreateLinkedTokenSource(ct);
        deadline.CancelAfter(TimeSpan.FromSeconds(30));
        using var response = await _http.GetAsync(new Uri(_source, name), deadline.Token);
        response.EnsureSuccessStatusCode();
        return await response.Content.ReadAsStringAsync(deadline.Token);
    }

    private static string ManifestName(string channel) => $"poste.{channel}.json";

    /// <summary>Manifeste de la source : tout y est verifie avant de s'en servir, un nom de fichier finit dans un chemin.</summary>
    internal static PosteFeedManifest Parse(string raw, string channel)
    {
        PosteFeedManifest? m;
        try { m = JsonSerializer.Deserialize<PosteFeedManifest>(raw, Json); }
        catch (JsonException ex) { throw new InvalidDataException("manifeste illisible : " + ex.Message); }
        if (m is null) throw new InvalidDataException("manifeste vide");
        if (m.Channel != channel) throw new InvalidDataException($"manifeste du canal {m.Channel}, {channel} attendu");
        if (m.Version is null || !SafeVersion.IsMatch(m.Version)) throw new InvalidDataException($"version invalide : {m.Version}");
        if (m.Files is null || m.Files.Count == 0 || m.Files.Count > MaxFiles) throw new InvalidDataException("liste de fichiers invalide");
        foreach (var f in m.Files)
        {
            if (f.Name is null || !SafeName.IsMatch(f.Name) || f.Name.Contains("..", StringComparison.Ordinal) || f.Name.StartsWith("poste.", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException($"nom de fichier refusé : {f.Name}");
            if (f.Size <= 0 || f.Size > MaxFileBytes) throw new InvalidDataException($"{f.Name} : taille refusée ({f.Size})");
            if (f.Sha256 is null || f.Sha256.Length != 64) throw new InvalidDataException($"{f.Name} : empreinte SHA-256 absente");
        }
        if (m.Files.Select(f => f.Name).Distinct(StringComparer.OrdinalIgnoreCase).Count() != m.Files.Count) throw new InvalidDataException("fichier en double dans le manifeste");
        if (!m.Files.Any(f => f.Name == $"releases.{channel}.json")) throw new InvalidDataException($"releases.{channel}.json absent du manifeste");
        return m;
    }

    private static PosteFeedManifest? TryReadLocal(string path)
    {
        try { return File.Exists(path) ? JsonSerializer.Deserialize<PosteFeedManifest>(File.ReadAllText(path), Json) : null; }
        catch (Exception) { return null; }
    }

    /// <summary>Compare deux versions « 0.4.123 » nombre par nombre (une version de suffixe compte comme sa base).</summary>
    internal static int Compare(string a, string b)
    {
        static long[] Numbers(string v) => v.Split('-', 2)[0].Split('.').Select(p => long.TryParse(p, NumberStyles.None, CultureInfo.InvariantCulture, out var n) ? n : 0).ToArray();
        long[] x = Numbers(a), y = Numbers(b);
        for (int i = 0; i < Math.Max(x.Length, y.Length); i++)
        {
            long p = i < x.Length ? x[i] : 0, q = i < y.Length ? y[i] : 0;
            if (p != q) return p.CompareTo(q);
        }
        return 0;
    }

    public async ValueTask DisposeAsync()
    {
        _stop.Cancel();
        if (_loop is not null)
        {
            try { await _loop.WaitAsync(TimeSpan.FromSeconds(3)); }
            catch (Exception) { }
        }
        _http.Dispose();
        _stop.Dispose();
    }
}
