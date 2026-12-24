using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Data;
using Radio.Server.Encoders;

namespace Radio.Server.Api;

/// <summary>Refus metier avec un titre court (« rétention invalide ») et une explication : 400 cote API, message cote administration web.</summary>
public sealed class OperationRefusedException : ArgumentException
{
    public OperationRefusedException(string title, string detail) : base(detail) => Title = title;
    public string Title { get; }
}

/// <summary>
/// Operations d'administration partagees par les points d'entree <c>/api</c> (poste) et l'administration web (ADR-0044) : memes regles,
/// memes textes d'audit. Les points d'entree et les pages ne font que traduire l'entree et la sortie.
/// </summary>
internal static class AdminOperations
{
    // ------------------------------------------------------------------ stations (ADR-0049)

    /// <summary>Changements d'une station, pour l'audit : « nom « A » → « B » · fuseau X → Y · activée » ; « inchangée » sinon.</summary>
    public static string StationChangesText(Radio.Server.Core.Administration.StationInfo before, Radio.Server.Core.Administration.StationInfo after)
    {
        var changes = new List<string>();
        if (after.Name != before.Name) changes.Add($"nom « {before.Name} » → « {after.Name} »");
        if (after.TimeZone != before.TimeZone) changes.Add($"fuseau {before.TimeZone} → {after.TimeZone}");
        if (after.IsEnabled != before.IsEnabled) changes.Add(after.IsEnabled ? "activée" : "désactivée");
        return changes.Count == 0 ? "inchangée" : string.Join(" · ", changes);
    }

    /// <summary>Adresse publique du flux de chaque station (Icecast maison connu, sortie active vers lui) ; une requete pour toutes.</summary>
    public static async Task<Dictionary<int, string?>> StreamUrlsAsync(ApiContext c, RadioDbContext ctx, IReadOnlyCollection<int> stationIds, CancellationToken ct = default)
    {
        if (c.Icecast?.PublicUrl is null || stationIds.Count == 0) return new();
        var profiles = (await ctx.EncoderProfiles.AsNoTracking().Where(p => stationIds.Contains(p.StationId)).ToListAsync(ct)).Select(p => p.ToDto()).ToList();
        return stationIds.ToDictionary(id => id, id => HouseIcecast.StreamUrl(c.Icecast, profiles.Where(p => p.StationId == id)));
    }

    /// <summary>
    /// Vue d'administration de l'hebergement (contrat 1.15, GET /api/hosting, page Stations) : etat, raison, flux, encodeurs (station a l'antenne
    /// ici) et 5 derniers incidents de chaque station.
    /// </summary>
    public static async Task<HostingDto> HostingAsync(ApiContext c, IReadOnlyList<Radio.Server.Core.Administration.StationInfo> stations, CancellationToken ct = default)
    {
        using var ctx = c.Db();
        var ids = stations.Select(s => s.Id).ToList();
        var urls = await StreamUrlsAsync(c, ctx, ids, ct);
        var incidents = new Dictionary<int, List<IncidentDto>>();
        foreach (int id in ids)
            incidents[id] = await ctx.Incidents.AsNoTracking().Where(i => i.StationId == id).OrderByDescending(i => i.AtUtc).Take(5)
                .Select(i => new IncidentDto(i.AtUtc, i.Kind, i.Message, i.EntryId, i.Source)).ToListAsync(ct);
        var list = stations.Select(s =>
        {
            var h = c.Hosting.Describe(s.Code, s.IsEnabled);
            var encoders = c.Hosting.Get(s.Code)?.Encoders?.Statuses ?? (IReadOnlyList<EncoderStatusDto>)Array.Empty<EncoderStatusDto>();
            return new StationHostingDto(s.Id, s.Code, s.Name, s.TimeZone, s.IsEnabled, s.MediaCount, h.Hosted, h.State, h.Reason, h.SinceUtc, urls.GetValueOrDefault(s.Id),
                encoders, incidents.TryGetValue(s.Id, out var inc) ? inc : new List<IncidentDto>());
        }).ToList();
        return new HostingDto(c.Hosting.Mode, c.Hosting.MaxStations, c.Hosting.Runtimes.Count, list);
    }

    // ------------------------------------------------------------------ piges (logger d'antenne)

    /// <summary>Le logger fait foi quand il tourne ; sans lui (--no-logger), la valeur en base ; sinon les defauts (30 jours, 128 kb/s).</summary>
    public static async Task<int> AircheckRetentionAsync(StationRuntime r, ServerSettingsStore settings)
        => r.AudioLogger?.RetentionDays ?? await settings.GetIntAsync(ServerSettingsStore.LoggerRetentionKey(r.StationCode)) ?? AudioLoggerOptions.DefaultRetentionDays;

    public static async Task<int> AircheckBitrateAsync(StationRuntime r, ServerSettingsStore settings)
        => r.AudioLogger?.BitrateKbps ?? await settings.GetIntAsync(ServerSettingsStore.LoggerBitrateKey(r.StationCode)) ?? AircheckConventions.DefaultBitrateKbps;

    public static async Task<AircheckSettingsDto> AircheckSettingsAsync(StationRuntime r, AircheckCatalog cat, ServerSettingsStore settings)
    {
        var (used, files) = cat.Usage();
        return new AircheckSettingsDto(await AircheckRetentionAsync(r, settings), cat.StationDirectory, used, cat.FreeBytes(), files, await AircheckBitrateAsync(r, settings));
    }

    /// <summary>
    /// Retention et qualite des piges : persistees d'abord (elles survivent au redemarrage), puis appliquees au logger, effectives a la prochaine
    /// rotation (heure ronde) : la purge lit la retention, le fichier suivant prend la qualite, celui en cours garde la sienne.
    /// <paramref name="bitrateKbps"/> null : qualite laissee telle quelle (poste anterieur). Rend les reglages et le texte d'audit (ce qui change).
    /// </summary>
    public static async Task<(AircheckSettingsDto Settings, string Changes)> UpdateAircheckSettingsAsync(StationRuntime r, AircheckCatalog cat, ServerSettingsStore settings,
        int retentionDays, int? bitrateKbps)
    {
        if (!AircheckConventions.IsValidRetention(retentionDays))
            throw new OperationRefusedException("rétention invalide", $"entre {AircheckConventions.MinRetentionDays} et {AircheckConventions.MaxRetentionDays} jours");
        if (bitrateKbps is { } asked && !AircheckConventions.IsValidBitrate(asked))
            throw new OperationRefusedException("qualité invalide", $"{asked} kb/s n'est pas proposé : {string.Join(", ", AircheckConventions.BitrateChoices)} kb/s");
        int retentionBefore = await AircheckRetentionAsync(r, settings), bitrateBefore = await AircheckBitrateAsync(r, settings);
        var logger = r.AudioLogger;
        await settings.SetIntAsync(ServerSettingsStore.LoggerRetentionKey(r.StationCode), retentionDays);
        if (logger is not null) logger.RetentionDays = retentionDays;
        if (bitrateKbps is { } kbps)
        {
            await settings.SetIntAsync(ServerSettingsStore.LoggerBitrateKey(r.StationCode), kbps);
            if (logger is not null) logger.BitrateKbps = kbps;
        }
        // Audit : ce qui change ; un envoi a l'identique garde la trace de la retention, comme avant l'arrivee de la qualite.
        var changes = new List<string>();
        if (retentionDays != retentionBefore) changes.Add($"rétention {retentionBefore} → {retentionDays} jour(s)");
        if (bitrateKbps is { } after && after != bitrateBefore) changes.Add($"qualité {bitrateBefore} → {after} kb/s");
        if (changes.Count == 0) changes.Add($"rétention {retentionBefore} → {retentionDays} jour(s)");
        return (await AircheckSettingsAsync(r, cat, settings), string.Join(" · ", changes));
    }

    // ------------------------------------------------------------------ sorties de diffusion

    /// <summary>Texte d'audit d'une sortie enregistree (jamais le mot de passe : seulement le fait qu'il change).</summary>
    public static string OutputAuditText(BroadcastOutputUpsertDto dto, bool created)
        => $"{dto.Name} : {dto.ServerKind} {dto.Host}:{dto.Port}{(dto.ServerKind == StreamServerKind.Icecast2 ? dto.Mount : "")} {FfmpegStreamEncoder.Describe(dto.Codec, dto.BitrateKbps)}, "
            + $"{EncoderProfileService.SignalLabel(dto.SignalSource)}, {(dto.IsEnabled ? "active" : "désactivée")}{(dto.Password is null ? "" : " · mot de passe modifié")}{(created ? " (création)" : "")}";

    /// <summary>
    /// Test de connexion d'une sortie (enregistree ou non) : profil resolu (mot de passe null = celui enregistre), refus explique si la sortie
    /// diffuse deja sur ce point de montage (le serveur refuserait une seconde source), sinon essai reel de 8 s au plus. Rend le resultat et le
    /// texte d'audit ; une saisie invalide donne un resultat « Invalid » (jamais d'exception).
    /// </summary>
    public static async Task<(OutputTestResultDto Result, string AuditText)> TestOutputAsync(EncoderProfileService encoders, int stationId, BroadcastOutputUpsertDto dto,
        IReadOnlyList<EncoderStatusDto> statuses, CancellationToken ct)
    {
        EncoderProfileDto profile;
        try { profile = await encoders.ResolveOutputAsync(stationId, dto, ct); }
        catch (ArgumentException ex) { return (new OutputTestResultDto(false, OutputTestOutcome.Invalid, ex.Message, null, 0), $"{dto.Name} : {ex.Message}"); }
        var running = dto.Id > 0 && await encoders.GetByIdAsync(stationId, dto.Id, ct) is { } stored && stored.Host == profile.Host && stored.Port == profile.Port && stored.Mount == profile.Mount
            ? statuses.FirstOrDefault(x => x.Name == stored.Name && x.State == EncoderState.Streaming) : null;
        var result = running is not null
            ? new OutputTestResultDto(true, OutputTestOutcome.AlreadyStreaming, $"Cette sortie diffuse déjà (connectée depuis {running.ConnectedSinceUtc?.ToLocalTime():HH:mm:ss}) : le serveur n'accepterait pas une seconde source sur {profile.Mount}.", running.Target, 0)
            : await StreamConnectionTester.TestAsync(profile, TimeSpan.FromSeconds(8), ct);
        return (result, $"{profile.Name} {profile.Host}:{profile.Port}{profile.Mount} : {result.Outcome}");
    }

    // ------------------------------------------------------------------ comptes

    /// <summary>Texte d'audit d'un compte cree ou modifie (le mot de passe n'apparait jamais : seul le fait qu'il change est note).</summary>
    public static string UserAuditText(UserUpsertRequest req)
        => $"{req.Username} {(req.IsEnabled ? "actif" : "désactivé")}{(req.IsSuperAdmin == true ? " · super administrateur" : "")}{(req.Rules is { } rules ? $" · {rules.Count} règle(s)" : "")}{(string.IsNullOrEmpty(req.Password) ? "" : " · mot de passe modifié")}";

    // ------------------------------------------------------------------ Stereo Tool

    /// <summary>Texte d'audit d'une licence enregistree : seulement sa fin, jamais la cle.</summary>
    public static string LicenceAuditText(string key) => $"licence enregistrée (se termine par …{Radio.Server.Encoders.Processing.StereoToolLaunch.KeySuffix(key)})";

    public static string StsAuditText(StereoToolStsUploadResultDto result)
        => $"{result.Sts.Name} ({result.Sts.SizeBytes} octets, sha256 {result.Sts.Sha256[..12]}…){(result.Warnings.Count > 0 ? " · " + string.Join(" ; ", result.Warnings) : "")}";

    public static string BypassAuditText(bool bypass) => bypass ? "bypass activé : son brut à l'antenne" : "bypass retiré : retour au traité";
}
