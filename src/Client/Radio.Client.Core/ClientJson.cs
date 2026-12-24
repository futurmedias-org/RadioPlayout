using System.Diagnostics.CodeAnalysis;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;
using Radio.Client.Core.Api;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Serialisation JSON du poste generee a la compilation (System.Text.Json, aucune reflexion) : le poste Avalonia se publie en Native AOT
/// (docs/ux/poste-avalonia.md). Memes options qu'avant (Web ; indente pour les fichiers) : rien ne change sur le fil ni dans les fichiers.
/// Le serveur, qui partage Radio.Contracts, n'est pas concerne (ces contextes vivent dans le seul coeur client).
/// </summary>
[JsonSourceGenerationOptions(JsonSerializerDefaults.Web, WriteIndented = true)]
[JsonSerializable(typeof(ClientConfig))]
[JsonSerializable(typeof(RememberedSession))]
internal sealed partial class ClientFileJson : JsonSerializerContext;

/// <summary>Journaux en lignes JSON du poste (voice tracks deposes, historique de diffusion hors ligne).</summary>
[JsonSourceGenerationOptions(JsonSerializerDefaults.Web)]
[JsonSerializable(typeof(VoiceTrackJournalEntry))]
[JsonSerializable(typeof(AsRunDto))]
internal sealed partial class ClientJournalJson : JsonSerializerContext;

/// <summary>
/// Messages de l'API du serveur : tous les DTO de Radio.Contracts, les listes rendues par l'API, les corps de requete du poste. Un type absent
/// fonctionne encore en JIT (reflexion de repli, ancien client Windows) mais pas en Native AOT : tout nouveau DTO s'ajoute ici.
/// </summary>
[JsonSourceGenerationOptions(JsonSerializerDefaults.Web)]
[JsonSerializable(typeof(ActionListDto))]
[JsonSerializable(typeof(ActionRunReportDto))]
[JsonSerializable(typeof(AdCampaignDto))]
[JsonSerializable(typeof(AdCampaignPlayDto))]
[JsonSerializable(typeof(AdCampaignReportDto))]
[JsonSerializable(typeof(AdCampaignSlotDto))]
[JsonSerializable(typeof(AirCommandDto))]
[JsonSerializable(typeof(AirCommandResultDto))]
[JsonSerializable(typeof(AirLockDto))]
[JsonSerializable(typeof(AircheckDayDto))]
[JsonSerializable(typeof(AircheckHourDto))]
[JsonSerializable(typeof(AircheckSettingsDto))]
[JsonSerializable(typeof(AircheckSettingsUpdateDto))]
[JsonSerializable(typeof(ApiErrorDto))]
[JsonSerializable(typeof(AsRunDto))]
[JsonSerializable(typeof(AsRunReportLineDto))]
[JsonSerializable(typeof(AudioAnalysisDto))]
[JsonSerializable(typeof(AudioLoggerStatusDto))]
[JsonSerializable(typeof(AuditEntryDto))]
[JsonSerializable(typeof(BroadcastOutputDto))]
[JsonSerializable(typeof(BroadcastOutputUpsertDto))]
[JsonSerializable(typeof(CategoryDto))]
[JsonSerializable(typeof(CategoryRuleDto))]
[JsonSerializable(typeof(ClockDto))]
[JsonSerializable(typeof(ClockSlotBranchDto))]
[JsonSerializable(typeof(ClockSlotDto))]
[JsonSerializable(typeof(CuePointsDto))]
[JsonSerializable(typeof(EncoderProfileDto))]
[JsonSerializable(typeof(EncoderStatusDto))]
[JsonSerializable(typeof(EventDto))]
[JsonSerializable(typeof(EventScheduleDto))]
[JsonSerializable(typeof(GenerationJobDto))]
[JsonSerializable(typeof(GenerationListReportDto))]
[JsonSerializable(typeof(GenerationPreviewDto))]
[JsonSerializable(typeof(GenerationPreviewHourDto))]
[JsonSerializable(typeof(GenerationReportDto))]
[JsonSerializable(typeof(GenerationRequestDto))]
[JsonSerializable(typeof(GridAssignmentDto))]
[JsonSerializable(typeof(GridExceptionDto))]
[JsonSerializable(typeof(HealthCheckDto))]
[JsonSerializable(typeof(HealthReportDto))]
[JsonSerializable(typeof(HealthTlsDto))]
[JsonSerializable(typeof(HeartbeatRequest))]
[JsonSerializable(typeof(HeartbeatResponse))]
[JsonSerializable(typeof(HookDto))]
[JsonSerializable(typeof(IncidentDto))]
[JsonSerializable(typeof(LevelsDto))]
[JsonSerializable(typeof(LockResult))]
[JsonSerializable(typeof(LogEntryDto))]
[JsonSerializable(typeof(LogHourDto))]
[JsonSerializable(typeof(LogListDto))]
[JsonSerializable(typeof(LoginRequest))]
[JsonSerializable(typeof(LoginResponse))]
[JsonSerializable(typeof(TotpEnrollmentDto))]
[JsonSerializable(typeof(TotpEnrollRequest))]
[JsonSerializable(typeof(TotpEnrollConfirmRequest))]
[JsonSerializable(typeof(TotpEnrollConfirmResponse))]
[JsonSerializable(typeof(TotpVerifyRequest))]
[JsonSerializable(typeof(TotpSessionRequest))]
[JsonSerializable(typeof(SessionResumeRequest))]
[JsonSerializable(typeof(LogoutRequest))]
[JsonSerializable(typeof(ManualCuesDto))]
[JsonSerializable(typeof(MediaCueDto))]
[JsonSerializable(typeof(MediaDetailDto))]
[JsonSerializable(typeof(MediaHistoryDto))]
[JsonSerializable(typeof(MediaHistoryEntryDto))]
[JsonSerializable(typeof(MediaItemDto))]
[JsonSerializable(typeof(MediaMoveRequest))]
[JsonSerializable(typeof(MediaMoveResultDto))]
[JsonSerializable(typeof(MediaMoveUndoDto))]
[JsonSerializable(typeof(MediaMoveUndoGroupDto))]
[JsonSerializable(typeof(MediaPageDto))]
[JsonSerializable(typeof(MediaQueryDto))]
[JsonSerializable(typeof(MediaSearchRequest))]
[JsonSerializable(typeof(MediaTreeDto))]
[JsonSerializable(typeof(MediaTreeNodeDto))]
[JsonSerializable(typeof(MediaUpdateRequest))]
[JsonSerializable(typeof(MediaUploadRequest))]
[JsonSerializable(typeof(MediaUploadResultDto))]
[JsonSerializable(typeof(MusicTemplateDto))]
[JsonSerializable(typeof(MusicTemplateSlotDto))]
[JsonSerializable(typeof(NowPlayingDto))]
[JsonSerializable(typeof(OutputTestResultDto))]
[JsonSerializable(typeof(PickSourceDto))]
[JsonSerializable(typeof(PlaylistEntryDto))]
[JsonSerializable(typeof(RegisterVoiceTrackRequest))]
[JsonSerializable(typeof(ReportSummaryDto))]
[JsonSerializable(typeof(RotationRulesDto))]
[JsonSerializable(typeof(ScanRunDto))]
[JsonSerializable(typeof(ScheduleConflictDto))]
[JsonSerializable(typeof(ScheduleConflictHelp))]
[JsonSerializable(typeof(ServerHealthDto))]
[JsonSerializable(typeof(ServerInfoDto))]
[JsonSerializable(typeof(SilenceStateDto))]
[JsonSerializable(typeof(StationDto))]
[JsonSerializable(typeof(StationStateDto))]
[JsonSerializable(typeof(StationSummaryDto))]
[JsonSerializable(typeof(StereoToolBypassRequest))]
[JsonSerializable(typeof(StereoToolLicenceRequest))]
[JsonSerializable(typeof(StereoToolStatusDto))]
[JsonSerializable(typeof(StereoToolStsDto))]
[JsonSerializable(typeof(StereoToolStsUploadResultDto))]
[JsonSerializable(typeof(StereoToolUiTicketDto))]
[JsonSerializable(typeof(SyncVersionsDto))]
[JsonSerializable(typeof(CategoryCreateRequest))]
[JsonSerializable(typeof(TriggerBindingDto))]
[JsonSerializable(typeof(UserDto))]
[JsonSerializable(typeof(UserUpsertRequest))]
[JsonSerializable(typeof(VirtualFolderCreateRequest))]
[JsonSerializable(typeof(VirtualFolderMoveRequest))]
[JsonSerializable(typeof(VirtualFolderMoveResultDto))]
[JsonSerializable(typeof(VirtualFolderDto))]
[JsonSerializable(typeof(VoiceDuckDto))]
[JsonSerializable(typeof(VoiceOverlayDto))]
[JsonSerializable(typeof(VoiceTrackDto))]
[JsonSerializable(typeof(VoiceTrackPlacementDto))]
[JsonSerializable(typeof(VoiceSlotFillRequest))]
[JsonSerializable(typeof(VoiceTrackScheduleDto))]
[JsonSerializable(typeof(VoiceTrackScheduleDayDto))]
[JsonSerializable(typeof(VoiceTrackScheduleHourDto))]
[JsonSerializable(typeof(VoiceTrackScheduleItemDto))]
[JsonSerializable(typeof(VoiceTrackContextDto))]
[JsonSerializable(typeof(WaveformDto))]
[JsonSerializable(typeof(WsMessageDto))]
[JsonSerializable(typeof(List<CategoryDto>))]
[JsonSerializable(typeof(List<UserDto>))]
[JsonSerializable(typeof(List<MusicTemplateDto>))]
[JsonSerializable(typeof(List<LogListDto>))]
[JsonSerializable(typeof(List<LogHourDto>))]
[JsonSerializable(typeof(List<GridExceptionDto>))]
[JsonSerializable(typeof(List<GridAssignmentDto>))]
[JsonSerializable(typeof(List<EncoderStatusDto>))]
[JsonSerializable(typeof(List<ClockDto>))]
[JsonSerializable(typeof(List<CategoryRuleDto>))]
[JsonSerializable(typeof(List<BroadcastOutputDto>))]
[JsonSerializable(typeof(List<AircheckDayDto>))]
[JsonSerializable(typeof(List<AdCampaignDto>))]
[JsonSerializable(typeof(List<StationSummaryDto>))]
[JsonSerializable(typeof(StationHostingDto))]
[JsonSerializable(typeof(HostingDto))]
[JsonSerializable(typeof(StationCreateRequest))]
[JsonSerializable(typeof(StationUpdateRequest))]
[JsonSerializable(typeof(bool))]
[JsonSerializable(typeof(int))]
[JsonSerializable(typeof(long))]
[JsonSerializable(typeof(string))]
[JsonSerializable(typeof(object))]
[JsonSerializable(typeof(ApiClient.MeResponse))]
[JsonSerializable(typeof(EmptyBody))]
[JsonSerializable(typeof(PositionBody))]
[JsonSerializable(typeof(InsertEntryBody))]
[JsonSerializable(typeof(CopyDayBody))]
[JsonSerializable(typeof(ControlRequestBody))]
[JsonSerializable(typeof(ControlReleaseBody))]
internal sealed partial class ClientApiJson : JsonSerializerContext
{
    /// <summary>
    /// Resolveur des options de l'API : le contexte genere d'abord ; en JIT seulement (reflexion activee), la reflexion en repli pour un type
    /// oublie. En Native AOT, la reflexion est desactivee par le compilateur : seul le contexte genere existe.
    /// </summary>
    [UnconditionalSuppressMessage("Trimming", "IL2026", Justification = "Reflexion de repli seulement quand JsonSerializer.IsReflectionEnabledByDefault (jamais en Native AOT).")]
    [UnconditionalSuppressMessage("AOT", "IL3050", Justification = "Reflexion de repli seulement quand JsonSerializer.IsReflectionEnabledByDefault (jamais en Native AOT).")]
    public static IJsonTypeInfoResolver Resolver()
        => JsonSerializer.IsReflectionEnabledByDefault ? JsonTypeInfoResolver.Combine(Default, new DefaultJsonTypeInfoResolver()) : Default;
}

// ------------------------------------------------------------------ corps de requete nommes (les types anonymes ne se generent pas)

/// <summary>Corps vide « {} ».</summary>
internal sealed record EmptyBody;
/// <summary>{ "position": n } : deplacement d'une ligne de log.</summary>
internal sealed record PositionBody(int Position);
/// <summary>{ "position": n, "mediaItemId": id } : insertion dans une heure de log.</summary>
internal sealed record InsertEntryBody(int Position, long MediaItemId);
/// <summary>{ "fromDay", "toDay", "logListId" } : copie d'une journee de grille.</summary>
internal sealed record CopyDayBody(int FromDay, int ToDay, int LogListId);
/// <summary>{ "clientId", "clientName", "force" } : demande du verrou d'antenne (studio local).</summary>
internal sealed record ControlRequestBody(string ClientId, string ClientName, bool Force);
/// <summary>{ "clientId", "token" } : restitution du verrou d'antenne.</summary>
internal sealed record ControlReleaseBody(string ClientId, Guid Token);
