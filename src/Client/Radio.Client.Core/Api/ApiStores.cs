using System.Text.Json;
using Radio.Automation.Cartwall;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>Marqueurs de cue via l'API (jalon 4 branche sur le serveur).</summary>
public sealed class ApiCueStore : ICueStore
{
    private readonly ApiClient _api;
    public ApiCueStore(ApiClient api) => _api = api;

    public async Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default)
    {
        try { return await _api.GetAsync<MediaCueDto>($"/api/media/{mediaItemId}/cues", ct); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound) { return null; }
    }

    public Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default) => _api.PutAsync<MediaCueDto>($"/api/media/{mediaItemId}/cues", manual, ct);

    /// <summary>« Aucun » demande un serveur 1.37 (<see cref="CueNoneRules.FirstContractMinor"/>) : un plus ancien ignorerait le drapeau.</summary>
    public string? NoneUnavailableReason => _api.ServerContractMinor >= CueNoneRules.FirstContractMinor ? null : CueNoneRules.TooOld;
}

/// <summary>Disposition de cartwall via l'API, avec cache local JSON pour tenir hors ligne.</summary>
public sealed class ApiCartwallStore : ICartwallStore
{
    private readonly ApiClient _api;
    private readonly string _stationCode;
    private readonly JsonFileCartwallStore _cache;

    public ApiCartwallStore(ApiClient api, string stationCode, string cacheDirectory)
    {
        _api = api;
        _stationCode = stationCode;
        _cache = new JsonFileCartwallStore(cacheDirectory);
    }

    public async Task<CartwallLayout> LoadAsync(int stationId, CancellationToken ct = default)
    {
        try
        {
            var layout = CartwallLayout.FromJson(await _api.GetStringAsync($"/api/stations/{_stationCode}/cartwall", ct));
            await _cache.SaveAsync(stationId, layout, ct);
            return layout;
        }
        catch (Exception ex) when (ex is ApiException or HttpRequestException or TaskCanceledException)
        {
            return await _cache.LoadAsync(stationId, ct); // hors ligne : la derniere disposition connue
        }
    }

    public async Task SaveAsync(int stationId, CartwallLayout layout, CancellationToken ct = default)
    {
        // Le serveur d'abord : une ecriture refusee (compte en lecture seule, serveur injoignable) ne laisse rien dans le cache que le poste relirait hors ligne.
        await _api.PutRawAsync($"/api/stations/{_stationCode}/cartwall", layout.ToJson(), "application/json", ct);
        await _cache.SaveAsync(stationId, layout, ct);
    }
}

/// <summary>Log genere via l'API (editeur de log du client).</summary>
public sealed class ApiLogStore : ILogStore
{
    private readonly ApiClient _api;
    private readonly string _code;
    public ApiLogStore(ApiClient api, string stationCode) { _api = api; _code = stationCode; }
    private string Base => $"/api/stations/{_code}/log";
    private string Station => $"/api/stations/{_code}";

    public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => GetHoursAsync(stationId, fromUtc, toUtc, 0, ct);
    public async Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId, CancellationToken ct = default)
        => await _api.GetAsync<List<LogHourDto>>($"{Base}/hours?from={fromUtc:O}&to={toUtc:O}&entries=true&list={logListId}", ct);
    public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => _api.PostAsync<LogHourDto>($"{Base}/entries/{entryId}/replace", new EmptyBody(), ct);
    public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default) => _api.DeleteAsync<LogHourDto>($"{Base}/entries/{entryId}", ct);
    public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default) => _api.PostAsync<LogHourDto>($"{Base}/entries/{entryId}/move", new PositionBody(newPosition), ct);
    public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default)
        => GenerateAsync(stationId, new GenerationRequestDto(fromUtc, toUtc, overwrite), ct);
    /// <summary>Toute generation du poste passe par le suivi (contrat 1.27) ou, face a un serveur plus ancien, par l'ancienne route avec un delai long.</summary>
    public Task<GenerationReportDto> GenerateAsync(int stationId, GenerationRequestDto request, CancellationToken ct = default)
        => RunGenerationAsync(stationId, request, null, ct);
    public Task<GenerationPreviewDto> PreviewGenerationAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId = 0, CancellationToken ct = default)
        => _api.GetAsync<GenerationPreviewDto>($"{Base}/generate/preview?from={fromUtc:O}&to={toUtc:O}&list={logListId}", ct);
    public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => RegenerateHourAsync(stationId, hourStartUtc, 0, ct);
    /// <summary>
    /// Une heure : la reponse vient vite (le serveur refuse tout de suite quand une generation tourne). Sans reponse dans le delai, l'heure a pu etre
    /// regeneree : <see cref="GenerationOutcomeUnknownException"/>, jamais un refus.
    /// </summary>
    public async Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, int logListId, CancellationToken ct = default)
    {
        try { return await _api.PostAsync<GenerationReportDto>($"{Base}/hours/{hourStartUtc:O}/regenerate?list={logListId}", new EmptyBody(), ct); }
        catch (ApiException ex) when (IsGateway(ex)) { throw new GenerationOutcomeUnknownException(GenerationOutcome.HourUnknown, ex); }
        catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct)) { throw new GenerationOutcomeUnknownException(GenerationOutcome.HourUnknown, ex); }
    }

    /// <summary>Le serveur connait « Régénérer la suite » (contrat 1.26) ; plus ancien, il ne connait pas la route : jamais appelee.</summary>
    public bool RegeneratesLoadedHours => _api.ServerContractMinor >= LoadedHourRegeneration.FirstContractMinor;

    public async Task<LoadedHourRegenerationDto> RegenerateLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
    {
        if (!RegeneratesLoadedHours) throw new NotSupportedException(LoadedHourRegeneration.TooOld);
        try
        {
            return await _api.PostAsync<LoadedHourRegenerationDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/regenerate-loaded",
                new LoadedHourRegenerationRequest(confirmed, previewToken), ct);
        }
        // L'apercu n'ecrit rien : son echec reste un echec. Une confirmation sans reponse a pu remplacer la suite (le serveur ne revient jamais en arriere).
        catch (ApiException ex) when (confirmed && IsGateway(ex)) { throw new GenerationOutcomeUnknownException(GenerationOutcome.TailUnknown, ex); }
        catch (Exception ex) when (confirmed && GenerationOutcome.IsTransport(ex, ct)) { throw new GenerationOutcomeUnknownException(GenerationOutcome.TailUnknown, ex); }
    }

    // ------------------------------------------------------------------ log d'une heure chargee et « Recharger l'heure » (contrat 1.35)

    /// <summary>Le serveur accepte le log d'une heure chargee et sait la recharger (contrat 1.35) ; plus ancien, la route n'est jamais appelee.</summary>
    public bool EditsLoadedHours => _api.ServerContractMinor >= LoadedHourReload.FirstContractMinor;

    public async Task<LoadedHourReloadDto> ReloadLoadedHourAsync(int stationId, DateTime hourStartUtc, bool confirmed, string? previewToken = null, CancellationToken ct = default)
    {
        if (!EditsLoadedHours) throw new NotSupportedException(LoadedHourReload.TooOld);
        try
        {
            return await _api.PostAsync<LoadedHourReloadDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/reload",
                new LoadedHourReloadRequest(confirmed, previewToken), ct);
        }
        // Route absente (404 sans corps) : un serveur qui annonce le contrat sans l'avoir ; un 404 ecrit (antenne absente) reste son message.
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound && ex.Error is null) { throw new NotSupportedException(LoadedHourReload.TooOld, ex); }
        // L'apercu n'ecrit rien : son echec reste un echec. Une confirmation sans reponse a pu recharger la playlist (le serveur ne revient jamais en arriere).
        catch (ApiException ex) when (confirmed && IsGateway(ex)) { throw new GenerationOutcomeUnknownException(GenerationOutcome.ReloadUnknown, ex); }
        catch (Exception ex) when (confirmed && GenerationOutcome.IsTransport(ex, ct)) { throw new GenerationOutcomeUnknownException(GenerationOutcome.ReloadUnknown, ex); }
    }

    // ------------------------------------------------------------------ heure libre et retrait d'un ecran (contrat 1.29)

    /// <summary>Le serveur connait l'heure libre et le retrait d'un ecran (contrat 1.29) ; plus ancien, il ne connait pas les routes : jamais appelees.</summary>
    public bool SupportsFreeHours => _api.ServerContractMinor >= FreeHourRules.FirstContractMinor;
    public bool SupportsLoadedFreeHours => _api.ServerContractMinor >= FreeHourOnAirRules.FirstContractMinor;

    public Task<LogHourDto> SetHourFreeAsync(int stationId, DateTime hourStartUtc, bool isFree, CancellationToken ct = default)
        => FreeHourCallAsync(() => _api.PutAsync<LogHourDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/free", new FreeHourRequest(isFree), ct));

    public Task<LogHourDto> RemoveScreenFromHourAsync(int stationId, DateTime hourStartUtc, int listId, CancellationToken ct = default)
        => MaybeAsync(() => FreeHourCallAsync(() => _api.DeleteAsync<LogHourDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/screens/{listId}", ct)),
            LogEditOutcome.ScreenRemoval, ct);

    // ------------------------------------------------------------------ ecrans dans une heure du LOG (contrat 1.34)

    /// <summary>Le serveur sait retirer un spot d'un ecran et deplacer un ecran depuis l'heure (contrat 1.34) ; plus ancien : routes jamais appelees.</summary>
    public bool SupportsScreenEditsInHour => _api.ServerContractMinor >= ScreenInHourRules.FirstContractMinor;

    public Task<LogHourDto> RemoveScreenLineFromHourAsync(int stationId, DateTime hourStartUtc, int listId, long entryId, CancellationToken ct = default)
        => MaybeAsync(() => ScreenCallAsync(() => _api.DeleteAsync<LogHourDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/screens/{listId}/entries/{entryId}", ct)),
            LogEditOutcome.LineRemoval, ct);

    public Task<LogHourDto> MoveScreenInHourAsync(int stationId, DateTime hourStartUtc, int listId, int position, int? expectedVersion, ScreenMoveTiming timing = ScreenMoveTiming.Ask, CancellationToken ct = default)
        => MaybeAsync(() => ScreenCallAsync(() => _api.PostAsync<LogHourDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/screens/{listId}/move",
            new ScreenMoveRequest(position, expectedVersion, timing), ct)), LogEditOutcome.ScreenMove, ct);

    /// <summary>L'apercu n'ecrit rien : un echec reste un echec (pas de « peut-être »).</summary>
    public async Task<ScreenMovePreviewDto> PreviewScreenMoveAsync(int stationId, DateTime hourStartUtc, int listId, int position, CancellationToken ct = default)
    {
        if (!SupportsScreenEditsInHour) throw new NotSupportedException(ScreenInHourRules.TooOld);
        try { return await _api.PostAsync<ScreenMovePreviewDto>($"{Base}/hours/{DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc):O}/screens/{listId}/move/preview", new ScreenMoveRequest(position), ct); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound && ex.Error is null) { throw new NotSupportedException(ScreenInHourRules.TooOld, ex); }
    }

    /// <summary>Jamais la route d'un serveur de moins de 1.31 ; un 404 sans corps (route absente) se lit « serveur trop ancien », un 404 ecrit par le serveur reste son message.</summary>
    private async Task<LogHourDto> ScreenCallAsync(Func<Task<LogHourDto>> call)
    {
        if (!SupportsScreenEditsInHour) throw new NotSupportedException(ScreenInHourRules.TooOld);
        try { return await call(); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound && ex.Error is null) { throw new NotSupportedException(ScreenInHourRules.TooOld, ex); }
    }

    /// <summary>Sans reponse (coupure, delai, mandataire) : l'ecriture a peut-etre abouti, jamais « refusé » (<see cref="LogEditOutcomeUnknownException"/>).</summary>
    private static async Task<LogHourDto> MaybeAsync(Func<Task<LogHourDto>> call, string unknown, CancellationToken ct)
    {
        try { return await call(); }
        catch (ApiException ex) when (IsGateway(ex)) { throw new LogEditOutcomeUnknownException(unknown, ex); }
        catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct)) { throw new LogEditOutcomeUnknownException(unknown, ex); }
    }

    /// <summary>
    /// Jamais la route d'un serveur de moins de 1.29 ; un 404 sans corps d'erreur (route absente : serveur qui annonce le contrat sans l'avoir, copie de
    /// test) se lit « serveur trop ancien », un 404 ecrit par le serveur reste son message.
    /// </summary>
    private async Task<LogHourDto> FreeHourCallAsync(Func<Task<LogHourDto>> call)
    {
        if (!SupportsFreeHours) throw new NotSupportedException(FreeHourRules.TooOld);
        try { return await call(); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound && ex.Error is null) { throw new NotSupportedException(FreeHourRules.TooOld, ex); }
    }

    // ------------------------------------------------------------------ retrait groupe (contrat 1.32)

    /// <summary>Le serveur connait POST S/log/entries/remove (contrat 1.32) ; plus ancien, la route n'est jamais appelee.</summary>
    public bool SupportsBulkRemoval => _api.ServerContractMinor >= LogBulkRemoval.FirstContractMinor;

    /// <summary>
    /// 400, 403, 409 ecrits par le serveur remontent tels quels (rien n'est parti). 404 sans corps (route absente) : « serveur trop ancien », rien n'est
    /// parti. Sans reponse (delai, coupure, mandataire) ou sur une erreur interne (des heures ont pu etre ecrites avant) :
    /// <see cref="LogRemovalUnknownException"/>, jamais un refus.
    /// </summary>
    public async Task<LogEntriesRemovalDto> RemoveEntriesAsync(int stationId, IReadOnlyList<long> entryIds, CancellationToken ct = default)
    {
        if (!SupportsBulkRemoval) throw new NotSupportedException(LogBulkRemoval.TooOld);
        try { return await _api.PostAsync<LogEntriesRemovalDto>($"{Base}/entries/remove", new LogEntriesRemovalRequest(entryIds), ct); }
        catch (ApiException ex) when (IsMissingRoute(ex)) { throw new NotSupportedException(LogBulkRemoval.TooOld, ex); }
        catch (ApiException ex) when (IsGateway(ex) || ex.Status >= System.Net.HttpStatusCode.InternalServerError) { throw new LogRemovalUnknownException(ex); }
        catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct)) { throw new LogRemovalUnknownException(ex); }
    }

    // ------------------------------------------------------------------ generation suivie (contrat 1.27, complement ADR-0011 du 2026-11-09)

    /// <summary>Relecture de l'etat d'une generation suivie (1 s, comme une barre d'avancement ; les tests la ramenent a zero).</summary>
    public TimeSpan GenerationPollInterval { get; init; } = TimeSpan.FromSeconds(1);
    /// <summary>Liaison perdue pendant le suivi : le poste reessaie ce temps-la avant de dire qu'il ne sait pas (la generation, elle, continue).</summary>
    public TimeSpan GenerationLostLimit { get; init; } = TimeSpan.FromMinutes(10);
    /// <summary>Reponse perdue au lancement : le poste renvoie la meme demande (meme jeton : la meme generation) pendant ce temps-la.</summary>
    public TimeSpan GenerationStartRetryLimit { get; init; } = TimeSpan.FromMinutes(1);
    /// <summary>
    /// Serveur de moins de 1.27 : la generation se fait dans la requete, sans avancement ; le delai ordinaire (15 s) couperait une generation qui
    /// aboutit (22 jours de trois listes : 64 s). Au-dela, le poste dit qu'il ne sait pas, jamais « refusée ».
    /// </summary>
    public TimeSpan LegacyGenerationLimit { get; init; } = TimeSpan.FromMinutes(30);

    public bool TracksGenerations => _api.ServerContractMinor >= TrackedGeneration.FirstContractMinor;

    /// <summary>Reponse d'un mandataire (Traefik, ingress) qui a coupe ou n'a pas joint le serveur : le serveur, lui, a pu recevoir et traiter la demande.</summary>
    private static bool IsGateway(ApiException ex)
        => ex.Status is System.Net.HttpStatusCode.BadGateway or System.Net.HttpStatusCode.GatewayTimeout || (ex.Status == System.Net.HttpStatusCode.ServiceUnavailable && ex.Error is null);

    public async Task<GenerationReportDto> RunGenerationAsync(int stationId, GenerationRequestDto request, IProgress<GenerationProgress>? progress = null, CancellationToken ct = default)
    {
        if (!TracksGenerations) return await LegacyGenerateAsync(request, ct);
        // Un jeton par demande : renvoyee (reponse perdue, rejeu apres renouvellement du jeton de session), elle retrouve la meme generation.
        var mine = request with { JobToken = request.JobToken ?? Guid.NewGuid().ToString("N") };
        GenerationJobDto job;
        try { job = await StartAsync(stationId, mine, progress, ct); }
        // Serveur qui annonce 1.27 sans la route (404 du routage, sans corps d'erreur) : rien n'a demarre, l'ancienne route fait la generation.
        // Pas avec une plage d'heures : l'ancienne route l'ignore et ecrirait les journees entieres.
        catch (ApiException ex) when (IsMissingRoute(ex) && request.HourFrom is null && request.HourTo is null) { return await LegacyGenerateAsync(request, ct); }
        var final = await FollowGenerationAsync(stationId, job, progress, ct);
        return final.State == GenerationJobState.Succeeded && final.Report is { } report ? report : throw new GenerationInterruptedException(final);
    }

    private async Task<GenerationJobDto> StartAsync(int stationId, GenerationRequestDto request, IProgress<GenerationProgress>? progress, CancellationToken ct)
    {
        DateTime? lostSince = null;
        while (true)
        {
            try { return await _api.PostAsync<GenerationJobDto>($"{Base}/generate/jobs", request, ct); }
            catch (ApiException ex) when (ex.Code == ApiErrorCodes.GenerationBusy || ex.Status == System.Net.HttpStatusCode.Conflict) { throw await BusyAsync(stationId, ex, ct); }
            catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct) || ex is ApiException ae && IsGateway(ae))
            {
                // Reponse perdue : la generation a peut-etre demarre. La meme demande, avec le meme jeton, la retrouve (ou la lance si rien n'etait arrive).
                lostSince ??= DateTime.UtcNow;
                if (DateTime.UtcNow - lostSince > GenerationStartRetryLimit) throw new GenerationOutcomeUnknownException(TrackedGeneration.Unknown, ex);
                progress?.Report(new GenerationProgress(Waiting(stationId, request), Reconnecting: true));
                await Task.Delay(GenerationPollInterval + GenerationPollInterval, ct);
            }
        }
    }

    /// <summary>Etat affiche pendant qu'un lancement sans reponse est renvoye (rien n'est encore connu du serveur).</summary>
    private GenerationJobDto Waiting(int stationId, GenerationRequestDto request)
        => new("", stationId, GenerationJobState.Running, _api.User?.Username ?? "", null, DateTime.UtcNow, null, request, GenerationStep.Preparing, 0, 0);

    private async Task<GenerationInProgressException> BusyAsync(int stationId, ApiException ex, CancellationToken ct)
    {
        GenerationJobDto? running = null;
        try { running = await CurrentGenerationAsync(stationId, ct); }
        catch (Exception e) when (e is ApiException || GenerationOutcome.IsTransport(e, ct)) { }
        return new GenerationInProgressException(ex.Error?.Detail ?? ex.Message, running is { State: GenerationJobState.Running } ? running : null, ex);
    }

    public async Task<GenerationJobDto?> CurrentGenerationAsync(int stationId, CancellationToken ct = default)
    {
        if (!TracksGenerations) return null;
        try { return await _api.GetAsync<GenerationJobDto?>($"{Base}/generate/jobs/current", ct); }
        catch (ApiException ex) when (IsMissingRoute(ex)) { return null; }
    }

    /// <summary>404 du routage (aucun corps d'erreur) : la route n'existe pas sur ce serveur, a la difference d'un 404 ecrit par le serveur (ApiErrorDto).</summary>
    private static bool IsMissingRoute(ApiException ex) => ex.Status == System.Net.HttpStatusCode.NotFound && ex.Error is null;

    public async Task<GenerationJobDto> FollowGenerationAsync(int stationId, GenerationJobDto job, IProgress<GenerationProgress>? progress = null, CancellationToken ct = default)
    {
        DateTime? lostSince = null;
        while (job.State == GenerationJobState.Running)
        {
            progress?.Report(new GenerationProgress(job, lostSince is not null));
            await Task.Delay(lostSince is null ? GenerationPollInterval : GenerationPollInterval + GenerationPollInterval, ct);
            try
            {
                job = await _api.GetAsync<GenerationJobDto>($"{Base}/generate/jobs/{Uri.EscapeDataString(job.Id)}", ct);
                lostSince = null;
            }
            // 404 ecrit par le serveur : il ne connait plus cette generation (redemarre entre-temps) ; une partie a pu etre ecrite.
            catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound && ex.Error is not null) { throw new GenerationOutcomeUnknownException(TrackedGeneration.Lost, ex); }
            catch (ApiException ex) when (ex.IsUnauthorized) { throw new GenerationOutcomeUnknownException(TrackedGeneration.SessionLost, ex); }
            // Reseau, mandataire, serveur qui redemarre : la generation continue peut-etre ; le poste reessaie, puis dit qu'il ne sait pas.
            catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct) || ex is ApiException { Status: >= System.Net.HttpStatusCode.InternalServerError })
            {
                lostSince ??= DateTime.UtcNow;
                if (DateTime.UtcNow - lostSince > GenerationLostLimit) throw new GenerationOutcomeUnknownException(TrackedGeneration.Unknown, ex);
            }
            // Tout autre refus pendant le suivi (403 code du telephone redemande, droit retire…) ne refuse pas la generation : elle tourne peut-etre encore.
            catch (ApiException ex) { throw new GenerationOutcomeUnknownException(GenerationOutcome.FollowRefused(ex.Message), ex); }
        }
        progress?.Report(new GenerationProgress(job));
        return job;
    }

    /// <summary>
    /// Serveur de moins de 1.27 : l'ancienne route, avec <see cref="LegacyGenerationLimit"/> au lieu du delai ordinaire. Pas de reponse (delai, coupure
    /// d'un mandataire, reseau) : le serveur continue peut-etre, <see cref="GenerationOutcomeUnknownException"/>. 409 : une generation tourne deja.
    /// </summary>
    private async Task<GenerationReportDto> LegacyGenerateAsync(GenerationRequestDto request, CancellationToken ct)
    {
        try { return await _api.PostLongAsync<GenerationReportDto>($"{Base}/generate", request with { JobToken = null }, LegacyGenerationLimit, ct); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.Conflict) { throw new GenerationInProgressException(ex.Error?.Detail ?? ex.Message, null, ex); }
        catch (ApiException ex) when (IsGateway(ex)) { throw new GenerationOutcomeUnknownException(TrackedGeneration.Unknown, ex); }
        catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct)) { throw new GenerationOutcomeUnknownException(TrackedGeneration.Unknown, ex); }
    }
    public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => InsertEntryAsync(stationId, hourStartUtc, position, mediaItemId, 0, ct);
    public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, int logListId, CancellationToken ct = default)
        => _api.PostAsync<LogHourDto>($"{Base}/hours/{hourStartUtc:O}/entries?list={logListId}", new InsertEntryBody(position == int.MaxValue ? 100_000 : position, mediaItemId), ct);

    public async Task<IReadOnlyList<LogListDto>> GetListsAsync(int stationId, CancellationToken ct = default) => await _api.GetAsync<List<LogListDto>>($"{Base}/lists", ct);
    public Task<LogListDto> SaveListAsync(LogListDto list, CancellationToken ct = default) => _api.PutAsync<LogListDto>($"{Base}/lists", list, ct);
    public Task<bool> DeleteListAsync(int stationId, int listId, CancellationToken ct = default) => _api.DeleteAsync<bool>($"{Base}/lists/{listId}", ct);

    public async Task<IReadOnlyList<ClockDto>> GetClocksAsync(int stationId, CancellationToken ct = default) => await _api.GetAsync<List<ClockDto>>($"{Station}/clocks", ct);
    /// <summary>
    /// Enregistre une horloge. Jamais de creneau « Condition » vers un serveur de moins de 1.30 : il l'accepterait, perdrait ses cas et l'ignorerait en
    /// silence a l'antenne.
    /// </summary>
    public Task<ClockDto> SaveClockAsync(ClockDto clock, CancellationToken ct = default)
        => !SupportsConditionSlots && ClockConditions.HasCondition(clock.Slots) ? throw new NotSupportedException(ClockConditions.TooOldServer)
            : _api.PutAsync<ClockDto>($"{Station}/clocks", clock, ct);
    /// <summary>Le serveur connait les creneaux « Condition » (contrat 1.30).</summary>
    public bool SupportsConditionSlots => _api.ServerContractMinor >= ClockConditions.FirstContractMinor;
    public Task<bool> DeleteClockAsync(int stationId, int clockId, CancellationToken ct = default) => _api.DeleteAsync<bool>($"{Station}/clocks/{clockId}", ct);
    public async Task<IReadOnlyList<GridAssignmentDto>> GetGridAsync(int stationId, int logListId = 0, CancellationToken ct = default) => await _api.GetAsync<List<GridAssignmentDto>>($"{Station}/grid?list={logListId}", ct);
    public Task SetGridAsync(int stationId, IReadOnlyList<GridAssignmentDto> cells, CancellationToken ct = default) => _api.PutAsync($"{Station}/grid", cells, ct);
    public Task CopyDayAsync(int stationId, int fromDay, int toDay, int logListId = 0, CancellationToken ct = default) => _api.PostAsync($"{Station}/grid/copy-day", new CopyDayBody(fromDay, toDay, logListId), ct);
    public async Task<IReadOnlyList<GridExceptionDto>> GetExceptionsAsync(int stationId, int logListId = 0, CancellationToken ct = default) => await _api.GetAsync<List<GridExceptionDto>>($"{Station}/grid/exceptions?list={logListId}", ct);
    public Task<GridExceptionDto> AddExceptionAsync(int stationId, GridExceptionDto exception, CancellationToken ct = default) => _api.PostAsync<GridExceptionDto>($"{Station}/grid/exceptions", exception, ct);
    public Task<bool> RemoveExceptionAsync(int stationId, int exceptionId, CancellationToken ct = default) => _api.DeleteAsync<bool>($"{Station}/grid/exceptions/{exceptionId}", ct);
    public async Task<IReadOnlyList<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default) => await _api.GetAsync<List<MusicTemplateDto>>($"{Station}/templates", ct);
    public Task<MusicTemplateDto> SaveTemplateAsync(MusicTemplateDto template, CancellationToken ct = default) => _api.PutAsync<MusicTemplateDto>($"{Station}/templates", template, ct);

    /// <summary>Serveur qui annonce le contrat 1.28 sans la route (404 du routage, sans corps d'erreur) : rien n'a ete supprime.</summary>
    public const string TemplateDeleteRouteMissing = "Ce serveur ne sait pas supprimer une séquence : rien n'a été supprimé. Mettez-le à jour.";

    /// <summary>Le serveur connait DELETE S/templates/{id} (contrat 1.28) ; plus ancien, il ne connait pas la route : jamais appelee.</summary>
    public bool DeletesTemplates => _api.ServerContractMinor >= SequenceDeletion.FirstContractMinor;

    /// <summary>
    /// 409 et 404 ecrits par le serveur remontent tels quels (ApiException, avec sa raison). Sans reponse (delai, coupure, mandataire) ou sur une
    /// erreur interne (la suppression a pu etre ecrite avant) : <see cref="SequenceDeleteUnknownException"/>, jamais un refus.
    /// </summary>
    public async Task<MusicTemplateDto> DeleteTemplateAsync(int stationId, int templateId, CancellationToken ct = default)
    {
        if (!DeletesTemplates) throw new NotSupportedException(SequenceDeletion.TooOld);
        try { return await _api.DeleteAsync<MusicTemplateDto>($"{Station}/templates/{templateId}", ct); }
        catch (ApiException ex) when (IsMissingRoute(ex)) { throw new NotSupportedException(TemplateDeleteRouteMissing, ex); }
        catch (ApiException ex) when (IsGateway(ex) || ex.Status >= System.Net.HttpStatusCode.InternalServerError) { throw new SequenceDeleteUnknownException(ex); }
        catch (Exception ex) when (GenerationOutcome.IsTransport(ex, ct)) { throw new SequenceDeleteUnknownException(ex); }
    }

    /// <summary>
    /// Les editeurs de programmation choisissent une categorie dans une liste relue a chaque synchronisation : sans DeleteBlockers (contrat 1.25, une liste comparee par
    /// reference), une meme categorie relue reste egale a elle-meme et le choix d'une liste deroulante tient.
    /// </summary>
    public async Task<IReadOnlyList<CategoryDto>> GetCategoriesAsync(int stationId, CancellationToken ct = default)
        => (await _api.GetAsync<List<CategoryDto>>($"{Station}/categories", ct)).Select(c => c with { DeleteBlockers = null }).ToList();
    public Task<RotationRulesDto> GetRulesAsync(int stationId, CancellationToken ct = default) => _api.GetAsync<RotationRulesDto>($"{Station}/rules", ct);
    public Task SaveRulesAsync(int stationId, RotationRulesDto rules, CancellationToken ct = default) => _api.PutAsync($"{Station}/rules", rules, ct);
    public async Task<IReadOnlyList<CategoryRuleDto>> GetCategoryRulesAsync(int stationId, CancellationToken ct = default) => await _api.GetAsync<List<CategoryRuleDto>>($"{Station}/rules/categories", ct);
    public Task SaveCategoryRuleAsync(CategoryRuleDto rule, CancellationToken ct = default) => _api.PutAsync($"{Station}/rules/categories", rule, ct);
    public async Task<IReadOnlyList<AdCampaignDto>> GetCampaignsAsync(int stationId, bool includeEnded = false, CancellationToken ct = default) => await _api.GetAsync<List<AdCampaignDto>>($"{Station}/campaigns?all={(includeEnded ? "true" : "false")}", ct);
    public Task<AdCampaignDto> SaveCampaignAsync(AdCampaignDto campaign, CancellationToken ct = default) => _api.PutAsync<AdCampaignDto>($"{Station}/campaigns", campaign, ct);
    public Task<bool> DeleteCampaignAsync(int stationId, int campaignId, CancellationToken ct = default) => _api.DeleteAsync<bool>($"{Station}/campaigns/{campaignId}", ct);
    public Task<AdCampaignReportDto> CampaignReportAsync(int stationId, int campaignId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
        => _api.GetAsync<AdCampaignReportDto>($"{Station}/campaigns/{campaignId}/report?from={fromUtc:O}&to={toUtc:O}", ct);

    public Task<string> ExportHourAsync(int stationId, DateTime hourStartUtc, string format, int logListId = 0, CancellationToken ct = default)
        => _api.GetStringAsync($"{Base}/hours/{hourStartUtc:O}/export?format={format}&list={logListId}", ct);
    public Task<LogHourDto> ImportHourAsync(int stationId, DateTime hourStartUtc, string content, int logListId = 0, CancellationToken ct = default)
        => _api.PostRawAsync<LogHourDto>($"{Base}/hours/{hourStartUtc:O}/import?list={logListId}", content, content.TrimStart().StartsWith('<') ? "application/xml" : "audio/x-mpegurl", ct);

    /// <summary>Voix posee pendant une ligne (contrat 1.6) : PUT pour poser ou deplacer, DELETE pour retirer.</summary>
    public Task<LogHourDto> SetOverlayAsync(int stationId, long entryId, VoiceOverlayDto? overlay, CancellationToken ct = default)
        => overlay is null ? _api.DeleteAsync<LogHourDto>($"{Base}/entries/{entryId}/overlay", ct) : _api.PutAsync<LogHourDto>($"{Base}/entries/{entryId}/overlay", overlay, ct);

    /// <summary>Voix a preparer (contrat 1.13) : GET S/log/voicetracks?date=&amp;days=.</summary>
    public Task<VoiceTrackScheduleDto> GetVoiceTrackScheduleAsync(int stationId, DateOnly from, int days = 1, CancellationToken ct = default)
        => _api.GetAsync<VoiceTrackScheduleDto>($"{Base}/voicetracks?date={from:yyyy-MM-dd}&days={days}", ct);

    /// <summary>Emplacement voice track (contrat 1.13) : PUT pour remplir avec un voice track deja depose.</summary>
    public Task<LogHourDto> FillVoiceSlotAsync(int stationId, long slotEntryId, VoiceSlotFillRequest request, CancellationToken ct = default)
        => _api.PutAsync<LogHourDto>($"{Base}/entries/{slotEntryId}/voicetrack", request, ct);

    /// <summary>Emplacement voice track (contrat 1.13) : DELETE pour le vider.</summary>
    public Task<LogHourDto> ClearVoiceSlotAsync(int stationId, long slotEntryId, CancellationToken ct = default)
        => _api.DeleteAsync<LogHourDto>($"{Base}/entries/{slotEntryId}/voicetrack", ct);
}

/// <summary>Voice tracks : envoi du WAV et du plan au serveur (multipart), qui l'enregistre en mediatheque et l'insere dans sa playlist.</summary>
public sealed class ApiVoiceTrackStore : IVoiceTrackStore
{
    private readonly ApiClient _api;
    private readonly string _code;
    private readonly string _recordedBy;
    public ApiVoiceTrackStore(ApiClient api, string stationCode, string recordedBy) { _api = api; _code = stationCode; _recordedBy = recordedBy; }

    public async Task<long> CommitAsync(int stationId, long previousEntryId, VoiceTrackPlanResult plan, CancellationToken ct = default)
    {
        var vt = plan.VoiceTrack;
        var req = new RegisterVoiceTrackRequest(stationId, Path.GetFileName(vt.FilePath), vt.DurationMs, vt.Cues, null, plan.PreviousCues, null, previousEntryId, _recordedBy, DateTime.UtcNow, vt.Title,
            Duck: vt.Duck);
        var placed = await PostAsync(req, vt.FilePath, ct);
        vt.FilePath = placed.Track.FilePath; // la playlist recevra le chemin serveur
        return placed.Track.MediaItemId;
    }

    /// <summary>
    /// Voix avant / apres une ligne d'une heure planifiee (contrat 1.6) : le serveur enregistre le WAV et insere le VT apres
    /// <paramref name="afterLogEntryId"/> (marqueurs revises du precedent) ou avant <paramref name="beforeLogEntryId"/>, avec la baisse.
    /// </summary>
    public Task<VoiceTrackPlacementDto> CommitToLogAsync(int stationId, VoiceTrackPlanResult plan, long? afterLogEntryId, long? beforeLogEntryId, CancellationToken ct = default)
    {
        var vt = plan.VoiceTrack;
        var req = new RegisterVoiceTrackRequest(stationId, Path.GetFileName(vt.FilePath), vt.DurationMs, vt.Cues, null, afterLogEntryId is null ? null : plan.PreviousCues,
            afterLogEntryId, null, _recordedBy, DateTime.UtcNow, vt.Title, LogEntryIdAfter: afterLogEntryId is null ? beforeLogEntryId : null, Duck: vt.Duck);
        return PostAsync(req, vt.FilePath, ct);
    }

    /// <summary>Voix posee pendant un element : le WAV est enregistre seul (aucune insertion) ; la voix rendue porte le voice track et le chemin du serveur.</summary>
    public async Task<VoiceOverlayDto> CommitOverlayAsync(int stationId, VoiceOverlayDto overlay, CancellationToken ct = default)
    {
        if (overlay.MediaItemId is not null) return overlay; // deja deposee (voix deplacee ou reglee sans nouvelle prise)
        var cues = new CuePointsDto(overlay.CueInMs, overlay.CueOutMs, null, null, null, null, 0, 0);
        var req = new RegisterVoiceTrackRequest(stationId, Path.GetFileName(overlay.FilePath), overlay.DurationMs, cues, null, null, null, null, _recordedBy, DateTime.UtcNow, overlay.Title);
        var placed = await PostAsync(req, overlay.FilePath, ct);
        return overlay with { MediaItemId = placed.Track.MediaItemId, FilePath = placed.Track.FilePath, Title = placed.Track.Title, DurationMs = placed.Track.DurationMs };
    }

    /// <summary>Emplacement voice track (contrat 1.13) : le serveur enregistre le WAV et remplit l'emplacement, a sa place ; l'heure revient a jour.</summary>
    public Task<VoiceTrackPlacementDto> CommitToSlotAsync(int stationId, VoiceTrackPlanResult plan, long slotLogEntryId, CancellationToken ct = default)
    {
        var vt = plan.VoiceTrack;
        var req = new RegisterVoiceTrackRequest(stationId, Path.GetFileName(vt.FilePath), vt.DurationMs, vt.Cues, null, plan.PreviousCues, null, null, _recordedBy, DateTime.UtcNow, vt.Title,
            Duck: vt.Duck, LogEntryIdSlot: slotLogEntryId);
        return PostAsync(req, vt.FilePath, ct);
    }

    private async Task<VoiceTrackPlacementDto> PostAsync(RegisterVoiceTrackRequest req, string localPath, CancellationToken ct)
    {
        await using var file = File.OpenRead(localPath);
        return await _api.PostMultipartAsync<VoiceTrackPlacementDto>($"/api/stations/{_code}/voicetracks", JsonSerializer.Serialize(req, ApiClient.Info<RegisterVoiceTrackRequest>()), Path.GetFileName(localPath), file, ct);
    }
}
