using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;
using Radio.Server.Core.Security;
using Radio.Server.Data;

namespace Radio.Server.Core.Airchecks;

/// <summary>
/// Reglages du stockage S3 des piges (ADR-0057), pour tout le serveur. <see cref="SecretKey"/> est en clair en memoire seulement : <see cref="ToString"/> ne l'ecrit jamais, et rien d'autre ne le fait
/// sortir d'ici que le client S3.
/// </summary>
public sealed record AircheckS3Settings
{
    public const int DefaultLocalKeepHours = 48;
    public const int MaxLocalKeepHours = 24 * 365;
    public const int DefaultMaxUploadMbps = 16;
    public const int MaxUploadMbpsLimit = 10_000;

    public bool Enabled { get; init; }
    public string Endpoint { get; init; } = "";
    public string Region { get; init; } = AircheckS3SettingsStore.DefaultRegion;
    public string Bucket { get; init; } = "";
    public string Prefix { get; init; } = "";
    public string AccessKey { get; init; } = "";
    public string SecretKey { get; init; } = "";
    /// <summary>Vrai : https://service/bucket/objet (MinIO, la plupart des services compatibles) ; faux : https://bucket.service/objet.</summary>
    public bool PathStyle { get; init; } = true;
    /// <summary>Duree pendant laquelle un fichier reste aussi sur le disque une fois sa copie verifiee.</summary>
    public int LocalKeepHours { get; init; } = DefaultLocalKeepHours;
    /// <summary>Plafond de debit des envois et des relectures de verification, en megabits par seconde, pour tout le processus.</summary>
    public int MaxUploadMbps { get; init; } = DefaultMaxUploadMbps;

    public bool HasCredentials => AccessKey.Length > 0 && SecretKey.Length > 0;
    public bool HasLocation => Endpoint.Length > 0 && Bucket.Length > 0;

    /// <summary>Prefixe des objets d'une station : « prefixe/STATION/ ».</summary>
    public string StationPrefix(string stationCode) => (Prefix.Length == 0 ? "" : Prefix + "/") + stationCode + "/";

    /// <summary>« prefixe/STATION/aaaa-MM-jj/HH.mp3 ».</summary>
    public string KeyFor(string stationCode, DateOnly date, int hour, string extension)
        => StationPrefix(stationCode) + date.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture) + "/" + hour.ToString("00", CultureInfo.InvariantCulture) + extension;

    /// <summary>
    /// Lit une cle du bucket : seule la forme exacte « prefixe/STATION/aaaa-MM-jj/HH.ext » est reconnue. C'est ce qui borne la purge distante : rien d'autre n'est jamais efface, meme sous le prefixe.
    /// </summary>
    public bool TryParseKey(string key, string stationCode, string extension, out DateOnly date, out int hour)
    {
        date = default;
        hour = 0;
        string prefix = StationPrefix(stationCode);
        if (!key.StartsWith(prefix, StringComparison.Ordinal)) return false;
        string rest = key[prefix.Length..];
        // « aaaa-MM-jj/HH.ext » : 10 + 1 + 2 + extension
        if (rest.Length != 13 + extension.Length || rest[10] != '/' || !rest.EndsWith(extension, StringComparison.Ordinal)) return false;
        if (!DateOnly.TryParseExact(rest.AsSpan(0, 10), "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out date)) return false;
        return int.TryParse(rest.AsSpan(11, 2), NumberStyles.None, CultureInfo.InvariantCulture, out hour) && hour <= 23;
    }

    /// <summary>Change quand il faut un autre client S3 ; contient le secret : ne sort jamais de cet objet que par comparaison.</summary>
    internal string ConnectionKey => string.Join('\n', Endpoint, Region, Bucket, Prefix, AccessKey, SecretKey, PathStyle ? "1" : "0");

    /// <summary>Change quand l'emplacement des objets change.</summary>
    internal string LocationKey => string.Join('\n', Endpoint, Bucket, Prefix);

    public override string ToString() => $"S3 {Endpoint} bucket {Bucket} préfixe « {Prefix} »{(Enabled ? "" : " (désactivé)")}";
}

/// <summary>Saisie de l'administration. <paramref name="SecretKey"/> nulle ou vide : garder la cle enregistree.</summary>
public sealed record AircheckS3Input(bool Enabled, string? Endpoint, string? Region, string? Bucket, string? Prefix, string? AccessKey, string? SecretKey, bool PathStyle, int LocalKeepHours, int MaxUploadMbps);

/// <summary>Ce qu'on a lu en base : les reglages, ou le fait qu'il n'y en a pas ; <see cref="SecretProblem"/> dit pourquoi la cle secrete enregistree ne se relit pas.</summary>
public sealed record AircheckS3Loaded(AircheckS3Settings? Settings, string? SecretProblem)
{
    public bool HasStoredSecret => Settings is { SecretKey.Length: > 0 } || SecretProblem is not null;
}

/// <summary>
/// Reglages en base (ServerSettings, une seule ligne JSON : un autre processus ne lit jamais une moitie de reglage), cle secrete chiffree. Modele des webhooks d'alerte pour le reste : ecriture seule,
/// champ vide = inchangee, messages d'erreur qui ne recopient jamais une saisie.
/// </summary>
public sealed partial class AircheckS3SettingsStore
{
    public const string SettingKey = "airchecks.s3";
    /// <summary>Region par defaut du protocole S3 : les services compatibles qui n'en ont pas l'acceptent.</summary>
    public const string DefaultRegion = "us-east-1";
    private const string SecretPurpose = "airchecks.s3.secretKey";
    private const int MaxEndpoint = 256;
    private const int MaxPrefix = 256;
    private const int MaxKey = 256;

    private static readonly JsonSerializerOptions Json = new() { DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull };

    private sealed record Stored(bool Enabled, string Endpoint, string Region, string Bucket, string Prefix, string AccessKey, string? SecretKey, bool PathStyle, int LocalKeepHours, int MaxUploadMbps);

    private readonly ServerSettingsStore _settings;
    private readonly ServerSecretBox? _secrets;

    public AircheckS3SettingsStore(Func<RadioDbContext> db, ServerSecretBox? secrets)
    {
        _settings = new ServerSettingsStore(db);
        _secrets = secrets;
    }

    /// <summary>Peut-on enregistrer une cle secrete ? Null : oui ; sinon la raison.</summary>
    public string? SecretsProblem => _secrets is null ? "Aucune clé de chiffrement n'est disponible sur ce processus." : _secrets.Problem;

    public async Task<AircheckS3Loaded> LoadAsync(CancellationToken ct = default)
    {
        string? json = await _settings.GetAsync(SettingKey, ct);
        if (string.IsNullOrWhiteSpace(json)) return new AircheckS3Loaded(null, null);
        Stored? stored;
        try { stored = JsonSerializer.Deserialize<Stored>(json, Json); }
        catch (JsonException) { return new AircheckS3Loaded(null, "Réglages S3 illisibles en base : enregistrez-les à nouveau."); }
        if (stored is null) return new AircheckS3Loaded(null, null);
        string secret = "";
        string? problem = null;
        if (!string.IsNullOrEmpty(stored.SecretKey) && !(_secrets?.TryUnprotect(stored.SecretKey, SecretPurpose, out secret) ?? false))
        {
            secret = "";
            problem = "La clé secrète enregistrée ne se déchiffre pas ici (clé de chiffrement RADIO_SECRETS_KEY ou secrets.key absente ou différente) : saisissez-la à nouveau.";
        }
        return new AircheckS3Loaded(new AircheckS3Settings
        {
            Enabled = stored.Enabled,
            Endpoint = stored.Endpoint,
            Region = stored.Region,
            Bucket = stored.Bucket,
            Prefix = stored.Prefix,
            AccessKey = stored.AccessKey,
            SecretKey = secret,
            PathStyle = stored.PathStyle,
            LocalKeepHours = stored.LocalKeepHours,
            MaxUploadMbps = stored.MaxUploadMbps,
        }, problem);
    }

    /// <summary>
    /// Saisie validee et mise en forme, sans rien enregistrer (bouton de test, enregistrement). Cle secrete vide : celle enregistree. <see cref="ArgumentException"/> : le message ne recopie jamais la saisie.
    /// </summary>
    public AircheckS3Settings Resolve(AircheckS3Input input, AircheckS3Loaded loaded)
    {
        string endpoint = NormalizeEndpoint(input.Endpoint);
        string bucket = (input.Bucket ?? "").Trim();
        if (!BucketPattern().IsMatch(bucket)) throw new ArgumentException("Nom de bucket refusé : de 3 à 63 caractères, lettres, chiffres, points et tirets.");
        string region = (input.Region ?? "").Trim();
        if (region.Length == 0) region = DefaultRegion;
        if (!RegionPattern().IsMatch(region)) throw new ArgumentException("Région refusée : lettres, chiffres et tirets.");
        string accessKey = (input.AccessKey ?? "").Trim();
        if (accessKey.Length == 0) throw new ArgumentException("Saisissez la clé d'accès.");
        if (accessKey.Length > MaxKey || accessKey.Any(char.IsWhiteSpace)) throw new ArgumentException("Clé d'accès refusée : sans espace, 256 caractères au plus.");
        if (input.LocalKeepHours is < 0 or > AircheckS3Settings.MaxLocalKeepHours) throw new ArgumentException($"Conservation locale de 0 à {AircheckS3Settings.MaxLocalKeepHours} heures.");
        if (input.MaxUploadMbps is < 1 or > AircheckS3Settings.MaxUploadMbpsLimit) throw new ArgumentException($"Débit maximal de 1 à {AircheckS3Settings.MaxUploadMbpsLimit} Mb/s.");
        string typed = (input.SecretKey ?? "").Trim();
        if (typed.Length > MaxKey || typed.Any(char.IsWhiteSpace)) throw new ArgumentException("Clé secrète refusée : sans espace, 256 caractères au plus.");
        string secret = typed.Length > 0 ? typed : loaded.Settings?.SecretKey ?? "";
        return new AircheckS3Settings
        {
            Enabled = input.Enabled,
            Endpoint = endpoint,
            Region = region,
            Bucket = bucket,
            Prefix = NormalizePrefix(input.Prefix),
            AccessKey = accessKey,
            SecretKey = secret,
            PathStyle = input.PathStyle,
            LocalKeepHours = input.LocalKeepHours,
            MaxUploadMbps = input.MaxUploadMbps,
        };
    }

    /// <summary>Enregistre. Rend les reglages et le texte d'audit, qui dit ce qui est regle et que les cles changent, jamais leur valeur.</summary>
    public async Task<(AircheckS3Settings Settings, string Audit)> SaveAsync(AircheckS3Input input, CancellationToken ct = default)
    {
        var before = await LoadAsync(ct);
        var settings = Resolve(input, before);
        bool secretTyped = !string.IsNullOrWhiteSpace(input.SecretKey);
        if (settings.SecretKey.Length == 0)
            throw new ArgumentException(before.SecretProblem is { Length: > 0 } unreadable ? unreadable : "Saisissez la clé secrète.");
        if (SecretsProblem is { } problem) throw new ArgumentException($"Clé secrète non enregistrée : {problem}");
        var stored = new Stored(settings.Enabled, settings.Endpoint, settings.Region, settings.Bucket, settings.Prefix, settings.AccessKey, _secrets!.Protect(settings.SecretKey, SecretPurpose),
            settings.PathStyle, settings.LocalKeepHours, settings.MaxUploadMbps);
        await _settings.SetAsync(SettingKey, JsonSerializer.Serialize(stored, Json), ct);
        var old = before.Settings;
        string audit = $"{(settings.Enabled ? "actif" : "désactivé")}, adresse {settings.Endpoint}, région {settings.Region}, bucket {settings.Bucket}, préfixe « {settings.Prefix} », "
            + $"style de chemin {(settings.PathStyle ? "oui" : "non")}, conservation locale {settings.LocalKeepHours} h, débit {settings.MaxUploadMbps} Mb/s"
            + (old is not null && old.AccessKey != settings.AccessKey ? " · clé d'accès modifiée" : "")
            + (old is not null && secretTyped ? " · clé secrète modifiée" : "") + (old is null ? " (création)" : "");
        return (settings, audit);
    }

    /// <summary>Retire les reglages et la cle. Rien n'est efface du bucket ; vrai si des reglages existaient.</summary>
    public Task<bool> RemoveAsync(CancellationToken ct = default) => _settings.RemoveAsync(SettingKey, ct);

    private static string NormalizeEndpoint(string? value)
    {
        const string refused = "Adresse du service refusée : il faut une adresse http ou https complète, sans identifiant, sans chemin ni paramètre (https://s3.exemple.org).";
        string text = (value ?? "").Trim();
        if (text.Length == 0) throw new ArgumentException("Saisissez l'adresse du service.");
        if (text.Length > MaxEndpoint || !Uri.TryCreate(text, UriKind.Absolute, out var uri)) throw new ArgumentException(refused);
        if (uri.Scheme is not ("http" or "https") || uri.UserInfo.Length > 0 || uri.Query.Length > 0 || uri.Fragment.Length > 0 || uri.AbsolutePath != "/") throw new ArgumentException(refused);
        return uri.GetLeftPart(UriPartial.Authority);
    }

    private static string NormalizePrefix(string? value)
    {
        string prefix = (value ?? "").Trim().Trim('/');
        if (prefix.Length > MaxPrefix || !PrefixPattern().IsMatch(prefix) || prefix.Split('/').Any(p => p is "" or "." or ".."))
        {
            if (prefix.Length > 0) throw new ArgumentException("Préfixe refusé : lettres, chiffres, points, tirets et barres obliques, sans « .. ».");
        }
        return prefix;
    }

    [GeneratedRegex(@"^[A-Za-z0-9][A-Za-z0-9._-]{1,61}[A-Za-z0-9]$", RegexOptions.CultureInvariant)] private static partial Regex BucketPattern();
    [GeneratedRegex(@"^[A-Za-z0-9-]{1,64}$", RegexOptions.CultureInvariant)] private static partial Regex RegionPattern();
    [GeneratedRegex(@"^[A-Za-z0-9._/-]*$", RegexOptions.CultureInvariant)] private static partial Regex PrefixPattern();
}
