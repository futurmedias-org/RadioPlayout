//! Les magasins de l'API face à un serveur simulé : routes appelées, serveur trop ancien jamais interrogé, réponse perdue jamais dite « refusée ».

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use radio_automation::cartwall::CartwallLayout;
use radio_client_core::Error;
use radio_client_core::api::api_client::MULTIPART_LIMIT;
use radio_client_core::api::api_media_store::{ApiMediaStore, CATEGORY_CREATE_TOO_OLD};
use radio_client_core::api::api_stores::{ApiCartwallStore, ApiCueStore, ApiLogStore};
use radio_client_core::api::media_localizer::MediaLocalizer;
use radio_client_core::api::transport::{HttpResponse, UploadSource};
use radio_client_core::cartwall_store::CartwallStore;
use radio_client_core::cue_store::CueStore;
use radio_client_core::generation_tracking::generation_outcome;
use radio_client_core::log_edit_outcome;
use radio_client_core::log_store::LogStore;
use radio_client_core::media_store::MediaStore;
use radio_contracts::json;
use radio_contracts::{
    ApiErrorDto, CategoryCreateRequest, CategoryDto, DateTime, GenerationJobDto, GenerationJobState, GenerationReportDto,
    GenerationRequestDto, ItemKind, LoadedHourRegenerationDto, LoadedHourReloadDto, LogEntriesRemovalDto, LogEntryRemovalLineDto,
    LogHourDto, LoginResponse, MediaCategoryMembershipRequest, MediaCategoryMembershipResultDto, MediaMoveRequest, MediaPageDto,
    MediaQueryDto, ScreenMoveTiming, TotpEnrollConfirmRequest, TotpEnrollConfirmResponse, TotpEnrollRequest, TotpEnrollmentDto,
    TotpVerifyRequest, VirtualFolderDto, VirtualFolderMoveResultDto, api_error_codes, free_hour_rules, loaded_hour_regeneration,
    loaded_hour_reload, log_bulk_removal, screen_in_hour_rules,
};

use super::fake_api::{FakeApi, bare, cut, error, ok, with_status};
use super::scratch::Scratch;

const STATION: &str = "/api/stations/RADIO";

fn not_supported<T: std::fmt::Debug>(answer: Result<T, Error>) -> String {
    match answer.unwrap_err() {
        Error::NotSupported(message) => message,
        other => panic!("{other:?}"),
    }
}

fn api_error<T: std::fmt::Debug>(answer: Result<T, Error>) -> radio_client_core::ApiError {
    answer.unwrap_err().api().unwrap().clone()
}

// ------------------------------------------------------------------ retrait groupé (1.32)

#[tokio::test]
async fn through_the_api_the_lines_are_posted_once_to_the_route_of_1_32() {
    let (server, api) = FakeApi::modern("1.32", |m, p, _| {
        let answer = LogEntriesRemovalDto {
            kept: vec![LogEntryRemovalLineDto {
                reason: Some(log_bulk_removal::KEPT_VOICE.to_owned()),
                ..LogEntryRemovalLineDto::default()
            }],
            ..LogEntriesRemovalDto::default()
        };
        (m == "POST" && p == "/api/stations/RADIO/log/entries/remove").then(|| ok(&answer))?
    })
    .await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(store.supports_bulk_removal());
    let done = store.remove_entries(1, &[4, 5]).await.unwrap();
    assert_eq!(done.kept.len(), 1);
    assert_eq!(done.kept[0].reason.as_deref(), Some(log_bulk_removal::KEPT_VOICE));
    let posts = server.seen("POST", "/entries/remove");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].body, r#"{"entryIds":[4,5]}"#);
}

#[tokio::test]
async fn an_older_server_is_never_asked_and_a_missing_route_reads_as_too_old() {
    let (old, api) = FakeApi::modern("1.30", |_, _, _| None).await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(!store.supports_bulk_removal());
    assert_eq!(not_supported(store.remove_entries(1, &[4]).await), log_bulk_removal::TOO_OLD);
    assert!(!old.asked("/entries/remove"));

    let (_, api) = FakeApi::modern("1.32", |_, _, _| None).await;
    assert_eq!(
        not_supported(ApiLogStore::new(api, "RADIO").remove_entries(1, &[4]).await),
        log_bulk_removal::TOO_OLD
    );
}

#[tokio::test]
async fn without_an_answer_the_store_says_maybe_and_a_written_refusal_stays_a_refusal() {
    for failure in ["coupure", "mandataire", "erreur interne"] {
        let (_, api) = FakeApi::modern("1.32", move |_, p, _| match failure {
            _ if !p.ends_with("/entries/remove") => None,
            "coupure" => cut(),
            "mandataire" => bare(502),
            _ => bare(500),
        })
        .await;
        let answer = ApiLogStore::new(api, "RADIO").remove_entries(1, &[4]).await;
        assert!(matches!(answer, Err(Error::LogRemovalUnknown)), "{failure} : {answer:?}");
    }
    let (_, api) = FakeApi::modern("1.32", |_, _, _| error(400, "requête invalide", "Aucune ligne à retirer.")).await;
    let said = api_error(ApiLogStore::new(api, "RADIO").remove_entries(1, &[4]).await);
    assert_eq!(said.error.unwrap().detail.as_deref(), Some("Aucune ligne à retirer."));
}

// ------------------------------------------------------------------ messages du second facteur

#[test]
fn the_generated_json_context_alone_handles_the_second_factor_messages() {
    let text = |s: &str| s.to_owned();
    let verify = TotpVerifyRequest {
        challenge: text("c"),
        code: text("123456"),
        client_name: Some(text("poste")),
        ..TotpVerifyRequest::default()
    };
    assert_eq!(
        json::HTTP.to_string(&verify).unwrap(),
        r#"{"challenge":"c","code":"123456","clientName":"poste"}"#
    );
    let enroll = TotpEnrollRequest { challenge: text("c") };
    assert_eq!(json::HTTP.to_string(&enroll).unwrap(), r#"{"challenge":"c"}"#);
    let confirm = TotpEnrollConfirmRequest {
        challenge: text("c"),
        code: text("1"),
        client_name: Some(text("p")),
        ..TotpEnrollConfirmRequest::default()
    };
    assert_eq!(
        json::HTTP.to_string(&confirm).unwrap(),
        r#"{"challenge":"c","code":"1","clientName":"p"}"#
    );

    let enrollment: TotpEnrollmentDto = json::from_str(
        r#"{"issuer":"Radio Playout","account":"julie","secret":"ABC","otpAuthUri":"otpauth://x","qrRows":["10","01"],"digits":6,"periodSeconds":30}"#,
    )
    .unwrap();
    assert_eq!(enrollment.qr_rows, ["10", "01"]);
    assert_eq!(enrollment.period_seconds, 30);
    let refusal: ApiErrorDto =
        json::from_str(r#"{"error":"code requis","detail":null,"serverContract":"1.20","code":"totp_required","challenge":"c"}"#).unwrap();
    assert_eq!(refusal.challenge.as_deref(), Some("c"));
    let login = r#"{"token":"t","expiresUtc":"2026-11-06T12:00:00Z","user":{"id":1,"username":"julie","displayName":"Julie","role":1,"isEnabled":true,"allowedStations":[],"lastLoginUtc":null},"stations":[],"serverContract":"1.20","serverVersion":"x","recoveryCodesLeft":9}"#;
    assert_eq!(json::from_str::<LoginResponse>(login).unwrap().recovery_codes_left, Some(9));
    let confirmed: TotpEnrollConfirmResponse = json::from_str(&format!(r#"{{"login":{login},"recoveryCodes":["A","B"]}}"#)).unwrap();
    assert_eq!(confirmed.recovery_codes, ["A", "B"]);
    assert_eq!(confirmed.login.token, "t");
}

// ------------------------------------------------------------------ cues, dossiers, catégories

#[tokio::test]
async fn the_api_store_offers_removal_from_contract_1_37_only() {
    for (contract, offered) in [("1.35", false), ("1.36", false), ("1.37", true)] {
        let (_, api) = FakeApi::modern(contract, |_, _, _| None).await;
        assert_eq!(ApiCueStore::new(api).none_unavailable_reason().is_none(), offered, "{contract}");
    }
}

#[tokio::test]
async fn the_api_store_sends_the_move_only_to_a_1_36_server_and_keeps_its_refusals() {
    let (server, api) = FakeApi::modern("1.36", |m, p, _| {
        let moved = VirtualFolderMoveResultDto {
            applied: true,
            folder: Some(folder(7, Some(3), "Rock", "/Été/Rock")),
            ..VirtualFolderMoveResultDto::default()
        };
        (m == "POST" && p == "/api/stations/RADIO/media/folders/7/move").then(|| ok(&moved))?
    })
    .await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert!(store.can_move_folders());
    assert_eq!(
        store.move_folder(7, Some(3), false).await.unwrap().folder.unwrap().path,
        "/Été/Rock"
    );
    assert!(server.last().body.contains("\"parentId\":3"));

    server.answer(|_, _, _| error(409, "opération refusée", "Le dossier « Rock » existe déjà dans « Été »."));
    assert!(
        api_error(store.move_folder(7, Some(3), false).await)
            .to_string()
            .contains("existe déjà")
    );
    server.answer(|_, _, _| None);
    assert!(not_supported(store.move_folder(7, Some(3), false).await).contains("1.36"));

    // Serveur plus ancien : rien ne part.
    let (old, api) = FakeApi::modern("1.35", |_, _, _| None).await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert!(!store.can_move_folders());
    assert!(not_supported(store.move_folder(7, Some(3), false).await).contains("1.36"));
    assert!(!old.asked("/move"));
}

fn folder(id: i32, parent_id: Option<i32>, name: &str, path: &str) -> VirtualFolderDto {
    VirtualFolderDto {
        id,
        station_id: 1,
        parent_id,
        name: name.to_owned(),
        path: path.to_owned(),
    }
}

#[tokio::test]
async fn the_api_store_sends_the_parent_to_the_server() {
    let (server, api) = FakeApi::modern("1.35", |m, p, _| {
        (m == "POST" && p == "/api/stations/RADIO/media/folders").then(|| ok(&folder(9, Some(4), "Rock", "/Sélection/Rock")))?
    })
    .await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert_eq!(store.create_folder("Rock", Some(4)).await.unwrap().parent_id, Some(4));
    assert!(server.last().body.contains("\"parentId\":4"));
    store.create_folder("A la racine", None).await.unwrap();
    assert!(server.last().body.contains("\"parentId\":null"));
}

#[tokio::test]
async fn a_server_refusal_of_the_parent_keeps_its_own_words() {
    let (_, api) = FakeApi::modern("1.35", |_, _, _| error(400, "Dossier n° 4 inconnu pour cette station.", "")).await;
    let refusal = api_error(ApiMediaStore::new(api, "RADIO").create_folder("Rock", Some(4)).await);
    assert!(refusal.to_string().contains("Dossier n° 4 inconnu"));
}

/// Du test C# du même nom, la partie du magasin ; ce que l'écran en montre revient à `radio-client-presentation`.
#[tokio::test]
async fn a_server_older_than_1_19_gets_a_written_message_not_a_failure() {
    let (server, api) = FakeApi::modern("1.18", |_, _, _| None).await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert!(store.can_move_media(), "le rôle suffit : c'est le serveur qui ne sait pas");
    let request = MediaMoveRequest {
        ids: vec![1],
        category_id: Some(2),
        ..MediaMoveRequest::default()
    };
    let message = not_supported(store.move_media(&request).await);
    for part in ["trop ancien", "1.19", "mettez-le à jour"] {
        assert!(message.contains(part), "{message}");
    }
    not_supported(store.create_folder("X", None).await);

    // Une erreur du serveur garde son message : ce n'est pas une route absente.
    server.answer(|_, _, _| error(404, "station inconnue", "RADIO"));
    assert!(api_error(store.move_media(&request).await).to_string().contains("station inconnue"));
}

/// Du test C# du même nom, la partie du magasin.
#[tokio::test]
async fn through_the_api_a_409_after_the_list_was_read_is_written_with_the_server_detail() {
    const DETAIL: &str = "La catégorie VIDE porte encore 3 élément(s) : déplacez-les ou supprimez-les d'abord.";
    let (server, api) = FakeApi::modern("1.25", |m, _, _| {
        (m == "DELETE").then(|| error(409, "opération refusée", DETAIL))?
    })
    .await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert!(store.can_manage_categories());
    let refusal = api_error(store.delete_category(5).await);
    assert_eq!(refusal.status, 409);
    assert_eq!(refusal.error.unwrap().detail.as_deref(), Some(DETAIL));
    assert_eq!(server.seen("DELETE", "/categories/5")[0].path, format!("{STATION}/categories/5"));
}

#[tokio::test]
async fn through_the_api_a_deleted_category_comes_back_as_the_server_returns_it() {
    let (_, api) = FakeApi::modern("1.25", |m, p, _| {
        let category = CategoryDto {
            id: 5,
            code: "VIDE".to_owned(),
            ..CategoryDto::default()
        };
        (m == "DELETE" && p == "/api/stations/RADIO/categories/5").then(|| ok(&category))?
    })
    .await;
    assert_eq!(ApiMediaStore::new(api, "RADIO").delete_category(5).await.unwrap().code, "VIDE");
}

/// Du test C# du même nom, la partie du magasin.
#[tokio::test]
async fn through_the_api_creation_posts_the_form_and_a_refusal_is_the_server_sentence() {
    const TWICE: &str = "La catégorie VIDE existe déjà pour cette station.";
    let (server, api) = FakeApi::modern("1.25", |m, p, b| {
        if m != "POST" || p != "/api/stations/RADIO/categories" {
            return None;
        }
        if b.contains("\"VIDE\"") {
            return error(409, "opération refusée", TWICE);
        }
        ok(&CategoryDto {
            id: 6,
            code: "JINGLES".to_owned(),
            ..CategoryDto::default()
        })
    })
    .await;
    let store = ApiMediaStore::new(api, "RADIO");
    let mut request = CategoryCreateRequest {
        code: "VIDE".to_owned(),
        ..CategoryCreateRequest::default()
    };
    assert_eq!(
        api_error(store.create_category(&request).await).error.unwrap().detail.as_deref(),
        Some(TWICE)
    );
    request = CategoryCreateRequest {
        code: "JINGLES".to_owned(),
        name: Some("Jingles".to_owned()),
        kind: ItemKind::Jingle,
        color: Some("#F59E0B".to_owned()),
    };
    assert_eq!(store.create_category(&request).await.unwrap().id, 6);
    let body = server.last().body;
    for part in [
        "\"code\":\"JINGLES\"",
        "\"name\":\"Jingles\"",
        "\"kind\":1",
        "\"color\":\"#F59E0B\"",
    ] {
        assert!(body.contains(part), "{body}");
    }
}

#[tokio::test]
async fn a_server_older_than_1_14_cannot_create_and_the_post_says_why() {
    let (_, api) = FakeApi::modern("1.13", |_, _, _| None).await;
    let request = CategoryCreateRequest {
        code: "X".to_owned(),
        ..CategoryCreateRequest::default()
    };
    assert_eq!(
        not_supported(ApiMediaStore::new(api, "RADIO").create_category(&request).await),
        CATEGORY_CREATE_TOO_OLD
    );
}

#[tokio::test]
async fn the_api_store_asks_for_secondary_categories_only_from_a_1_35_server() {
    let request = MediaCategoryMembershipRequest {
        ids: vec![1],
        category_id: 2,
        remove: true,
    };
    let (old, api) = FakeApi::modern("1.30", |_, _, _| None).await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert!(!store.has_secondary_categories());
    let message = not_supported(store.set_secondary_category(&request).await);
    assert!(message.contains("trop ancien") && message.contains("1.33"), "{message}");
    assert!(!old.asked("/media/categories"));

    let (recent, api) = FakeApi::modern("1.33", |m, p, _| match m {
        "POST" if p.ends_with("/media/categories") => ok(&MediaCategoryMembershipResultDto {
            changed: 1,
            ..MediaCategoryMembershipResultDto::default()
        }),
        "GET" if p.contains("/media/page") => ok(&MediaPageDto::default()),
        _ => None,
    })
    .await;
    let store = ApiMediaStore::new(api, "RADIO");
    assert!(store.has_secondary_categories());
    assert_eq!(store.set_secondary_category(&request).await.unwrap().changed, 1);
    let body = recent.last().body;
    assert!(body.contains("\"remove\":true") && body.contains("\"categoryId\":2"), "{body}");
    let mut query = MediaQueryDto {
        category_id: Some(2),
        include_secondary: true,
        ..MediaQueryDto::default()
    };
    store.page(&query).await.unwrap();
    let path = recent.last().path;
    assert!(path.contains("category=2") && path.contains("secondary=true"), "{path}");
    query.include_secondary = false;
    store.page(&query).await.unwrap();
    assert!(!recent.last().path.contains("secondary"));
}

// ------------------------------------------------------------------ heures du log

#[tokio::test]
async fn through_the_api_marking_puts_to_the_route_of_1_29_and_removing_a_screen_deletes_it() {
    let hour = DateTime::utc(2026, 11, 11, 19, 0, 0);
    let (server, api) = FakeApi::modern("1.29", |m, p, _| {
        let answer = LogHourDto {
            is_free: m == "PUT",
            ..LogHourDto::default()
        };
        (p.ends_with("/free") || p.contains("/screens/")).then(|| ok(&answer))?
    })
    .await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(store.supports_free_hours());
    assert!(
        !store.supports_loaded_free_hours(),
        "un serveur 1.29 ne marque pas une heure chargée"
    );
    assert!(store.set_hour_free(1, hour, true).await.unwrap().is_free);
    store.remove_screen_from_hour(1, hour, 7).await.unwrap();
    let put = &server.seen("PUT", "")[0];
    assert_eq!(put.path, "/api/stations/RADIO/log/hours/2026-11-11T19:00:00.0000000Z/free");
    assert!(put.body.contains("\"isFree\":true"));
    assert_eq!(
        server.seen("DELETE", "")[0].path,
        "/api/stations/RADIO/log/hours/2026-11-11T19:00:00.0000000Z/screens/7"
    );
}

#[tokio::test]
async fn a_1_33_server_marks_a_loaded_hour_through_the_same_route_and_its_refusal_is_shown_as_it_is() {
    const WHY: &str = "L'heure de 20 h a déjà commencé à l'antenne : elle ne peut plus être marquée heure libre.";
    let (server, api) = FakeApi::modern("1.31", |m, _, _| (m == "PUT").then(|| error(409, "opération refusée", WHY))?).await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(store.supports_loaded_free_hours());
    let refused = api_error(store.set_hour_free(1, DateTime::utc(2026, 11, 11, 19, 0, 0), true).await);
    assert!(
        refused.to_string().contains(WHY),
        "le refus du serveur, tel quel : jamais « trop ancien »"
    );
    assert_eq!(
        server.seen("PUT", "")[0].path,
        "/api/stations/RADIO/log/hours/2026-11-11T19:00:00.0000000Z/free"
    );
}

#[tokio::test]
async fn a_server_older_than_1_29_is_never_asked_and_a_missing_route_reads_as_too_old() {
    let hour = DateTime::utc(2026, 11, 11, 19, 0, 0);
    let (old, api) = FakeApi::modern("1.28", |_, _, _| None).await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(!store.supports_free_hours());
    assert_eq!(not_supported(store.set_hour_free(1, hour, true).await), free_hour_rules::TOO_OLD);
    assert_eq!(
        not_supported(store.remove_screen_from_hour(1, hour, 7).await),
        free_hour_rules::TOO_OLD
    );
    assert!(!old.asked("/free") && !old.asked("/screens/"));

    let (_, api) = FakeApi::modern("1.29", |_, _, _| None).await;
    assert_eq!(
        not_supported(ApiLogStore::new(api, "RADIO").set_hour_free(1, hour, true).await),
        free_hour_rules::TOO_OLD
    );
}

#[tokio::test]
async fn through_the_api_the_preview_then_the_confirmation_post_to_the_route_of_1_26() {
    let hour = DateTime::utc(2026, 11, 8, 13, 0, 0);
    let (server, api) = FakeApi::modern("1.26", |m, p, _| {
        let answer = LoadedHourRegenerationDto {
            confirm_question: Some("Régénérer la suite de l'heure 14:00 ?".to_owned()),
            done: 4,
            preview_token: Some("jeton-14".to_owned()),
            ..LoadedHourRegenerationDto::default()
        };
        (m == "POST" && p.ends_with("/regenerate-loaded")).then(|| ok(&answer))?
    })
    .await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(store.regenerates_loaded_hours());
    let preview = store.regenerate_loaded_hour(1, hour, false, None).await.unwrap();
    assert_eq!(preview.confirm_question.as_deref(), Some("Régénérer la suite de l'heure 14:00 ?"));
    assert_eq!(preview.done, 4);
    assert_eq!(preview.preview_token.as_deref(), Some("jeton-14"));
    store
        .regenerate_loaded_hour(1, hour, true, preview.preview_token.as_deref())
        .await
        .unwrap();
    let calls = server.seen("POST", "/regenerate-loaded");
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert_eq!(
            call.path,
            "/api/stations/RADIO/log/hours/2026-11-08T13:00:00.0000000Z/regenerate-loaded"
        );
    }
    assert!(calls[0].body.contains("\"confirmed\":false"));
    assert!(calls[1].body.contains("\"confirmed\":true") && calls[1].body.contains("\"previewToken\":\"jeton-14\""));
}

#[tokio::test]
async fn a_server_older_than_1_26_is_never_asked_and_the_post_says_why() {
    let (server, api) = FakeApi::modern("1.25", |_, _, _| None).await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(!store.regenerates_loaded_hours());
    let answer = store
        .regenerate_loaded_hour(1, DateTime::utc(2026, 11, 8, 13, 0, 0), false, None)
        .await;
    assert_eq!(not_supported(answer), loaded_hour_regeneration::TOO_OLD);
    assert!(!server.asked("regenerate-loaded"));
}

#[tokio::test]
async fn through_the_api_reload_posts_to_the_route_of_1_35_and_a_confirmation_without_answer_is_maybe() {
    let hour = DateTime::utc(2026, 11, 17, 13, 0, 0);
    let (server, api) = FakeApi::modern("1.35", |_, p, _| {
        let answer = LoadedHourReloadDto {
            preview_token: Some("t".to_owned()),
            ..LoadedHourReloadDto::default()
        };
        p.ends_with("/reload").then(|| ok(&answer))?
    })
    .await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(store.edits_loaded_hours());
    assert_eq!(
        store
            .reload_loaded_hour(1, hour, false, None)
            .await
            .unwrap()
            .preview_token
            .as_deref(),
        Some("t")
    );
    let post = &server.seen("POST", "/reload")[0];
    assert_eq!(post.path, "/api/stations/RADIO/log/hours/2026-11-17T13:00:00.0000000Z/reload");
    assert!(post.body.contains("\"confirmed\":false"));

    let (_, api) = FakeApi::modern("1.35", |_, p, _| p.ends_with("/reload").then(|| bare(504))?).await;
    match ApiLogStore::new(api, "RADIO").reload_loaded_hour(1, hour, true, Some("t")).await {
        Err(Error::GenerationOutcomeUnknown(message)) => assert_eq!(message, generation_outcome::RELOAD_UNKNOWN),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_server_older_than_1_35_is_never_asked_and_a_missing_route_reads_as_too_old() {
    let hour = DateTime::utc(2026, 11, 17, 13, 0, 0);
    let (old, api) = FakeApi::modern("1.34", |_, _, _| None).await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(!store.edits_loaded_hours());
    assert_eq!(
        not_supported(store.reload_loaded_hour(1, hour, false, None).await),
        loaded_hour_reload::TOO_OLD
    );
    assert!(!old.asked("/reload"));

    let (_, api) = FakeApi::modern("1.35", |_, _, _| None).await;
    let answer = ApiLogStore::new(api, "RADIO").reload_loaded_hour(1, hour, true, Some("t")).await;
    assert_eq!(not_supported(answer), loaded_hour_reload::TOO_OLD);
}

#[tokio::test]
async fn through_the_api_the_routes_of_1_31_are_called_and_a_missing_route_or_no_answer_never_reads_as_refused() {
    let ten = DateTime::utc(2026, 11, 17, 10, 0, 0);
    let (server, api) = FakeApi::modern("1.34", |_, p, _| match p {
        _ if p.contains("/entries/99") => cut(),
        _ if p.contains("/entries/98") => bare(502),
        _ if p.contains("/entries/97") => error(404, "ligne introuvable", "Cette ligne n'est plus dans l'écran : relisez l'heure."),
        _ if p.contains("/screens/") => ok(&LogHourDto::default()),
        _ => None,
    })
    .await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(store.supports_screen_edits_in_hour());
    store.remove_screen_line_from_hour(1, ten, 7, 42).await.unwrap();
    store
        .move_screen_in_hour(1, ten, 7, 3, Some(12), ScreenMoveTiming::Ask)
        .await
        .unwrap();
    let base = "/api/stations/RADIO/log/hours/2026-11-17T10:00:00.0000000Z/screens/7";
    assert_eq!(server.seen("DELETE", "")[0].path, format!("{base}/entries/42"));
    let post = &server.seen("POST", "/move")[0];
    assert_eq!(post.path, format!("{base}/move"));
    assert!(post.body.contains("\"position\":3") && post.body.contains("\"expectedVersion\":12"));

    for lost in [99, 98] {
        match store.remove_screen_line_from_hour(1, ten, 7, lost).await {
            Err(Error::LogEditOutcomeUnknown(message)) => assert_eq!(message, log_edit_outcome::LINE_REMOVAL),
            other => panic!("{other:?}"),
        }
    }
    let written = api_error(store.remove_screen_line_from_hour(1, ten, 7, 97).await);
    assert!(
        written.to_string().contains("relisez l'heure"),
        "un 404 écrit par le serveur reste son message"
    );

    let (_, api) = FakeApi::modern("1.34", |_, _, _| None).await;
    let answer = ApiLogStore::new(api, "RADIO")
        .move_screen_in_hour(1, ten, 7, 0, None, ScreenMoveTiming::Ask)
        .await;
    assert_eq!(not_supported(answer), screen_in_hour_rules::TOO_OLD);
    let (old, api) = FakeApi::modern("1.33", |_, _, _| None).await;
    let store = ApiLogStore::new(api, "RADIO");
    assert!(!store.supports_screen_edits_in_hour());
    not_supported(store.remove_screen_line_from_hour(1, ten, 7, 42).await);
    assert!(!old.asked("/screens/"));
}

// ------------------------------------------------------------------ générations longues (1.27)

fn job(id: &str, state: GenerationJobState, done: i32) -> GenerationJobDto {
    GenerationJobDto {
        id: id.to_owned(),
        station_id: 1,
        state,
        hours_done: done,
        hours_total: 72,
        report: (state == GenerationJobState::Succeeded).then(GenerationReportDto::default),
        ..GenerationJobDto::default()
    }
}

fn whole_day() -> GenerationRequestDto {
    let from = DateTime::utc(2026, 11, 8, 23, 0, 0);
    GenerationRequestDto {
        from_utc: from,
        to_utc: DateTime::utc(2026, 11, 9, 23, 0, 0),
        all_lists: Some(true),
        ..GenerationRequestDto::default()
    }
}

fn quick(api: Arc<radio_client_core::api::api_client::ApiClient>, lost: Duration) -> ApiLogStore {
    let mut store = ApiLogStore::new(api, "RADIO");
    store.generation_poll_interval = Duration::from_millis(5);
    store.generation_lost_limit = lost;
    store
}

/// Du test C# du même nom, la partie du magasin : délai ordinaire court, serveur 1.26 lent.
#[tokio::test]
async fn a_generation_answered_after_the_ordinary_delay_is_never_reported_as_refused() {
    let (server, api) = FakeApi::with_timeout("1.26", Some(Duration::from_millis(100)), |m, p, _| {
        (m == "POST" && p.ends_with("/log/generate")).then(|| ok(&GenerationReportDto::default()))?
    })
    .await;
    *server.latency.lock().unwrap() = Some(("/log/generate", Duration::from_millis(400)));
    let store = quick(api, Duration::from_secs(60));
    assert!(!store.tracks_generations());
    store.run_generation(1, &whole_day(), None).await.unwrap();
}

/// Du test C# du même nom, la partie du magasin.
#[tokio::test]
async fn a_1_26_server_that_never_answers_or_a_cutting_proxy_is_written_as_maybe_still_running_and_the_hours_are_read_again() {
    let (server, api) = FakeApi::modern("1.26", |_, _, _| ok(&GenerationReportDto::default())).await;
    *server.latency.lock().unwrap() = Some(("/log/generate", Duration::from_secs(5)));
    let mut store = quick(api, Duration::from_secs(60));
    store.legacy_generation_limit = Duration::from_millis(100);
    let unknown =
        |answer: Result<GenerationReportDto, Error>| assert!(matches!(answer, Err(Error::GenerationOutcomeUnknown(_))), "{answer:?}");
    unknown(store.run_generation(1, &whole_day(), None).await);
    *server.latency.lock().unwrap() = None;
    server.answer(|_, _, _| bare(504));
    unknown(store.run_generation(1, &whole_day(), None).await);
}

/// Du test C# du même nom, la partie du magasin.
#[tokio::test]
async fn a_network_loss_while_following_reconnects_without_stopping_anything_and_a_vanished_generation_is_never_refused() {
    let reads = AtomicUsize::new(0);
    let (_, api) = FakeApi::modern("1.27", move |m, p, _| match (m, p) {
        ("POST", _) if p.ends_with("/generate/jobs") => with_status(202, &job("g2", GenerationJobState::Running, 0)),
        ("GET", _) if p.ends_with("/generate/jobs/g2") => match reads.fetch_add(1, Ordering::SeqCst) + 1 {
            2 | 3 => cut(),
            4 => bare(502),
            n if n < 5 => ok(&job("g2", GenerationJobState::Running, 30)),
            _ => ok(&job("g2", GenerationJobState::Succeeded, 72)),
        },
        _ => None,
    })
    .await;
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    let progress: radio_client_core::runtime::Progress<_> =
        Arc::new(move |p: radio_client_core::generation_tracking::GenerationProgress| seen.lock().unwrap().push(p.reconnecting));
    quick(api, Duration::from_secs(60))
        .run_generation(1, &whole_day(), Some(&progress))
        .await
        .unwrap();
    let steps = steps.lock().unwrap().clone();
    assert!(steps.contains(&true), "le poste dit qu'il reprend la liaison : {steps:?}");
    assert_eq!(steps.last(), Some(&false));

    // Serveur redémarré entre-temps : il ne connaît plus la génération (404 écrit).
    let (_, api) = FakeApi::modern("1.27", |m, _, _| match m {
        "POST" => with_status(202, &job("g3", GenerationJobState::Running, 5)),
        _ => error(404, "génération inconnue", "ce serveur ne connaît pas (ou plus) cette génération"),
    })
    .await;
    let lost = quick(api, Duration::from_secs(60)).run_generation(1, &whole_day(), None).await;
    assert!(matches!(lost, Err(Error::GenerationOutcomeUnknown(_))), "{lost:?}");

    // Liaison perdue trop longtemps.
    let (_, api) = FakeApi::modern("1.27", |m, _, _| match m {
        "POST" => with_status(202, &job("g4", GenerationJobState::Running, 5)),
        _ => cut(),
    })
    .await;
    let lost = quick(api, Duration::from_millis(100)).run_generation(1, &whole_day(), None).await;
    assert!(matches!(lost, Err(Error::GenerationOutcomeUnknown(_))), "{lost:?}");
}

/// Du test C# du même nom, la partie du magasin.
#[tokio::test]
async fn a_lock_held_by_the_night_is_a_written_refusal_and_a_generation_stopped_on_the_server_says_what_is_written() {
    const NIGHT: &str = "Une génération est déjà en cours pour cette station (génération automatique depuis 03:30:02 UTC) : réessayez quand elle sera terminée.";
    let (_, api) = FakeApi::modern("1.27", |m, p, _| match m {
        "POST" => busy(NIGHT),
        _ if p.ends_with("/generate/jobs/current") => bare(204),
        _ => None,
    })
    .await;
    match quick(api, Duration::from_secs(60)).run_generation(1, &whole_day(), None).await {
        Err(Error::GenerationInProgress(refusal)) => {
            assert!(refusal.message.contains(NIGHT), "{}", refusal.message);
            assert!(refusal.running.is_none());
        }
        other => panic!("{other:?}"),
    }

    const STOPPED: &str = "génération interrompue par l'arrêt du serveur ; « Écran pub H15 » a été écrite.";
    let (_, api) = FakeApi::modern("1.27", |m, _, _| match m {
        "POST" => with_status(202, &job("g7", GenerationJobState::Running, 10)),
        _ => ok(&GenerationJobDto {
            error: Some(STOPPED.to_owned()),
            ..job("g7", GenerationJobState::Failed, 50)
        }),
    })
    .await;
    match quick(api, Duration::from_secs(60)).run_generation(1, &whole_day(), None).await {
        Err(Error::GenerationInterrupted(job)) => assert_eq!(job.error.as_deref(), Some(STOPPED)),
        other => panic!("{other:?}"),
    }
}

fn busy(detail: &str) -> Option<super::fake_api::Answer> {
    let refusal = ApiErrorDto {
        error: "génération en cours".to_owned(),
        detail: Some(detail.to_owned()),
        code: Some(api_error_codes::GENERATION_BUSY.to_owned()),
        ..ApiErrorDto::default()
    };
    with_status(409, &refusal)
}

#[tokio::test]
async fn regenerating_an_hour_without_answer_reads_the_hour_again_instead_of_failing() {
    let from = DateTime::utc(2026, 11, 8, 23, 0, 0);
    let (server, api) = FakeApi::with_timeout("1.27", Some(Duration::from_millis(100)), |_, _, _| {
        ok(&GenerationReportDto::default())
    })
    .await;
    *server.latency.lock().unwrap() = Some(("/regenerate", Duration::from_secs(2)));
    let store = ApiLogStore::new(api, "RADIO");
    match store.regenerate_hour_of(1, from, 0).await {
        Err(Error::GenerationOutcomeUnknown(message)) => assert_eq!(message, generation_outcome::HOUR_UNKNOWN),
        other => panic!("{other:?}"),
    }
    // Le refus immédiat du serveur (une génération tient la station) reste un refus écrit.
    *server.latency.lock().unwrap() = None;
    server.answer(|_, _, _| busy("Une génération est déjà en cours pour cette station : lancée par mael à 12:28:03, 30 heures sur 72."));
    let refusal = api_error(store.regenerate_hour_of(1, from, 0).await);
    assert_eq!(refusal.code(), Some(api_error_codes::GENERATION_BUSY));
    assert!(
        refusal
            .to_string()
            .starts_with("génération en cours : Une génération est déjà en cours")
    );
}

#[tokio::test]
async fn a_slow_upload_outlasts_the_ordinary_delay() {
    let (server, api) = FakeApi::with_timeout("1.27", Some(Duration::from_millis(100)), |_, p, _| {
        p.ends_with("/voicetracks").then(|| ok(&LogHourDto::default()))?
    })
    .await;
    *server.latency.lock().unwrap() = Some(("/voicetracks", Duration::from_millis(400)));
    let wav = UploadSource::Seekable(Box::new(Cursor::new(vec![0u8; 4096])));
    api.post_multipart::<LogHourDto>("/api/stations/RADIO/voicetracks", "{}", "prise.wav", wav)
        .await
        .unwrap();
    assert_eq!(MULTIPART_LIMIT, Duration::from_secs(600));
}

// ------------------------------------------------------------------ défauts du C# corrigés

/// Le C# faisait échouer une lecture et un enregistrement réussis sur le serveur quand la copie locale ne s'écrivait pas (disque plein) : la grille de cases ne s'affichait plus, et
/// l'enregistrement passait pour refusé.
#[tokio::test]
async fn a_cartwall_saved_on_the_server_does_not_fail_because_of_the_local_copy() {
    let tmp = Scratch::new();
    let layout = CartwallLayout::standard();
    let (stored, seen) = (layout.to_json(), layout.to_json());
    let (server, api) = FakeApi::modern("1.36", move |m, p, _| {
        let known = p == "/api/stations/RADIO/cartwall";
        known.then(|| {
            if m == "GET" {
                Some(Ok(HttpResponse::json(200, stored.clone())))
            } else {
                bare(204)
            }
        })?
    })
    .await;
    let cache = tmp.at("cartwall");
    let store = ApiCartwallStore::new(api, "RADIO", &cache).unwrap();
    // Un dossier à la place du fichier : la copie ne peut pas s'écrire.
    std::fs::create_dir(cache.join("cartwall-1.json")).unwrap();
    assert_eq!(store.load(1).await.unwrap().to_json(), seen);
    store.save(1, &layout).await.unwrap();
    assert_eq!(server.seen("PUT", "/cartwall").len(), 1);
}

/// Le C# faisait échouer toutes les écoutes du même titre quand la première était abandonnée (fenêtre fermée pendant le téléchargement).
#[tokio::test]
async fn an_abandoned_download_does_not_fail_the_others_waiting_for_it() {
    let tmp = Scratch::new();
    let (server, api) = FakeApi::modern("1.36", |_, p, _| {
        p.contains("/media/7")
            .then(|| Some(Ok(HttpResponse::new(200, Default::default(), vec![1, 2, 3]))))?
    })
    .await;
    *server.latency.lock().unwrap() = Some(("/media/7", Duration::from_millis(100)));
    let localizer = Arc::new(MediaLocalizer::new(api, None, tmp.at("cache")));
    let ask = || {
        let localizer = localizer.clone();
        tokio::spawn(async move { localizer.ensure(7, "/srv/titre.mp3").await })
    };
    let (first, second) = (ask(), ask());
    tokio::time::sleep(Duration::from_millis(30)).await;
    first.abort();
    let local = second.await.unwrap().unwrap();
    assert_eq!(std::fs::read(local).unwrap(), [1, 2, 3]);
    assert_eq!(server.seen("GET", "/media/7").len(), 1, "un seul téléchargement");
}
