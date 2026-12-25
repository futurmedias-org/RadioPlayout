//! Égalité avec le C# : chaque fichier de `tests/golden/` a été écrit par le vrai `Radio.Contracts`, sous .NET 8.
//!
//! - un fichier par `record` : exemples « vide » (paramètres à leur défaut), « plein », « nuls » et « mixtes », relus puis réécrits **octet pour octet** avec les options du
//!   WebSocket (`web`), des réponses REST (`http`), des colonnes JSON de la base (`noms`) et de .NET sans option (`defaut`) ;
//! - `_enumerations`, `_constantes`, `_nombres`, `_caracteres`, `_indente` : valeurs, textes, format des nombres, échappements, mise en page ;
//! - `_fonctions` : les fonctions du contrat, un appel par ligne (nom, arguments, résultat). Rust relit les arguments et doit rendre le même résultat.

mod functions;

use std::fs;
use std::path::PathBuf;

use radio_contracts::json::{self, DEFAULT, FILE, HTTP, Options, Out, STORED, WEB, Wire};
use radio_contracts::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

pub fn golden(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.txt"));
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("{} : {e}", path.display()))
}

fn round_trip<T: Serialize + DeserializeOwned + Default + PartialEq + std::fmt::Debug>(name: &str) {
    for line in golden(name).lines() {
        let [label, mode, expected] = line.splitn(3, '\t').collect::<Vec<_>>()[..] else {
            panic!("{name} : {line}")
        };
        let options: Options = match mode {
            "web" => WEB,
            "http" => HTTP,
            "noms" => STORED,
            "defaut" => DEFAULT,
            _ => panic!("{name} : mode {mode}"),
        };
        let value: T = options
            .from_str(expected)
            .unwrap_or_else(|e| panic!("{name} {label} {mode} : {e}\n{expected}"));
        let expected = with_top_lists(expected);
        assert_eq!(options.to_string(&value).unwrap(), *expected, "{name} {label} {mode}");
        if label == "vide" {
            assert_eq!(value, T::default(), "{name} : valeur par défaut");
            assert_eq!(json::from_str::<T>("{}").unwrap(), value, "{name} : objet vide");
        }
    }
}

/// Seul écart voulu avec le C#, qui perd le contenu des palmarès (`{}`) : ils portent leurs champs, vides quand on relit son JSON.
fn with_top_lists(expected: &str) -> std::borrow::Cow<'_, str> {
    if !expected.contains(r#"opTitles":[{},{}]"#) {
        return expected.into();
    }
    expected
        .replace(
            r#""topTitles":[{},{}]"#,
            r#""topTitles":[{"artist":"","title":"","plays":0},{"artist":"","title":"","plays":0}]"#,
        )
        .replace(
            r#""topArtists":[{},{}]"#,
            r#""topArtists":[{"artist":"","plays":0},{"artist":"","plays":0}]"#,
        )
        .replace(
            r#""TopTitles":[{},{}]"#,
            r#""TopTitles":[{"Artist":"","Title":"","Plays":0},{"Artist":"","Title":"","Plays":0}]"#,
        )
        .replace(
            r#""TopArtists":[{},{}]"#,
            r#""TopArtists":[{"Artist":"","Plays":0},{"Artist":"","Plays":0}]"#,
        )
        .into()
}

#[test]
fn the_report_summary_carries_its_top_lists() {
    let summary = ReportSummaryDto {
        top_titles: vec![TopTitleDto {
            artist: "Angèle".into(),
            title: "Bruxelles je t'aime".into(),
            plays: 2,
        }],
        top_artists: vec![TopArtistDto {
            artist: "Angèle".into(),
            plays: 3,
        }],
        ..Default::default()
    };
    let json = HTTP.to_string(&summary).unwrap();
    assert!(json.contains(r#""plays":2}]"#) && json.contains(r#""plays":3}]"#), "{json}");
    assert_eq!(HTTP.from_str::<ReportSummaryDto>(&json).unwrap(), summary);
}

macro_rules! records {
    ($($name:ident)*) => {
        #[test]
        fn every_record_is_written_and_read_like_the_original() {
            $( round_trip::<$name>(stringify!($name)); )*
            let mut known = vec![$( stringify!($name).to_owned() ),*];
            let mut files: Vec<String> = fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden")).unwrap()
                .map(|f| f.unwrap().path().file_stem().unwrap().to_str().unwrap().to_owned()).filter(|n| !n.starts_with('_')).collect();
            known.sort();
            files.sort();
            assert_eq!(files, known, "un fichier par type, un type par fichier");
        }
    };
}

records! {
    AccessChangedDto
    AccessSummaryLine
    ActionListDto
    ActionRunReportDto
    AdCampaignDto
    AdCampaignPlayDto
    AdCampaignReportDto
    AdCampaignSlotDto
    AirCommandDto
    AirCommandResultDto
    AirLockDto
    AircheckDayDto
    AircheckHourDto
    AircheckSettingsDto
    AircheckSettingsUpdateDto
    ApiErrorDto
    AsRunDto
    AsRunReportLineDto
    AudioAnalysisDto
    AudioLoggerStatusDto
    AuditEntryDto
    BroadcastOutputDto
    BroadcastOutputUpsertDto
    CategoryCreateRequest
    CategoryDto
    CategoryRuleDto
    ClockDto
    ClockSlotBranchDto
    ClockSlotDto
    CuePointsDto
    EncoderProfileDto
    EncoderStatusDto
    EventDto
    EventScheduleDto
    FreeHourRequest
    GenerationJobDto
    GenerationListReportDto
    GenerationPreviewDto
    GenerationPreviewHourDto
    GenerationReportDto
    GenerationRequestDto
    GridAssignmentDto
    GridExceptionDto
    HealthCheckDto
    HealthReportDto
    HealthTlsDto
    HeartbeatRequest
    HeartbeatResponse
    HookDto
    HostingDto
    IncidentDto
    LevelsDto
    LoadedHourLineDto
    LoadedHourRegenerationDto
    LoadedHourRegenerationRequest
    LoadedHourReloadDto
    LoadedHourReloadRequest
    LockResult
    LogEntriesRemovalDto
    LogEntriesRemovalRequest
    LogEntryDto
    LogEntryRemovalLineDto
    LogHourDto
    LogListDto
    LoginRequest
    LoginResponse
    LogoutRequest
    ManualCuesDto
    MediaCategoryMembershipRequest
    MediaCategoryMembershipResultDto
    MediaCategoryRefusalDto
    MediaCueDto
    MediaDeleteRefusalDto
    MediaDeleteRequest
    MediaDeleteResultDto
    MediaDeletedDto
    MediaDetailDto
    MediaHistoryDto
    MediaHistoryEntryDto
    MediaItemDto
    MediaMoveRequest
    MediaMoveResultDto
    MediaMoveUndoDto
    MediaMoveUndoGroupDto
    MediaPageDto
    MediaQueryDto
    MediaSearchRequest
    MediaTreeDto
    MediaTreeNodeDto
    MediaUpdateRequest
    MediaUploadRequest
    MediaUploadResultDto
    MusicTemplateDto
    MusicTemplateSlotDto
    NowPlayingDto
    OutputTestResultDto
    PermissionCategory
    PermissionInfo
    PermissionRuleDto
    PickSourceDto
    PlaylistEntryDto
    RegisterVoiceTrackRequest
    ReportSummaryDto
    RotationRulesDto
    ScanRunDto
    ScheduleConflictDto
    ScheduleConflictHelp
    ScreenMovePreviewDto
    ScreenMoveRequest
    ServerHealthDto
    ServerInfoDto
    SessionResumeRequest
    SilenceStateDto
    StationCreateRequest
    StationDto
    StationHostingDto
    StationStateDto
    StationSummaryDto
    StationUpdateRequest
    StereoToolBypassRequest
    StereoToolLicenceRequest
    StereoToolStatusDto
    StereoToolStsDto
    StereoToolStsUploadResultDto
    StereoToolUiTicketDto
    SyncVersionsDto
    ThemeContrastRule
    ThemeDerivation
    ThemeGuardResult
    ThemeProposalDto
    ThemeProposalRequest
    ThemeToken
    TotpEnrollConfirmRequest
    TotpEnrollConfirmResponse
    TotpEnrollRequest
    TotpEnrollmentDto
    TotpSessionRequest
    TotpVerifyRequest
    TriggerBindingDto
    UserDto
    UserUpsertRequest
    VirtualFolderCreateRequest
    VirtualFolderDto
    VirtualFolderMoveRequest
    VirtualFolderMoveResultDto
    VoiceDuckDto
    VoiceOverlayDto
    VoiceSlotFillRequest
    VoiceTrackContextDto
    VoiceTrackDto
    VoiceTrackPlacementDto
    VoiceTrackScheduleDayDto
    VoiceTrackScheduleDto
    VoiceTrackScheduleHourDto
    VoiceTrackScheduleItemDto
    WaveformDto
    WsMessageDto
}

macro_rules! enums {
    ($($name:ident)*) => {
        #[test]
        fn every_enum_value_travels_as_the_same_number_and_name() {
            let mut lines = String::new();
            $(
                for v in $name::ALL {
                    let (number, named) = (WEB.to_string(v).unwrap(), STORED.to_string(v).unwrap());
                    lines += &format!("{}\t{v}\t{}\t{number}\t{named}\n", stringify!($name), v.value());
                    assert_eq!(WEB.from_str::<$name>(&number).unwrap(), *v);
                    assert_eq!(STORED.from_str::<$name>(&named).unwrap(), *v);
                    assert_eq!(STORED.from_str::<$name>(&number).unwrap(), *v);
                    assert!(WEB.from_str::<$name>(&named).is_err(), "un nom ne se lit pas sur le réseau");
                }
                let unknown: $name = WEB.from_str("4242").unwrap();
                assert_eq!(unknown, $name::Unknown(4242));
                assert_eq!((WEB.to_string(&unknown).unwrap(), STORED.to_string(&unknown).unwrap()), ("4242".to_owned(), "4242".to_owned()));
            )*
            assert_eq!(lines, golden("_enumerations"));
        }
    };
}

enums! {
    AsRunExportFormat
    ClockSlotKind
    ConflictSeverity
    EncoderSignalSource
    EncoderState
    GenerationJobState
    GenerationStep
    HealthStatus
    InsertPosition
    ItemKind
    LockHolderKind
    MediaFileOutcome
    MetadataMode
    OutputTestOutcome
    PermissionScope
    ProcessingState
    ScanState
    ScheduleConflictKind
    ScheduleKind
    ScreenMoveTiming
    StreamCodec
    StreamServerKind
    ThemeTokenKind
    TriggerKind
    UserRole
    VoiceTrackScheduleKind
    VoiceTrackScheduleState
}

macro_rules! constants {
    ($($class:literal $path:path { $($name:ident)* })*) => {
        #[test]
        fn every_constant_has_the_same_value() {
            let mut lines = String::new();
            $({
                use $path as here;
                $( lines += &format!("{}.{}\t{}\n", $class, pascal(stringify!($name)), HTTP.to_string(&here::$name).unwrap()); )*
            })*
            // Une liste calculée en C# aussi : fonction en Rust.
            lines += &format!("PermissionCatalog.StationCodes\t{}\n", HTTP.to_string(permission_catalog::station_codes()).unwrap());
            let sorted = |text: &str| {
                let mut all: Vec<String> = text.lines().map(str::to_owned).collect();
                all.sort();
                all
            };
            assert_eq!(sorted(&lines), sorted(&golden("_constantes")));
        }
    };
}

fn pascal(name: &str) -> String {
    name.split('_').map(|w| w[..1].to_owned() + &w[1..].to_lowercase()).collect()
}

constants! {
    "AccessSummary" radio_contracts::access_summary { SUPER_ADMIN_TEXT NOTHING_TEXT DISABLED_TEXT }
    "AircheckConventions" radio_contracts::aircheck_conventions { BITRATE_CHOICES MIN_RETENTION_DAYS MAX_RETENTION_DAYS DEFAULT_BITRATE_KBPS }
    "ApiErrorCodes" radio_contracts::api_error_codes { STATION_NOT_HOSTED PERMISSION_DENIED TOTP_REQUIRED TOTP_ENROLLMENT_REQUIRED TOTP_INVALID TOTP_REPLAYED TOTP_CHALLENGE_EXPIRED TOTP_UNREADABLE TOTP_KEY_UNAVAILABLE TOTP_SESSION_REQUIRED SESSION_ENDED GENERATION_BUSY SCREEN_MOVE_CUT }
    "ClockConditions" radio_contracts::clock_conditions { FIRST_CONTRACT_MINOR MAX_BRANCHES ALL_DAYS DAY_MINUTES MAX_LABEL_LENGTH TOO_OLD_SERVER TOO_OLD_POSTE MAIN_LIST_ONLY }
    "ContractVersion" radio_contracts::contract_version { MAJOR MINOR }
    "CueNoneRules" radio_contracts::cue_none_rules { FIRST_CONTRACT_MINOR TOO_OLD }
    "CueRules" radio_contracts::cue_rules { MIN_FADE_MS MAX_FADE_MS }
    "FreeHourOnAirRules" radio_contracts::free_hour_on_air_rules { FIRST_CONTRACT_MINOR TOO_OLD }
    "FreeHourRules" radio_contracts::free_hour_rules { FIRST_CONTRACT_MINOR LABEL TOO_OLD OVERRUN_ADVICE }
    "GridRotation" radio_contracts::grid_rotation { DEFAULT MONTH_FIRST MONTH_LAST }
    "LegacyRoles" radio_contracts::legacy_roles { UNRESTRICTED_ADMIN_ONLY NO_STATION }
    "LevelsDto" radio_contracts::LevelsDto { FLOOR }
    "LoadedHourRegeneration" radio_contracts::loaded_hour_regeneration { PERMISSIONS FIRST_CONTRACT_MINOR TOO_OLD PREVIEW_CHANGED KEPT_MANUAL KEPT_MOVED KEPT_CUES KEPT_VOICE KEPT_NEXT_TO_VOICE KEPT_IMMINENT KEPT_PRELOADED KEPT_SCREEN_STARTED KEPT_SCREEN_SPLIT KEPT_SCREEN_INSERTED KEPT_UNKNOWN KEPT_FILLER KEPT_AFTER_STOP KEPT_ANNOUNCED KEPT_AFTER_PASSED KEPT_OTHER }
    "LoadedHourReload" radio_contracts::loaded_hour_reload { PERMISSIONS FIRST_CONTRACT_MINOR LABEL CHANGED_CHIP TOO_OLD PREVIEW_CHANGED REGENERATE_AFTER_EDIT TOO_LATE_NOTE MISSING_NOTE MISSING_REASON EDITED_WHILE_LOADED KEPT_MANUAL KEPT_FILLER KEPT_UNKNOWN KEPT_OTHER }
    "LogBulkRemoval" radio_contracts::log_bulk_removal { FIRST_CONTRACT_MINOR MAX_LINES TOO_OLD KEPT_LOADED KEPT_SCREEN KEPT_VOICE KEPT_PAST KEPT_UNKNOWN KEPT_SERVER_ERROR KEPT_UNCERTAIN SHOWN }
    "LogListDto" radio_contracts::LogListDto { MAIN_ID }
    "MediaCategoryRules" radio_contracts::media_category_rules { FIRST_CONTRACT_MINOR MAX_ITEMS REFUSED_PRIMARY REFUSED_ALREADY_PRIMARY REFUSED_NO_PRIMARY REFUSED_KIND }
    "MediaDeleteRules" radio_contracts::media_delete_rules { FIRST_CONTRACT_MINOR MAX_ITEMS }
    "MediaMoveRules" radio_contracts::media_move_rules { CONFIRM_THRESHOLD MAX_ITEMS }
    "Perm" radio_contracts::perm { AIR_COMMANDS KEPT_WHILE_ON_AIR KEPT_WHILE_CODE_DUE ANTENNE_VOIR ANTENNE_PILOTER ANTENNE_PLAYLIST ANTENNE_HEURES ANTENNE_STUDIO ANTENNE_FORCER ANTENNE_DECLENCHER MEDIATHEQUE_VOIR MEDIATHEQUE_ECOUTER MEDIATHEQUE_MARQUEURS MEDIATHEQUE_AJOUTER MEDIATHEQUE_MODIFIER MEDIATHEQUE_CLASSER MEDIATHEQUE_SUPPRIMER MEDIATHEQUE_SOURCES PROGRAMMATION_VOIR PROGRAMMATION_LOG PROGRAMMATION_GENERER PROGRAMMATION_HORLOGES PROGRAMMATION_GRILLE PROGRAMMATION_REGLES PROGRAMMATION_CAMPAGNES PROGRAMMATION_EVENEMENTS VOIX_VOIR VOIX_ENREGISTRER CARTWALL_VOIR CARTWALL_MODIFIER PIGES_VOIR PIGES_ECOUTER PIGES_TELECHARGER PIGES_REGLER RAPPORTS_VOIR RAPPORTS_EXPORTER DIFFUSION_VOIR DIFFUSION_ENCODEURS DIFFUSION_SORTIES TRAITEMENT_VOIR TRAITEMENT_BYPASS TRAITEMENT_REGLER TRAITEMENT_LICENCE STATIONS_VOIR STATIONS_MODIFIER STATIONS_ACTIVER STATIONS_CREER STATIONS_SUPPRIMER COMPTES_VOIR COMPTES_CREER COMPTES_MODIFIER COMPTES_DROITS COMPTES_SECURITE COMPTES_SUPPRIMER SERVEUR_JOURNAL SERVEUR_ALERTES SERVEUR_POSTES SERVEUR_STOCKAGE EVERYTHING }
    "PermissionCatalog" radio_contracts::permission_catalog { APPLICATIONS_PREFIX APPLICATIONS_CATEGORY }
    "ScreenInHourRules" radio_contracts::screen_in_hour_rules { FIRST_CONTRACT_MINOR TOO_OLD NOT_CUT }
    "SequenceDeletion" radio_contracts::sequence_deletion { FIRST_CONTRACT_MINOR TOO_OLD }
    "SessionContract" radio_contracts::session_contract { FIRST_CONTRACT_MINOR }
    "StationHostingStates" radio_contracts::station_hosting_states { ALL ON_AIR STARTING STOPPING STOPPED PENDING ERROR }
    "SyncDomains" radio_contracts::sync_domains { ALL CATEGORIES MEDIA CLOCKS GRID SEQUENCES RULES LISTS CAMPAIGNS LOG VOICE SETTINGS }
    "ThemeGuard" radio_contracts::theme_guard { MAX_DESCRIPTION_LENGTH MAX_NAME_LENGTH MAX_MISSING_SHARE }
    "ThemeManifest" radio_contracts::theme_manifest { TEXT_SURFACES ACCENT_TOKENS GROUP_SURFACES GROUP_TEXT GROUP_ACCENT GROUP_AIR GROUP_MODES GROUP_TYPES GROUP_METERS GROUP_CONTROLS }
    "TotpGuide" radio_contracts::totp_guide { FIRST_CONTRACT_MINOR ISSUER ENROLL_TITLE ENROLL_INTRO STEP1_TITLE STEP1_TEXT STEP2_TITLE STEP2_TEXT STEP2_MANUAL_LABEL STEP2_MANUAL_HINT STEP2_DUPLICATE STEP3_TITLE STEP3_TEXT RECOVERY_TITLE RECOVERY_INTRO RECOVERY_ONCE RECOVERY_KEEP RECOVERY_CONTINUE CODE_TITLE CODE_INTRO CODE_RECOVERY_HINT ENROLL_INVALID CODE_INVALID CODE_REPLAYED CHALLENGE_EXPIRED UNREADABLE KEY_UNAVAILABLE REVERIFY_TITLE REVERIFY_WAITING REVERIFY_REFUSED REVERIFY_NO_PHONE }
    "TrackedGeneration" radio_contracts::tracked_generation { FIRST_CONTRACT_MINOR MAX_DAYS TOO_LONG UNKNOWN LOST SESSION_LOST RECONNECTING }
    "VirtualFolderMoveRules" radio_contracts::virtual_folder_move_rules { FIRST_CONTRACT_MINOR }
    "VoiceOverlayRules" radio_contracts::voice_overlay_rules { DEFAULT_DUCK_DB MIN_DUCK_DB MAX_DUCK_DB DEFAULT_DOWN_MS DEFAULT_UP_MS MAX_FADE_MS MIN_GAIN_DB MAX_GAIN_DB }
    "VoiceSlotRules" radio_contracts::voice_slot_rules { DEFAULT_NOMINAL_MS MIN_NOMINAL_MS MAX_NOMINAL_MS PENDING_TITLE PENDING_NOTE MAX_DAYS }
    "VoiceTrackConventions" radio_contracts::voice_track_conventions { ARTIST COMMENT_PREFIX CATEGORY_CODE FILE_EXTENSION }
    "WeekMasks" radio_contracts::week_masks { LENGTH }
}

#[test]
fn numbers_are_written_with_the_same_digits() {
    let text = golden("_nombres");
    for line in text.lines() {
        let [bits, double, single_bits, single] = line.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{line}")
        };
        let value = f64::from_bits(bits.parse::<i64>().unwrap() as u64);
        assert_eq!(json::to_string(&Out(&value)).unwrap(), double);
        assert_eq!(json::from_str::<json::In<f64>>(double).unwrap().0.to_bits(), value.to_bits());
        if !single.is_empty() {
            let value = f32::from_bits(single_bits.parse::<i32>().unwrap() as u32);
            assert_eq!(json::to_string(&Out(&value)).unwrap(), single);
            assert_eq!(json::from_str::<json::In<f32>>(single).unwrap().0.to_bits(), value.to_bits());
        }
    }
}

#[test]
fn the_same_characters_are_escaped() {
    let ranges = |options: Options| {
        let mut all: Vec<(u32, u32)> = Vec::new();
        for c in (0..=0xFFFF).filter_map(char::from_u32) {
            if options.to_string(&c).unwrap().contains("\\u") {
                let code = u32::from(c);
                match all.last_mut() {
                    // Le C# ne coupe pas non plus l'intervalle aux demi-codes, qui ne sont pas des caractères.
                    Some(last) if last.1 + 1 == code => last.1 = code,
                    _ => all.push((code, code)),
                }
            }
        }
        all.iter().map(|(a, b)| format!("{a:04X}-{b:04X}")).collect::<Vec<_>>().join(" ")
    };
    let sample = "\u{8}\t\n\u{c}\r\"\\/\u{1f}\u{2028}é😀𝄞\u{10FFFF}";
    let lines = format!(
        "web\t{}\nhttp\t{}\nexemple\t{}\nexemple\t{}\n",
        ranges(WEB),
        ranges(HTTP),
        WEB.to_string(sample).unwrap(),
        HTTP.to_string(sample).unwrap()
    );
    assert_eq!(lines, golden("_caracteres"));
}

#[test]
fn indented_files_are_laid_out_the_same_way() {
    let text = golden("_indente");
    let hour: LogHourDto = FILE.from_str(&text).unwrap();
    assert_eq!(FILE.to_string(&hour).unwrap() + "\n", text);
}

/// Écrit comme une réponse REST.
pub fn written<T: Wire>(value: &T) -> String {
    HTTP.to_string(&Out(value)).unwrap()
}
