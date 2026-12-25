//! Requêtes du client comparées à celles du C#, octet pour octet : chaque cas de `golden/requests.json` est rejoué (mêmes réponses du serveur, mêmes arguments), et ce que le serveur reçoit
//! comme ce que l'appelant obtient doivent être identiques.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::NaiveDate;
use radio_automation::PlaylistEntry;
use radio_automation::cartwall::CartwallLayout;
use radio_automation::voice_tracking::{VoiceTrackPlanResult, VoiceTrackTimeline};
use radio_client_core::aircheck_store::AircheckStore;
use radio_client_core::api::api_aircheck_store::ApiAircheckStore;
use radio_client_core::api::api_client::{ApiClient, ApiClientOptions};
use radio_client_core::api::api_media_store::ApiMediaStore;
use radio_client_core::api::api_stereo_tool_store::{ApiBroadcastOutputStore, ApiStereoToolStore};
use radio_client_core::api::api_stores::{ApiCartwallStore, ApiCueStore, ApiLogStore, ApiVoiceTrackStore};
use radio_client_core::api::api_user_admin_store::ApiUserAdminStore;
use radio_client_core::api::http_station_link::HttpStationLink;
use radio_client_core::api::server_certificate_policy::ServerCertificatePolicy;
use radio_client_core::api::station_sync_feed::SyncSource;
use radio_client_core::api::web_socket::WebSocket;
use radio_client_core::cartwall_store::CartwallStore;
use radio_client_core::client_config::{ClientConfig, SharedConfig};
use radio_client_core::cue_store::CueStore;
use radio_client_core::log_store::LogStore;
use radio_client_core::media_store::MediaStore;
use radio_client_core::station_link::StationLink;
use radio_client_core::user_admin_store::UserAdminStore;
use radio_client_core::voice_track_store::VoiceTrackStore;
use radio_client_core::{Error, Result};
use radio_contracts::json::{self, Wire};
use radio_contracts::{
    AsRunDto, CuePointsDto, DateTime, DateTimeKind, GenerationJobDto, GridAssignmentDto, ItemKind, LoginRequest, ScreenMoveTiming,
    VoiceDuckDto, VoiceOverlayDto,
};
use serde::Deserialize;
use uuid::uuid;

use super::recorder::{Received, Recorder, Reply};
use super::scratch::Scratch;

const TOKEN: &str = "entete.eyJpYXQiOjE3OTgyMDAwMDAsImV4cCI6MTc5ODI0MzIwMH0.signature";

pub fn login_json(minor: i32, token: &str) -> String {
    format!(
        r#"{{"token":"{token}","expiresUtc":"2099-01-01T00:00:00Z","user":{{"id":1,"username":"admin","displayName":"Admin","role":3,"isEnabled":true}},"stations":[],"serverContract":"1.{minor}"}}"#
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Case {
    name: String,
    /// Contrat annoncé à la connexion ; -1 : pas de connexion.
    minor: i32,
    policy: bool,
    args: Vec<String>,
    replies: Vec<Reply>,
    requests: Vec<Received>,
    result: String,
}

fn type_name(e: &Error) -> &'static str {
    match e {
        Error::Api(_) => "ApiException",
        Error::CertificateRejected(_) => "CertificateRejectedException",
        Error::Http(_) => "HttpRequestException",
        Error::Io(_) => "IOException",
        Error::FileNotFound(_) => "FileNotFoundException",
        Error::Json(_) => "JsonException",
        Error::Timeout(_) => "TaskCanceledException",
        Error::NotSupported(_) => "NotSupportedException",
        Error::InvalidOperation(_) => "InvalidOperationException",
        Error::InvalidArgument(_) => "ArgumentException",
        Error::GenerationInProgress(_) => "GenerationInProgressException",
        Error::GenerationInterrupted(_) => "GenerationInterruptedException",
        Error::GenerationOutcomeUnknown(_) => "GenerationOutcomeUnknownException",
        Error::LogEditOutcomeUnknown(_) => "LogEditOutcomeUnknownException",
        Error::LogRemovalUnknown => "LogRemovalUnknownException",
        Error::SequenceDeleteUnknown => "SequenceDeleteUnknownException",
        Error::UserAdmin { .. } => "UserAdminException",
        Error::StereoTool { .. } => "StereoToolException",
        Error::Audio(_) => "AudioException",
    }
}

fn outcome(result: Result<String>) -> String {
    match result {
        Ok(shown) => shown,
        Err(e) => format!("{} : {e}", type_name(&e)),
    }
}

/// Un objet : seul le fait d'en avoir reçu un compte ici (la lecture des messages est vérifiée dans `radio-contracts`).
fn any<T>(answer: Result<T>) -> Result<String> {
    answer.map(|_| "ok".to_owned())
}

fn maybe<T>(answer: Result<Option<T>>) -> Result<String> {
    answer.map(|v| if v.is_some() { "ok" } else { "ok null" }.to_owned())
}

fn flag(answer: Result<bool>) -> Result<String> {
    answer.map(|b| if b { "ok vrai" } else { "ok faux" }.to_owned())
}

fn done(answer: Result<()>) -> Result<String> {
    answer.map(|()| "ok fait".to_owned())
}

fn shown<T: ToString>(answer: Result<T>) -> Result<String> {
    answer.map(|v| format!("ok {}", v.to_string()))
}

fn arg<T: serde::de::DeserializeOwned>(case: &Case) -> T {
    json::from_str(&case.args[0]).unwrap()
}

fn store(api: &Arc<ApiClient>, lost: Duration) -> ApiLogStore {
    let mut store = ApiLogStore::new(api.clone(), "TEST");
    store.generation_poll_interval = Duration::ZERO;
    store.generation_lost_limit = lost;
    store.generation_start_retry_limit = lost;
    store
}

fn plan(tmp: &Scratch, duck: bool) -> VoiceTrackPlanResult {
    let cues = |text: &str| json::from_str::<CuePointsDto>(text).unwrap();
    VoiceTrackPlanResult {
        voice_track: PlaylistEntry {
            id: 1,
            kind: ItemKind::Voicetrack,
            title: "Voix é".to_owned(),
            file_path: path_text(tmp.write("prise é.wav", "RIFFson")),
            duration_ms: 4000,
            cues: cues(r#"{"cueInMs":10,"cueOutMs":3900,"segueMs":3500,"gainDb":-1.5}"#),
            duck: duck.then_some(VoiceDuckDto {
                duck_db: -9.0,
                down_ms: 300,
                up_ms: 700,
            }),
            ..PlaylistEntry::default()
        },
        previous_cues: Some(cues(
            r#"{"cueInMs":0,"cueOutMs":200000,"segueMs":195000,"fadeOutMs":2000,"gainDb":0}"#,
        )),
        timeline: VoiceTrackTimeline {
            previous_position_at_record_start_ms: Some(1),
            next_start_offset_in_recording_ms: Some(2),
            recording_duration_ms: 4000,
        },
        warnings: Vec::new(),
    }
}

fn path_text(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

async fn resume_download(a: &ApiClient, tmp: &Scratch, part: &str) -> Result<String> {
    tmp.write("suite.mp3.part", part);
    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    let progress: radio_client_core::runtime::Progress<f64> = Arc::new(move |v| seen.lock().unwrap().push(v));
    a.download_file("/api/essai", &tmp.at("suite.mp3"), Some(&progress)).await?;
    let steps: Vec<String> = steps
        .lock()
        .unwrap()
        .iter()
        .map(|v| ((v * 1000.0).round() / 1000.0).to_string())
        .collect();
    Ok(format!("ok {} {}", tmp.text("suite.mp3"), steps.join("/")))
}

async fn get<T: Wire>(a: &ApiClient) -> Result<T> {
    a.get("/api/essai").await
}

/// L'appel que le programme de référence a fait sous ce nom.
#[expect(clippy::too_many_lines)]
async fn call(case: &Case, a: &Arc<ApiClient>, tmp: &Scratch) -> Result<String> {
    let h = DateTime::utc(2026, 12, 24, 18, 0, 0);
    let h2 = DateTime::from_ticks(DateTime::utc(2026, 12, 24, 19, 30, 0).ticks() + 1_234_567, DateTimeKind::Utc);
    let unspecified = h.with_kind(DateTimeKind::Unspecified);
    let minute = Duration::from_secs(60);
    let log = store(a, minute);
    let media = ApiMediaStore::new(a.clone(), "TEST");
    let tool = ApiStereoToolStore::new(a.clone(), "TÉST 1");
    let test_tool = ApiStereoToolStore::new(a.clone(), "TEST");
    let outputs = ApiBroadcastOutputStore::new(a.clone(), "TEST");
    let airchecks = ApiAircheckStore::new(a.clone(), "TEST");
    let cues = ApiCueStore::new(a.clone());
    let users = ApiUserAdminStore::new(a.clone());
    let voices = ApiVoiceTrackStore::new(a.clone(), "TEST", "Élodie");
    let cartwall = || ApiCartwallStore::new(a.clone(), "TEST", tmp.at("cartwall")).unwrap();
    let link = HttpStationLink::new(a.clone(), "TEST");
    let day = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
    let body = LoginRequest {
        username: "a".to_owned(),
        password: "b".to_owned(),
        ..LoginRequest::default()
    };
    let remembered = |v: &str| Some(v.to_owned());
    let studio = Some("STUDIO 1");
    let name = case.name.as_str();
    let (stem, status) = name
        .rsplit_once('_')
        .filter(|(_, s)| s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or((name, ""));
    match (stem, status) {
        // ---- connexion, jeton, erreurs
        ("connexion", _) => any(a.login("Élodie", "mot \"de\" passe +&é", None, false).await),
        ("connexion_poste_reste", _) => any(a.login("admin", "x", studio, true).await),
        ("connexion_compressee", _) => any(a.login("admin", "x", None, false).await),
        ("second_facteur", _) => any(a.verify_totp("defi+/=", "123456", studio, true).await),
        ("reprise", _) => any(a.resume_session("renouv", studio, Some(" 123456 ")).await),
        ("reprise_sans_code", _) => any(a.resume_session("renouv", None, Some("  ")).await),
        ("code_session", _) => any(a.confirm_session_code(" 654321 ").await),
        ("deconnexion", _) => flag(Ok(a.logout(Some("renouv")).await)),
        ("deconnexion_sans_jeton" | "deconnexion_ancien_serveur", _) => flag(Ok(a.logout(None).await)),
        ("enrolement", _) => any(a.begin_totp_enrollment("defi").await),
        ("enrolement_confirme", _) => any(a.confirm_totp_enrollment("defi", "123456", studio, false).await),
        ("jeton_repris" | "jeton_refuse", _) => flag(a.resume("abc.def.ghi").await),
        ("renouvellement" | "renouvellement_refuse" | "renouvellement_absent", _) => any(a.refresh().await),
        ("version", _) => any(a.version().await),
        ("sante" | "sante_refusee", _) => any(a.health().await),
        (
            "stations"
            | "rejeu_apres_401"
            | "rejeu_apres"
            | "rejeu_refuse"
            | "renouvellement_impossible"
            | "redirection_get"
            | "coupure_get",
            _,
        ) => any(a.fetch_stations().await),
        ("rejeu_corps_apres" | "redirection_post" | "coupure_post", _) => done(a.post_only("/api/essai", &body).await),
        ("session_expiree", _) => {
            let first = outcome(any(a.fetch_stations().await));
            Ok(format!("ok {first} ; puis {}", outcome(any(a.fetch_stations().await))))
        }
        ("cookies", _) => {
            a.fetch_stations().await?;
            shown(a.fetch_stations().await.map(|l| l.len()))
        }
        ("coupure_delete", _) => flag(a.delete("/api/essai").await),
        ("coupure_post_vide", _) => done(a.post_only("/api/essai", &()).await),
        ("reponse_vide" | "erreur_texte" | "erreur_latin1" | "erreur_json" | "erreur_json_abime" | "erreur_sans_detail", _) => {
            shown(get::<i32>(a).await)
        }
        ("reponse_nulle", _) => maybe(get::<Option<GenerationJobDto>>(a).await),
        ("chaine", _) => shown(a.get_string("api/essai?x=é à b").await),
        ("brut", _) => done(a.put_raw("/api/essai", "{\"é\":1}", "application/json").await),

        // ---- comptes, piges, cues, cartwall, traitement
        ("cues" | "cues_absents", _) => maybe(cues.get(12).await),
        ("cues_enregistres", _) => any(cues.save(12, &arg(case)).await),
        ("cartwall", _) => any(cartwall().load(1).await),
        ("cartwall_enregistre", _) => {
            // Les identifiants de page sont tirés au sort : ceux de l'enregistrement sont repris.
            let layout = CartwallLayout::from_json(&case.requests[0].body).unwrap();
            done(cartwall().save(1, &layout).await)
        }
        ("comptes" | "compte_erreur", _) => any(users.list().await),
        ("compte_enregistre", _) => any(users.upsert(&arg(case)).await),
        ("compte_supprime", _) => flag(users.delete("élodie b/c?d#e'(x)*!").await),
        ("traitement_erreur" | "traitement_absent" | "traitement_non_tenue", _) => any(test_tool.status().await),
        ("traitement_illisible", _) => match test_tool.status().await {
            // Le texte exact d'une erreur JSON vient de la bibliothèque : seul le début compte.
            Err(Error::StereoTool { message, status }) => Err(Error::StereoTool {
                message: message.split_inclusive(" : ").next().unwrap().to_owned(),
                status,
            }),
            answer => any(answer),
        },
        ("piges", _) => any(airchecks.list(day, NaiveDate::from_ymd_opt(2026, 12, 8).unwrap()).await),
        ("pige_telechargee", _) => done(airchecks.download(day, 7, &tmp.at("pige.mp3"), None).await),
        ("pige_ecoutee", _) => done(airchecks.fetch_for_listening(day, 17, &tmp.at("ecoute.mp3"), None).await),
        ("pige_reglages", _) => any(airchecks.settings().await),
        ("pige_reglages_enregistres", _) => any(airchecks.save_settings(30, None).await),
        ("pige_qualite", _) => any(airchecks.save_settings(30, Some(192)).await),
        ("traitement_bypass", _) => any(tool.set_bypass(true).await),
        ("traitement_preset", _) => any(tool.upload_sts(&tmp.write("Préréglage n°1.sts", "contenu"), None).await),
        ("traitement_preset_lu", _) => done(tool.download_active_sts(&tmp.at("actif.sts")).await),
        ("traitement_licence", _) => any(tool.set_licence("cle-factice").await),
        ("traitement_licence_effacee", _) => any(tool.clear_licence().await),
        ("traitement_interface", _) => shown(tool.open_ui().await),
        ("sorties", _) => any(outputs.list().await),
        ("sortie_enregistree", _) => any(outputs.save(&arg(case)).await),
        ("sortie_supprimee", _) => flag(outputs.delete(3).await),
        ("sortie_essayee", _) => any(outputs.test(&arg(case)).await),

        // ---- médiathèque
        ("media_arbre", _) => any(media.tree().await),
        ("media_page" | "media_page_vide" | "media_page_complete" | "media_page_genre_inconnu", _) => any(media.page(&arg(case)).await),
        ("media_fiche" | "media_fiche_absente", _) => maybe(media.detail(5).await),
        ("media_historique", _) => maybe(media.history(5, 50).await),
        ("media_historique_absent", _) => maybe(media.history(5, 10).await),
        ("media_modifie", _) => any(media.update(5, &arg(case)).await),
        ("media_categories", _) => any(media.categories().await),
        ("media_envoi_absent", _) => any(media.upload(&tmp.at("rien.wav"), &arg(case), None).await),
        ("media_envoi_vide", _) => any(media.upload(&tmp.write("vide.wav", ""), &arg(case), None).await),
        ("media_envoi" | "media_envoi_complet" | "media_envoi_rejoue", _) => {
            any(media.upload(&tmp.write("jingle été.wav", "contenu!"), &arg(case), None).await)
        }
        ("media_supprime" | "media_supprime_ancien", _) => any(media.delete(&arg(case)).await),
        ("media_hors_diffusion", _) => flag(media.disable(5).await),
        ("media_remis", _) => flag(media.restore(5).await),
        ("media_range" | "media_range_ancien" | "media_range_refuse", _) => any(media.move_media(&arg(case)).await),
        ("media_annule", _) => any(media.undo_move(&arg(case)).await),
        ("dossier_cree", _) => any(media.create_folder("Été", None).await),
        ("dossier_cree_dans", _) => any(media.create_folder("Été", Some(4)).await),
        ("dossier_deplace", _) => any(media.move_folder(4, None, true).await),
        ("dossier_deplace_ancien", _) => any(media.move_folder(4, Some(1), false).await),
        ("dossier_supprime", _) => flag(media.delete_folder(4).await),
        ("categorie_creee" | "categorie_creee_ancien", _) => any(media.create_category(&arg(case)).await),
        ("categorie_supprimee" | "categorie_supprimee_ancien", _) => any(media.delete_category(3).await),
        ("categorie_secondaire" | "categorie_secondaire_ancien", _) => any(media.set_secondary_category(&arg(case)).await),

        // ---- log
        ("log_heures", _) => any(log.get_hours(1, h, h2).await),
        ("log_heures_liste", _) => any(log.get_hours_of(1, unspecified, h2, 3).await),
        ("log_remplace", _) => any(log.replace_entry(1, 9).await),
        ("log_retire", _) => any(log.remove_entry(1, 9).await),
        ("log_deplace", _) => any(log.move_entry(1, 9, 4).await),
        ("log_apercu_generation", _) => any(log.preview_generation(1, h, h2, 2).await),
        ("log_heure_regeneree", _) => any(log.regenerate_hour_of(1, h, 2).await),
        ("heure_regeneree" | "heure_regeneree_503_ecrit" | "heure_regeneree_coupee", _) => any(log.regenerate_hour(1, h).await),
        ("log_suite_apercu", _) => any(log.regenerate_loaded_hour(1, unspecified, false, None).await),
        ("suite_apercu", _) => any(log.regenerate_loaded_hour(1, h, false, None).await),
        ("log_suite_confirmee", _) => any(log.regenerate_loaded_hour(1, h, true, Some("jeton")).await),
        ("log_suite_ancien" | "suite_confirmee", _) => any(log.regenerate_loaded_hour(1, h, true, None).await),
        ("log_recharge", "") => any(log.reload_loaded_hour(1, h, true, Some("jeton")).await),
        ("log_recharge" | "log_recharge_ancien" | "recharge" | "recharge_coupee", _) => any(log.reload_loaded_hour(1, h, true, None).await),
        ("log_heure_libre" | "log_heure_libre_ancien", _) => any(log.set_hour_free(1, h, true).await),
        ("log_ecran_retire" | "ecran_retire", _) => any(log.remove_screen_from_hour(1, h, 3).await),
        ("log_ligne_ecran_retiree", _) => any(log.remove_screen_line_from_hour(1, h, 3, 9).await),
        ("ligne_retiree", _) => any(log.remove_screen_line_from_hour(1, h, 3, 4).await),
        ("log_ecran_deplace", _) => any(log.move_screen_in_hour(1, h, 3, 5, Some(12), ScreenMoveTiming::Ask).await),
        ("log_ecran_deplace_ancien", _) => any(log.move_screen_in_hour(1, h, 3, 5, None, ScreenMoveTiming::Ask).await),
        ("ecran_deplace", _) => any(log.move_screen_in_hour(1, h, 3, 4, None, ScreenMoveTiming::Ask).await),
        ("log_ecran_apercu", _) => any(log.preview_screen_move(1, h, 3, 5).await),
        ("log_retrait_groupe", "") => any(log.remove_entries(1, &[4, 5]).await),
        ("log_retrait_groupe" | "log_retrait_groupe_ancien", _) => any(log.remove_entries(1, &[4]).await),
        ("retrait" | "retrait_coupe", _) => any(log.remove_entries(1, &[1]).await),
        ("log_insere", _) => any(log.insert_entry(1, h, 2, 55).await),
        ("log_insere_fin", _) => any(log.insert_entry_in(1, h, i32::MAX, 55, 3).await),
        ("log_listes", _) => any(log.get_lists(1).await),
        ("log_liste_enregistree", _) => any(log.save_list(&arg(case)).await),
        ("log_liste_supprimee", _) => flag(log.delete_list(1, 3).await),
        ("horloges", _) => any(log.get_clocks(1).await),
        ("horloge_enregistree", _) => any(log.save_clock(&arg(case)).await),
        ("horloge_supprimee", _) => flag(log.delete_clock(1, 2).await),
        ("grille", _) => any(log.get_grid(1, 2).await),
        ("grille_ecrite", _) => done(log.set_grid(1, &arg::<Vec<GridAssignmentDto>>(case)).await),
        ("grille_copiee", _) => done(log.copy_day(1, 1, 2, 3).await),
        ("exceptions", _) => any(log.get_exceptions(1, 0).await),
        ("exception_ajoutee", _) => any(log.add_exception(1, &arg(case)).await),
        ("exception_retiree", _) => flag(log.remove_exception(1, 6).await),
        ("sequences", _) => any(log.get_templates(1).await),
        ("sequence_enregistree", _) => any(log.save_template(&arg(case)).await),
        ("sequence_supprimee" | "sequence_supprimee_ancien" | "sequence", _) => any(log.delete_template(1, 6).await),
        ("log_categories", _) => any(log.get_categories(1).await),
        ("regles", _) => any(log.get_rules(1).await),
        ("regles_enregistrees", _) => done(log.save_rules(1, &arg(case)).await),
        ("regles_categories", _) => any(log.get_category_rules(1).await),
        ("regle_categorie", _) => done(log.save_category_rule(&arg(case)).await),
        ("campagnes", _) => any(log.get_campaigns(1, false).await),
        ("campagnes_toutes", _) => any(log.get_campaigns(1, true).await),
        ("campagne_enregistree", _) => any(log.save_campaign(&arg(case)).await),
        ("campagne_supprimee", _) => flag(log.delete_campaign(1, 8).await),
        ("campagne_bilan", _) => any(log.campaign_report(1, 8, h, h2).await),
        ("log_export", _) => shown(log.export_hour(1, h, "m3u", 2).await),
        ("log_import_m3u", _) => any(log.import_hour(1, h, "#EXTM3U\né.wav", 2).await),
        ("log_import_xml", _) => any(log.import_hour(1, h, "  <log/>", 0).await),
        ("voix_posee", _) => any(log.set_overlay(1, 9, Some(&arg(case))).await),
        ("voix_retiree", _) => any(log.set_overlay(1, 9, None).await),
        ("voix_a_preparer", _) => any(log
            .get_voice_track_schedule(1, NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(), 7)
            .await),
        ("emplacement_rempli", _) => any(log.fill_voice_slot(1, 9, &arg(case)).await),
        ("emplacement_vide", _) => any(log.clear_voice_slot(1, 9).await),
        ("generation_courante" | "generation_courante_aucune" | "generation_courante_ancien", _) => maybe(log.current_generation(1).await),
        ("generation_simple", _) => any(log.generate(1, h, h2, true).await),
        ("generation_jamais_partie", _) => any(store(a, Duration::ZERO).run_generation(1, &arg(case), None).await),
        (generation, _) if generation.starts_with("generation_") => any(log.run_generation(1, &arg(case), None).await),

        // ---- voix, fichiers
        ("voix_deposee", _) => {
            let mut plan = plan(tmp, true);
            let id = voices.commit(1, 9, &mut plan).await?;
            Ok(format!("ok {id} {}", plan.voice_track.file_path))
        }
        ("voix_apres", _) => any(voices.commit_to_log(1, &mut plan(tmp, false), Some(5), Some(6)).await),
        ("voix_avant", _) => any(voices.commit_to_log(1, &mut plan(tmp, true), None, Some(6)).await),
        ("voix_emplacement", _) => any(voices.commit_to_slot(1, &mut plan(tmp, false), 8).await),
        ("voix_deposee_rejouee", _) => shown(voices.commit(1, 9, &mut plan(tmp, false)).await),
        ("voix_posee_deposee", _) => {
            let overlay = VoiceOverlayDto {
                file_path: path_text(tmp.write("posee.wav", "RIFF")),
                ..arg(case)
            };
            let kept = voices.commit_overlay(1, &overlay).await?;
            Ok(format!("ok {}", json::to_string(&kept)?))
        }
        (voice, _) if voice.starts_with("voix_nom_") => {
            let overlay = VoiceOverlayDto {
                file_path: path_text(tmp.write(&case.args[1], "RIFF")),
                ..arg(case)
            };
            any(voices.commit_overlay(1, &overlay).await)
        }
        ("media_fichier", _) => {
            a.download_media(12, &tmp.at("media.wav")).await?;
            Ok(format!("ok {}", tmp.text("media.wav")))
        }
        ("telechargement_vide", _) => resume_download(a, tmp, "").await,
        (download, _) if download.starts_with("telechargement_") => resume_download(a, tmp, "debut-").await,
        ("octets", _) => shown(
            a.get_bytes("/api/essai")
                .await
                .map(|(bytes, kind)| format!("{} {}", bytes.len(), kind.unwrap_or_default())),
        ),

        // ---- liaison de station
        ("etat", _) => any(link.get_state().await),
        ("etat_code_exotique", _) => any(HttpStationLink::new(a.clone(), "Radio é/1?#%20 {x}").get_state().await),
        ("battement", _) => any(link.heartbeat(&arg(case)).await),
        ("antenne_demandee", _) => any(link.request_control("poste-1", "Studio é", true).await),
        ("antenne_rendue", _) => flag(link.release_control("poste-1", uuid!("11111111-2222-3333-4444-555555555555")).await),
        ("diffusion_poussee", _) => shown(link.push_as_run(&arg::<Vec<AsRunDto>>(case)).await),
        ("commande", _) => any(link.command(&arg(case)).await),
        ("incident", _) => done(link.report_incident(&arg(case)).await),
        ("sante_station", _) => any(link.health().await),
        ("encodeurs", _) => any(link.encoder_status().await),
        ("traitement_station", _) => any(link.stereo_tool_status().await),
        ("synchronisation", _) => any(link.get_sync().await),
        ("antenne_absente", _) => {
            let refusal = link.get_state().await.unwrap_err();
            let refusal = refusal.api().unwrap();
            assert!(refusal.is_station_not_hosted());
            Ok(format!("ok True {}", refusal.not_hosted_reason().unwrap()))
        }
        ("socket", _) => {
            let refusal = WebSocket::connect(&a.web_socket_url("TEST")?, None).await.unwrap_err();
            Ok(format!("ok refus {}", refusal.status.unwrap()))
        }
        _ => panic!("cas sans équivalent : {name} {:?}", remembered(status)),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_request_is_the_one_the_reference_client_sends() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("../golden/requests.json")).unwrap();
    assert!(cases.len() > 280, "{} cas", cases.len());
    let server = Recorder::start();
    let mut failures = Vec::new();
    for case in &cases {
        // Noms de fichier que Windows interdit : ces cas n'y existent pas.
        if cfg!(windows) && case.name.starts_with("voix_nom_") && case.args[1].contains(['"', '*', '<', '>', '?', ':', '|', '\\', '\t']) {
            continue;
        }
        let tmp = Scratch::new();
        let certificates = case
            .policy
            .then(|| Arc::new(ServerCertificatePolicy::new(&SharedConfig::new(ClientConfig::new()))));
        let options = ApiClientOptions {
            timeout: Some(Duration::from_secs(5)),
            certificates,
            ..ApiClientOptions::default()
        };
        let api = ApiClient::with(server.url(), options);
        if case.minor >= 0 {
            server.script([Reply::new(200, &login_json(case.minor, TOKEN))]);
            api.login("admin", "motdepasse", None, false).await.unwrap();
        }
        server.script(case.replies.iter().cloned());
        let result = outcome(call(case, &api, &tmp).await);
        let result = result
            .replace(&format!("127.0.0.1:{}", server.port()), "HOTE")
            .replace(&*tmp.dir().to_string_lossy(), "DOSSIER")
            .replace("DOSSIER\\", "DOSSIER/");
        if result != case.result {
            failures.push(format!("{} : résultat\n  C#   {}\n  Rust {result}", case.name, case.result));
        }
        let mut sent: Vec<Received> = server.received().iter().map(Received::normalized).collect();
        if case.name == "generation_jamais_partie" {
            sent.dedup(); // le nombre de nouveaux essais dépend de l'horloge, pour le C# aussi
        }
        let expected: Vec<Received> = case.requests.iter().map(Received::normalized).collect();
        if sent != expected {
            failures.push(format!("{} : requêtes\n  C#   {expected:?}\n  Rust {sent:?}", case.name));
        }
    }
    assert!(failures.is_empty(), "{} écarts\n{}", failures.len(), failures.join("\n"));
}
