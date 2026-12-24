using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Encoders;

/// <summary>
/// Icecast « maison » connu du serveur (ADR-0049) : celui du chart Helm (<c>icecast.enabled</c>, variables remplies par le chart) ou tout
/// Icecast declare par <c>RADIO_ICECAST_HOST</c>, <c>RADIO_ICECAST_PORT</c> (8000), <c>RADIO_ICECAST_SOURCE_PASSWORD</c>,
/// <c>RADIO_ICECAST_SOURCE_USER</c> (source) et <c>RADIO_ICECAST_PUBLIC_URL</c> (adresse publique des points de montage, facultative).
/// Chaque station hebergee y diffuse sur <c>/&lt;code en minuscules&gt;</c>.
/// </summary>
public sealed record HouseIcecastOptions(string Host, int Port = 8000, string? SourcePassword = null, string? PublicUrl = null, string SourceUser = "source")
{
    /// <summary>Nom de l'encodeur cree automatiquement (« web-auto » si une autre sortie porte deja ce nom).</summary>
    public const string EncoderName = "web";
    public const string FallbackEncoderName = "web-auto";
    public const int BitrateKbps = 128;

    /// <summary>Lit les variables (sans le prefixe RADIO_) ; null sans hote.</summary>
    public static HouseIcecastOptions? FromConfig(Func<string, string?> get)
    {
        string? host = get("ICECAST_HOST")?.Trim();
        if (string.IsNullOrEmpty(host)) return null;
        int port = int.TryParse(get("ICECAST_PORT"), NumberStyles.Integer, CultureInfo.InvariantCulture, out var p) && p is > 0 and < 65536 ? p : 8000;
        string? password = get("ICECAST_SOURCE_PASSWORD");
        string? publicUrl = get("ICECAST_PUBLIC_URL")?.Trim();
        string? user = get("ICECAST_SOURCE_USER")?.Trim();
        return new HouseIcecastOptions(host, port, string.IsNullOrEmpty(password) ? null : password,
            string.IsNullOrEmpty(publicUrl) ? null : publicUrl.TrimEnd('/'), string.IsNullOrEmpty(user) ? "source" : user);
    }

    /// <summary>Point de montage d'une station : « /radio » pour RADIO.</summary>
    public static string MountFor(string stationCode) => "/" + stationCode.Trim().ToLowerInvariant();

    /// <summary>Adresse publique du flux d'une station (« https://flux.example.org/radio ») ; null sans adresse publique connue.</summary>
    public string? PublicUrlFor(string stationCode) => PublicUrl is null ? null : PublicUrl + MountFor(stationCode);

    /// <summary>Vrai si la sortie vise cet Icecast : Icecast 2, meme port, meme hote (ou son nom complet « hote.namespace.svc… »).</summary>
    public bool Targets(EncoderProfileDto p) => p.ServerKind == StreamServerKind.Icecast2 && p.Port == Port && HostMatches(p.Host);

    /// <summary>Adresse d'ecoute d'une sortie vers cet Icecast (« https://flux.example.org/radio ») ; null pour une autre cible, ou sans adresse publique connue.</summary>
    public string? ListenUrl(EncoderProfileDto p) => PublicUrl is not null && Targets(p) ? PublicUrl + "/" + p.Mount.TrimStart('/') : null;

    /// <summary>
    /// Vrai si l'adresse enregistree vient d'une ancienne adresse publique du serveur : elle finit par le point de montage, sans etre l'adresse actuelle. Un site saisi a la main
    /// (« https://radio.example.com ») n'y ressemble pas et n'est jamais remplace.
    /// </summary>
    public bool ListenUrlOutdated(EncoderProfileDto p) => ListenUrl(p) is { } current && p.Url is { } url
        && !url.Equals(current, StringComparison.OrdinalIgnoreCase) && url.TrimEnd('/').EndsWith("/" + p.Mount.TrimStart('/'), StringComparison.OrdinalIgnoreCase);

    private bool HostMatches(string host)
    {
        string h = (host ?? "").Trim();
        return h.Equals(Host, StringComparison.OrdinalIgnoreCase) || h.StartsWith(Host + ".", StringComparison.OrdinalIgnoreCase);
    }

    public override string ToString() => $"{Host}:{Port}" + (PublicUrl is null ? "" : $", public {PublicUrl}") + (SourcePassword is null ? ", sans mot de passe source" : "");
}

/// <summary>Ce que <see cref="HouseIcecast.EnsureEncoderAsync"/> a fait.</summary>
public enum HouseEncoderOutcome { Created, Refreshed, AlreadyPresent, NoPassword }

/// <summary>
/// Encodeur « web » automatique (ADR-0049) : au demarrage d'une station hebergee, si elle n'a encore aucune sortie vers l'Icecast maison (meme
/// hote et port) ni vers son point de montage, une sortie MP3 128 kb/s vers <c>/&lt;code&gt;</c> est creee. Une sortie reglee a la main n'est
/// jamais ecrasee : seule la sortie creee ici, tant que personne ne l'a modifiee (date d'enregistrement inchangee, cle
/// <c>icecast.autoEncoder:CODE</c>), suit un changement d'hote, de port ou de mot de passe de l'Icecast maison. Supprimee a la main, elle revient
/// au prochain demarrage de la station : la desactiver pour s'en passer.
/// </summary>
public sealed class HouseIcecast
{
    private readonly Func<RadioDbContext> _db;
    private readonly HouseIcecastOptions _o;

    public HouseIcecast(Func<RadioDbContext> db, HouseIcecastOptions options)
    {
        _db = db;
        _o = options;
    }

    public HouseIcecastOptions Options => _o;

    /// <summary>Cle de suivi de la sortie creee automatiquement : « identifiant|date d'enregistrement (ticks) ».</summary>
    public static string TrackingKey(string stationCode) => "icecast.autoEncoder:" + stationCode;

    public async Task<(HouseEncoderOutcome Outcome, EncoderProfileDto? Profile)> EnsureEncoderAsync(int stationId, string stationCode, string stationName, CancellationToken ct = default)
    {
        var settings = new ServerSettingsStore(_db);
        string mount = HouseIcecastOptions.MountFor(stationCode);
        List<EncoderProfileRow> rows;
        using (var db = _db()) rows = await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == stationId).ToListAsync(ct);

        // Sortie creee ici et jamais retouchee : elle suit l'Icecast maison (hote, port, mot de passe).
        if (ParseTracking(await settings.GetAsync(TrackingKey(stationCode), ct)) is { } tracked
            && rows.FirstOrDefault(r => r.Id == tracked.Id) is { } auto && auto.UpdatedAtUtc.Ticks == tracked.Ticks)
        {
            bool urlOutdated = _o.ListenUrlOutdated(auto.ToDto());
            bool stale = !auto.Host.Equals(_o.Host, StringComparison.Ordinal) || auto.Port != _o.Port || auto.User != _o.SourceUser
                || (_o.SourcePassword is not null && auto.Password != _o.SourcePassword) || urlOutdated;
            if (!stale) return (HouseEncoderOutcome.AlreadyPresent, auto.ToDto());
            var refreshed = auto.ToDto() with { Host = _o.Host, Port = _o.Port, User = _o.SourceUser, Password = _o.SourcePassword ?? auto.Password, Url = urlOutdated ? _o.ListenUrl(auto.ToDto()) : auto.Url };
            var saved = await new EncoderProfileService(_db).SaveAsync(refreshed, ct);
            await TrackAsync(settings, stationCode, saved.Id, ct);
            return (HouseEncoderOutcome.Refreshed, saved);
        }

        var profiles = rows.Select(r => r.ToDto()).ToList();
        if (profiles.FirstOrDefault(p => _o.Targets(p) || (p.ServerKind == StreamServerKind.Icecast2 && string.Equals(p.Mount, mount, StringComparison.OrdinalIgnoreCase))) is { } existing)
        {
            // Sortie retouchee a la main : rien d'autre ne change, seule une adresse d'ecoute perimee suit l'adresse publique du serveur. Au demarrage de la station, avant ses encodeurs : aucune coupure de plus.
            if (!_o.ListenUrlOutdated(existing)) return (HouseEncoderOutcome.AlreadyPresent, existing);
            return (HouseEncoderOutcome.Refreshed, await new EncoderProfileService(_db).SaveAsync(existing with { Url = _o.ListenUrl(existing) }, ct));
        }
        if (_o.SourcePassword is null) return (HouseEncoderOutcome.NoPassword, null);

        string name = profiles.Any(p => p.Name.Equals(HouseIcecastOptions.EncoderName, StringComparison.OrdinalIgnoreCase)) ? HouseIcecastOptions.FallbackEncoderName : HouseIcecastOptions.EncoderName;
        var dto = new EncoderProfileDto(0, stationId, name, true, StreamServerKind.Icecast2, _o.Host, _o.Port, mount, _o.SourceUser, _o.SourcePassword,
            StreamCodec.Mp3, HouseIcecastOptions.BitrateKbps, 48000, 2, stationName, null, null, _o.PublicUrlFor(stationCode), false, MetadataMode.Delayed, 8,
            null, null, null, EncoderSignalSource.Processed);
        var created = await new EncoderProfileService(_db).SaveAsync(dto, ct);
        await TrackAsync(settings, stationCode, created.Id, ct);
        return (HouseEncoderOutcome.Created, created);
    }

    private async Task TrackAsync(ServerSettingsStore settings, string stationCode, long id, CancellationToken ct)
    {
        // Date relue en base (precision de la colonne : MariaDB garde la microseconde) : c'est elle que la comparaison retrouvera.
        DateTime saved;
        using (var db = _db()) saved = await db.EncoderProfiles.AsNoTracking().Where(r => r.Id == id).Select(r => r.UpdatedAtUtc).FirstAsync(ct);
        await settings.SetAsync(TrackingKey(stationCode), id.ToString(CultureInfo.InvariantCulture) + "|" + saved.Ticks.ToString(CultureInfo.InvariantCulture), ct);
    }

    private static (long Id, long Ticks)? ParseTracking(string? value)
    {
        if (value is null) return null;
        var parts = value.Split('|');
        return parts.Length == 2 && long.TryParse(parts[0], NumberStyles.Integer, CultureInfo.InvariantCulture, out long id)
            && long.TryParse(parts[1], NumberStyles.Integer, CultureInfo.InvariantCulture, out long ticks) ? (id, ticks) : null;
    }

    /// <summary>
    /// Adresse publique du flux d'une station : la premiere sortie active vers l'Icecast maison, prolongee de son point de montage
    /// (<c>RADIO_ICECAST_PUBLIC_URL</c> + mount) ; null sans adresse publique ou sans sortie vers cet Icecast.
    /// </summary>
    public static string? StreamUrl(HouseIcecastOptions? options, IEnumerable<EncoderProfileDto> profiles)
    {
        if (options?.PublicUrl is null) return null;
        var p = profiles.Where(p => p.IsEnabled && options.Targets(p)).OrderBy(p => p.Id).FirstOrDefault();
        return p is null ? null : options.PublicUrl + "/" + p.Mount.TrimStart('/');
    }
}
