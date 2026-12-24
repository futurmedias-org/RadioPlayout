using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Encoders;

/// <summary>Profils d'encodeurs et reglages now-playing d'une station, en base. Validation avant ecriture.</summary>
public sealed class EncoderProfileService
{
    private readonly Func<RadioDbContext> _db;

    public EncoderProfileService(Func<RadioDbContext> db) => _db = db;

    public async Task<EncoderProfileDto> SaveAsync(EncoderProfileDto dto, CancellationToken ct = default)
    {
        Validate(dto);
        if (dto.ServerKind == StreamServerKind.Icecast2) dto = dto with { Mount = Slash(dto.Mount)!, MetadataMount = Slash(dto.MetadataMount) };
        using var db = _db();
        var row = dto.Id > 0
            ? await db.EncoderProfiles.FirstOrDefaultAsync(r => r.Id == dto.Id && r.StationId == dto.StationId, ct)
            : await db.EncoderProfiles.FirstOrDefaultAsync(r => r.StationId == dto.StationId && r.Name == dto.Name, ct);
        if (row is not null) await CheckRelaysAfterChangeAsync(db, row, dto, ct);
        if (row is null) { row = new EncoderProfileRow { StationId = dto.StationId }; db.EncoderProfiles.Add(row); }
        row.Apply(dto);
        await db.SaveChangesAsync(ct);
        return row.ToDto();
    }

    public async Task<List<EncoderProfileDto>> GetAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == stationId).OrderBy(r => r.Name).ToListAsync(ct)).Select(r => r.ToDto()).ToList();
    }

    /// <summary>Les sorties que le serveur encode lui-meme : les sorties relayees (ADR-0051) sont tenues par le processus de secours.</summary>
    public async Task<List<EncoderProfileDto>> GetServerEncodersAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == stationId && r.RelayFromMount == null).OrderBy(r => r.Name).ToListAsync(ct)).Select(r => r.ToDto()).ToList();
    }

    /// <summary>Sorties relayees de la station : identifiant de la sortie, montage local recopie.</summary>
    public async Task<Dictionary<long, string>> GetRelaysAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == stationId && r.RelayFromMount != null).ToDictionaryAsync(r => r.Id, r => r.RelayFromMount!, ct);
    }

    /// <summary>Nombre de relais actifs : chacun est un auditeur du montage local, a retirer du compte des auditeurs.</summary>
    public async Task<int> CountActiveRelaysAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.EncoderProfiles.AsNoTracking().CountAsync(r => r.StationId == stationId && r.RelayFromMount != null && r.IsEnabled, ct);
    }

    /// <summary>
    /// Pose ou retire (null, « - », « off ») le relais d'une sortie depuis un montage local (ADR-0051). Leve ArgumentException, sans rien ecrire, si le format
    /// differe ou si le montage n'existe pas. Retourne le montage retenu.
    /// </summary>
    public async Task<string?> SetRelayAsync(int stationId, string name, string? mount, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.EncoderProfiles.Where(r => r.StationId == stationId).ToListAsync(ct);
        var row = rows.FirstOrDefault(r => r.Name == name) ?? throw new ArgumentException($"Sortie inconnue : {name}");
        string? wanted = RelayRules.Normalize(mount);
        if (wanted is not null)
        {
            if (rows.Any(r => r.Id != row.Id && r.RelayFromMount is not null && r.ServerKind == row.ServerKind && r.Host == row.Host && r.Port == row.Port && r.Mount == row.Mount))
                throw new ArgumentException($"Une autre sortie relaie déjà vers {row.Host}:{row.Port}{row.Mount}.");
            var source = RelayRules.FindSource(rows.Select(r => r.ToDto()), wanted, row.Id);
            bool sourceIsRelayed = source is not null && rows.First(r => r.Id == source.Id).RelayFromMount is not null;
            if (RelayRules.Refusal(row.ToDto(), source, wanted, sourceIsRelayed) is { } refusal) throw new ArgumentException("Relais refusé : " + refusal);
            if (rows.Any(r => string.Equals(RelayRules.Normalize(r.RelayFromMount), Slash(row.Mount), StringComparison.Ordinal) && r.ServerKind == StreamServerKind.Icecast2 && row.ServerKind == StreamServerKind.Icecast2))
                throw new ArgumentException($"Relais refusé : d'autres sorties recopient déjà le montage {row.Mount} de « {row.Name} ».");
        }
        if (row.RelayFromMount == wanted) return wanted;
        row.RelayFromMount = wanted;
        row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return wanted;
    }

    /// <summary>
    /// Une sortie change alors qu'un relais depend d'elle (elle est relayee, ou elle est la source d'un relais) : refus clair si le format ne colle plus,
    /// plutot qu'un relais que le processus de secours refuserait ensuite de lancer (ADR-0051).
    /// </summary>
    private static async Task CheckRelaysAfterChangeAsync(RadioDbContext db, EncoderProfileRow row, EncoderProfileDto updated, CancellationToken ct)
    {
        var rows = await db.EncoderProfiles.AsNoTracking().Where(r => r.StationId == row.StationId).ToListAsync(ct);
        var withChange = rows.Select(r => r.Id == row.Id ? updated with { Id = row.Id } : r.ToDto()).ToList();
        if (row.RelayFromMount is { } from)
        {
            var source = RelayRules.FindSource(withChange, from, row.Id);
            if (RelayRules.Refusal(updated with { Id = row.Id }, source, from) is { } refusal)
                throw new ArgumentException($"Sortie relayée depuis {from} : {refusal} Retirez d'abord le relais.");
        }
        string? ownMount = RelayRules.Normalize(row.Mount);
        if (ownMount is null || row.ServerKind != StreamServerKind.Icecast2) return;
        foreach (var relayed in rows.Where(r => r.Id != row.Id && r.RelayFromMount == ownMount))
        {
            string? mount = RelayRules.Normalize(updated.Mount);
            if (mount != ownMount) throw new ArgumentException($"La sortie « {relayed.Name} » recopie le montage {ownMount} : retirez d'abord son relais.");
            if (RelayRules.Refusal(relayed.ToDto(), updated with { Id = row.Id }, ownMount) is { } refusal)
                throw new ArgumentException($"La sortie « {relayed.Name} » recopie ce montage : {refusal} Retirez d'abord son relais.");
        }
    }

    public async Task<bool> DeleteAsync(int stationId, string name, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.EncoderProfiles.FirstOrDefaultAsync(r => r.StationId == stationId && r.Name == name, ct);
        if (row is null) return false;
        db.EncoderProfiles.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    public async Task<bool> SetEnabledAsync(int stationId, string name, bool enabled, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.EncoderProfiles.FirstOrDefaultAsync(r => r.StationId == stationId && r.Name == name, ct);
        if (row is null) return false;
        row.IsEnabled = enabled;
        row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return true;
    }

    // ------------------------------------------------------------------ sorties de diffusion vues du poste (ADR-0041, contrat 1.7)

    /// <summary>Profil vu du poste : sans le mot de passe (seulement s'il y en a un), avec l'etat du flux s'il tourne.</summary>
    public static BroadcastOutputDto ToOutput(EncoderProfileDto p, EncoderStatusDto? status) => new(p.Id, p.Name, p.IsEnabled, p.ServerKind, p.Host, p.Port, p.Mount, p.User,
        !string.IsNullOrEmpty(p.Password), p.Codec, p.BitrateKbps, p.SampleRate, p.Channels, p.StreamName, p.Description, p.Genre, p.Url, p.IsPublic, p.MetadataMode,
        p.MetadataDelaySeconds, p.MetadataMount, p.SignalSource, status);

    public async Task<EncoderProfileDto?> GetByIdAsync(int stationId, long id, CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.EncoderProfiles.AsNoTracking().FirstOrDefaultAsync(r => r.Id == id && r.StationId == stationId, ct))?.ToDto();
    }

    /// <summary>
    /// Profil complet a partir de ce qu'envoie le poste : mot de passe null = celui deja enregistre ; processeur externe et arguments FFmpeg
    /// (reglages de la ligne de commande) gardes. Rien n'est ecrit. Leve ArgumentException pour une sortie inconnue ou invalide.
    /// </summary>
    public async Task<EncoderProfileDto> ResolveOutputAsync(int stationId, BroadcastOutputUpsertDto d, CancellationToken ct = default)
    {
        EncoderProfileDto? existing = null;
        if (d.Id > 0) existing = await GetByIdAsync(stationId, d.Id, ct) ?? throw new ArgumentException("Sortie introuvable : actualisez la liste.");
        static string? Clean(string? s) => string.IsNullOrWhiteSpace(s) ? null : s.Trim();
        var p = new EncoderProfileDto(existing?.Id ?? 0, stationId, (d.Name ?? "").Trim(), d.IsEnabled, d.ServerKind, (d.Host ?? "").Trim(), d.Port,
            d.ServerKind == StreamServerKind.Icecast2 ? (Slash(d.Mount) ?? "") : (d.Mount ?? "").Trim(), Clean(d.User) ?? "source", d.Password ?? existing?.Password ?? "",
            d.Codec, d.BitrateKbps, d.SampleRate, d.Channels, Clean(d.StreamName), Clean(d.Description), Clean(d.Genre), Clean(d.Url), d.IsPublic, d.MetadataMode,
            d.MetadataDelaySeconds, existing?.ProcessorCommand, existing?.ExtraFfmpegArgs, Clean(d.MetadataMount), d.SignalSource);
        Validate(p);
        if (p.Name.Length > 64) throw new ArgumentException("Nom de sortie : 64 caractères au plus.");
        return p;
    }

    /// <summary>Enregistre une sortie (creation ou modification) ; refuse un nom deja pris par une autre sortie (409).</summary>
    public async Task<EncoderProfileDto> SaveOutputAsync(int stationId, BroadcastOutputUpsertDto d, CancellationToken ct = default)
    {
        var p = await ResolveOutputAsync(stationId, d, ct);
        using (var db = _db())
        {
            if (await db.EncoderProfiles.AsNoTracking().AnyAsync(r => r.StationId == stationId && r.Name == p.Name && r.Id != p.Id, ct))
                throw new InvalidOperationException($"Une sortie s'appelle déjà « {p.Name} » : choisissez un autre nom.");
        }
        return await SaveAsync(p, ct);
    }

    public async Task<EncoderProfileDto?> DeleteByIdAsync(int stationId, long id, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.EncoderProfiles.FirstOrDefaultAsync(r => r.Id == id && r.StationId == stationId, ct);
        if (row is null) return null;
        var dto = row.ToDto();
        db.EncoderProfiles.Remove(row);
        await db.SaveChangesAsync(ct);
        return dto;
    }

    public async Task<NowPlayingOptions> GetNowPlayingAsync(int stationId, string stationCode, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.NowPlayingSettings.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct);
        return row is null ? new NowPlayingOptions(DefaultDisplay: stationCode) : ToOptions(row, stationCode);
    }

    public async Task SaveNowPlayingAsync(int stationId, NowPlayingOptions options, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.NowPlayingSettings.FirstOrDefaultAsync(r => r.StationId == stationId, ct);
        if (row is null) { row = new NowPlayingSettingsRow { StationId = stationId }; db.NowPlayingSettings.Add(row); }
        row.TitleFormat = options.TitleFormat; row.DefaultDisplay = options.DefaultDisplay; row.Kinds = string.Join(',', options.KindsValue); row.ResetOnOtherKinds = options.ResetOnOtherKinds;
        row.TextFile = options.TextFile; row.JsonFile = options.JsonFile; row.XmlFile = options.XmlFile; row.WebhookUrl = options.WebhookUrl; row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
    }

    /// <summary>Ligne brute de titrage pour l'ecran d'administration (texte par defaut vide = code de la station) ; null quand la station garde les valeurs par defaut.</summary>
    public async Task<NowPlayingSettingsRow?> GetNowPlayingRowAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return await db.NowPlayingSettings.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct);
    }

    /// <summary>
    /// Titrage regle depuis l'administration : format, texte par defaut, natures titrees et comportement des autres. Les fichiers et le webhook
    /// (reglables par l'API et la CLI) restent tels quels. Retourne les reglages enregistres.
    /// </summary>
    public async Task<NowPlayingOptions> SaveNowPlayingDisplayAsync(int stationId, string stationCode, string titleFormat, string? defaultDisplay, IReadOnlyCollection<ItemKind> kinds, bool resetOnOtherKinds, CancellationToken ct = default)
    {
        titleFormat = (titleFormat ?? "").Trim();
        defaultDisplay = string.IsNullOrWhiteSpace(defaultDisplay) ? null : defaultDisplay.Trim();
        if (titleFormat.Length == 0) throw new ArgumentException("Format du titre obligatoire (par exemple « {artist} - {title} »).");
        if (titleFormat.Length > 128) throw new ArgumentException("Format du titre : 128 caractères au plus.");
        if (defaultDisplay is { Length: > 128 }) throw new ArgumentException("Texte par défaut : 128 caractères au plus.");
        if (kinds.Count == 0) throw new ArgumentException("Cochez au moins une nature d'élément : sans elle, le titre ne changerait plus jamais.");
        using var db = _db();
        var row = await db.NowPlayingSettings.FirstOrDefaultAsync(r => r.StationId == stationId, ct);
        if (row is null) { row = new NowPlayingSettingsRow { StationId = stationId }; db.NowPlayingSettings.Add(row); }
        row.TitleFormat = titleFormat; row.DefaultDisplay = defaultDisplay; row.ResetOnOtherKinds = resetOnOtherKinds;
        row.Kinds = string.Join(',', kinds.Distinct().OrderBy(k => (int)k)); row.UpdatedAtUtc = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return ToOptions(row, stationCode);
    }

    /// <summary>
    /// Ligne en base vers les options. Une nature inconnue (ecrite par un serveur plus recent) est ignoree ; si aucune n'est reconnue alors
    /// que la ligne en nomme, la musique seule (la valeur par defaut) plutot qu'un titre qui ne changerait plus jamais.
    /// </summary>
    public static NowPlayingOptions ToOptions(NowPlayingSettingsRow r, string stationCode)
    {
        var names = r.Kinds.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        var kinds = names.Select(k => Enum.TryParse<ItemKind>(k, true, out var kind) && Enum.IsDefined(kind) ? kind : (ItemKind?)null).OfType<ItemKind>().Distinct().ToList();
        if (kinds.Count == 0 && names.Length > 0) kinds.Add(ItemKind.Music);
        return new(r.TitleFormat, r.DefaultDisplay ?? stationCode, kinds, r.TextFile, r.JsonFile, r.XmlFile, r.WebhookUrl, r.ResetOnOtherKinds);
    }

    public static void Validate(EncoderProfileDto d)
    {
        if (string.IsNullOrWhiteSpace(d.Name)) throw new ArgumentException("Nom d'encodeur obligatoire.");
        if (string.IsNullOrWhiteSpace(d.Host)) throw new ArgumentException("Hôte obligatoire.");
        if (d.Port is < 1 or > 65535) throw new ArgumentException("Port invalide.");
        if (d.BitrateKbps is < 16 or > 512) throw new ArgumentException("Débit entre 16 et 512 kb/s.");
        if (d.SampleRate is not (44100 or 48000)) throw new ArgumentException("Fréquence d'échantillonnage : 44100 ou 48000.");
        if (d.Channels is not (1 or 2)) throw new ArgumentException("Canaux : 1 ou 2.");
        if (d.ServerKind == StreamServerKind.Icecast2 && string.IsNullOrWhiteSpace(d.Mount)) throw new ArgumentException("Point de montage obligatoire pour Icecast.");
        if (d.MetadataMode == MetadataMode.Delayed && d.MetadataDelaySeconds is < 0 or > 120) throw new ArgumentException("Délai de métadonnées entre 0 et 120 s.");
        if (d.Codec is StreamCodec.Opus or StreamCodec.Flac && d.ServerKind == StreamServerKind.Shoutcast) throw new ArgumentException("SHOUTcast n'accepte ni Opus ni FLAC (MP3 ou AAC).");
        if (!string.IsNullOrWhiteSpace(d.MetadataMount) && d.ServerKind != StreamServerKind.Icecast2) throw new ArgumentException("Le mount des titres (--metadata-mount) ne vaut que pour Icecast.");
        // Icecast ignore /admin/metadata sur un mount Ogg : un flux FLAC n'a de titres que si un mount public les recoit (par exemple tenu par un traitement externe qui relit le flux FLAC).
        if (d.Codec == StreamCodec.Flac && d.MetadataMode != MetadataMode.Off && string.IsNullOrWhiteSpace(d.MetadataMount))
            throw new ArgumentException("Sur un flux FLAC (Ogg), Icecast ignore la mise à jour de titre : indiquez le mount public qui les reçoit (--metadata-mount /live) ou --metadata off.");
    }

    /// <summary>« /live » depuis « live » ou « /live » ; null si vide.</summary>
    private static string? Slash(string? mount) => string.IsNullOrWhiteSpace(mount) ? null : "/" + mount.Trim().TrimStart('/');

    /// <summary>
    /// Construit le profil a partir des options de la ligne de commande (« encoder add ») : une option absente garde la valeur du profil
    /// existant du meme nom, sinon la valeur par defaut. --codec mp3|aac|opus|flac ; --metadata off|immediate|delayed ;
    /// --metadata-mount /live (mount public des titres ; « - » l'efface) ; --source traite|brut (ADR-0041). Leve ArgumentException avec un message lisible.
    /// </summary>
    public static EncoderProfileDto FromOptions(int stationId, string stationName, string name, IReadOnlyDictionary<string, string> opts, EncoderProfileDto? existing)
    {
        var kind = opts.TryGetValue("kind", out var k) ? (k.StartsWith("shout", StringComparison.OrdinalIgnoreCase) ? StreamServerKind.Shoutcast : StreamServerKind.Icecast2) : existing?.ServerKind ?? StreamServerKind.Icecast2;
        var codec = opts.TryGetValue("codec", out var c) ? StreamCodecs.Parse(c) : existing?.Codec ?? StreamCodec.Mp3;
        var mode = opts.TryGetValue("metadata", out var md) ? ParseMetadataMode(md) : existing?.MetadataMode ?? MetadataMode.Delayed;
        var source = opts.TryGetValue("source", out var src) ? ParseSignalSource(src) : existing?.SignalSource ?? EncoderSignalSource.Processed;
        string? metadataMount = opts.TryGetValue("metadata-mount", out var mm) ? (string.IsNullOrWhiteSpace(mm) || mm.Trim() is "-" or "none" ? null : mm.Trim()) : existing?.MetadataMount;
        return new EncoderProfileDto(existing?.Id ?? 0, stationId, name, !opts.ContainsKey("disabled") && (existing?.IsEnabled ?? true), kind,
            opts.GetValueOrDefault("host") ?? existing?.Host ?? "localhost", Int(opts, "port", existing?.Port ?? 8000), opts.GetValueOrDefault("mount") ?? existing?.Mount ?? "/live",
            opts.GetValueOrDefault("user") ?? existing?.User ?? "source", opts.GetValueOrDefault("password") ?? existing?.Password ?? "", codec, Int(opts, "bitrate", existing?.BitrateKbps ?? 128),
            Int(opts, "rate", existing?.SampleRate ?? 48000), opts.ContainsKey("mono") ? 1 : existing?.Channels ?? 2,
            opts.GetValueOrDefault("stream-name") ?? existing?.StreamName ?? stationName, opts.GetValueOrDefault("description") ?? existing?.Description, opts.GetValueOrDefault("genre") ?? existing?.Genre,
            opts.GetValueOrDefault("url") ?? existing?.Url, opts.ContainsKey("public") || (existing?.IsPublic ?? false), mode, Int(opts, "delay", existing?.MetadataDelaySeconds ?? 8),
            opts.GetValueOrDefault("processor") ?? existing?.ProcessorCommand, opts.GetValueOrDefault("ffmpeg-args") ?? existing?.ExtraFfmpegArgs, metadataMount, source);
    }

    /// <summary>« traite » / « traité » / « processed » ou « brut » / « dry » (ADR-0041).</summary>
    public static EncoderSignalSource ParseSignalSource(string text) => text.Trim().ToLowerInvariant() switch
    {
        "traite" or "traité" or "processed" or "stereotool" => EncoderSignalSource.Processed,
        "brut" or "dry" or "raw" => EncoderSignalSource.Dry,
        _ => throw new ArgumentException($"Signal inconnu : « {text} » (traité ou brut)."),
    };

    /// <summary>Libelle francais du signal d'un encodeur.</summary>
    public static string SignalLabel(EncoderSignalSource s) => s == EncoderSignalSource.Dry ? "brut" : "traité";

    private static MetadataMode ParseMetadataMode(string text)
        => Enum.TryParse(text.Trim(), true, out MetadataMode mode) && Enum.IsDefined(mode) && !char.IsDigit(text.Trim()[0]) ? mode : throw new ArgumentException($"Mode de métadonnées inconnu : « {text} » (off, immediate ou delayed).");

    private static int Int(IReadOnlyDictionary<string, string> o, string key, int fallback)
        => int.TryParse(o.GetValueOrDefault(key), NumberStyles.Integer, CultureInfo.InvariantCulture, out var v) ? v : fallback;
}
