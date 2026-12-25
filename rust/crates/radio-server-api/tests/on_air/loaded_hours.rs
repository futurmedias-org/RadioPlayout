//! Heures deja chargees dans la playlist : « Régénérer la suite » (contrat 1.26) et « Recharger l'heure » (contrat 1.34).

use std::sync::Arc;

use chrono::TimeDelta;
use radio_automation::PlaylistEntry;
use radio_contracts::{
    DateTime, LoadedHourRegenerationDto, LoadedHourReloadDto, LogHourDto, PermissionRuleDto, UserRole, UserUpsertRequest,
    loaded_hour_regeneration, loaded_hour_reload, perm,
};
use radio_server_api::security::UserService;
use radio_server_core::scheduling::SchedulingService;
use radio_server_core::scheduling::log_loader::LoaderPlaylist;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;
use radio_server_data::{LogEntryRow, params};
use serde_json::json;

use super::common::account;
use super::station_link::{release_control, take_control};
use super::{S, World, assert_audited};
use crate::common::Http;

/// Une heure a venir, jamais a quelques secondes de son top.
pub fn hour() -> DateTime {
    let hour = 3600;
    let seconds = DateTime::utc_now().naive().and_utc().timestamp();
    chrono::DateTime::from_timestamp(seconds - seconds % hour + 2 * hour, 0)
        .unwrap()
        .into()
}

pub fn route(hour: DateTime, action: &str) -> String {
    format!("{S}/log/hours/{}/{action}", hour.naive().format("%Y-%m-%dT%H:%M:%S.0000000Z"))
}

/// L'heure generee puis chargee dans la playlist, par le chargeur de la station. Rend les numeros de ses lignes.
async fn load(world: &World, hour: DateTime) -> Vec<i64> {
    let service = SchedulingService::new(world.bench.database.db.clone());
    let station = world.bench.station_id;
    service.create_default_programming(station, "STD").await.unwrap();
    let options = GenerationOptions {
        seed: Some(1),
        ..Default::default()
    };
    service.generate(station, hour, hour + TimeDelta::hours(1), &options).await.unwrap();
    let store = Arc::clone(world.bench.host.service().store()) as Arc<dyn LoaderPlaylist>;
    let loaded = world
        .loader
        .load_due_hours(station, &store, hour - TimeDelta::minutes(5), TimeDelta::minutes(10))
        .await;
    assert!(loaded.unwrap() > 0);
    lines(world, hour)
}

fn lines(world: &World, hour: DateTime) -> Vec<i64> {
    let of_hour = |e: &PlaylistEntry| e.log_hour_utc == Some(hour);
    world.playlist().snapshot().iter().filter(|e| of_hour(e)).map(|e| e.id).collect()
}

pub async fn planned(world: &World, hour: DateTime) -> LogHourDto {
    let service = SchedulingService::new(world.bench.database.db.clone());
    service
        .hour(world.bench.station_id, hour, 0)
        .await
        .unwrap()
        .expect("heure planifiee")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regenerating_a_loaded_hour_needs_both_rights_is_audited_and_refused_while_a_studio_holds_the_air() {
    let world = World::with_log().await;
    let hour = hour();
    let route = route(hour, "regenerate-loaded");
    let ask = async |http: &Http, confirmed: bool, token: Option<&str>| {
        http.post(&route, json!({ "confirmed": confirmed, "previewToken": token })).await
    };

    let julie = world.login("julie").await;
    ask(&julie, true, None).await.refusal(403);
    // Generer sans charger les heures : la suite entre dans la playlist d'antenne, il faut les deux droits.
    let rule = |pattern: &str| PermissionRuleDto {
        pattern: pattern.into(),
        station: Some("RADIO".into()),
        ..Default::default()
    };
    let only_generates = UserUpsertRequest {
        rules: Some(vec![rule(perm::PROGRAMMATION_VOIR), rule(perm::PROGRAMMATION_GENERER)]),
        ..account("gen", Some("motdepasse7"), UserRole::Observer, &["RADIO"])
    };
    let users = UserService::new(&world.bench.database.db);
    users.upsert(&only_generates, None).await.unwrap();
    let generator = world.bench.login_as("gen", "motdepasse7").await;
    let refused = ask(&generator, false, None).await.refusal(403);
    assert_eq!(refused.permission.as_deref(), Some(perm::ANTENNE_HEURES));

    let prog = world.login("prog").await;
    let ask = async |confirmed, token: Option<&str>| ask(&prog, confirmed, token).await.dto::<LoadedHourRegenerationDto>();
    assert!(ask(false, None).await.refusal.unwrap().contains("pas encore générée"));
    let before = load(&world, hour).await;

    let preview = ask(false, None).await;
    assert_eq!((preview.refusal, preview.applied, preview.until_utc), (None, false, None));
    let replaced: Vec<i64> = preview.replaced.iter().map(|l| l.playlist_entry_id.unwrap()).collect();
    assert_eq!(replaced, before, "rien n'est encore passe de cette heure : elle se tire en entier");
    assert!(preview.confirm_question.unwrap().starts_with("Régénérer la suite de l'heure"));
    let token = preview.preview_token.filter(|t| !t.is_empty()).expect("jeton d'apercu");
    assert_eq!(lines(&world, hour), before, "l'apercu ne touche a rien");

    // Un studio tient l'antenne : sa playlist est sur son poste, le serveur refuse et le dit.
    let held = take_control(&julie).await;
    let refused = ask(true, Some(&token)).await;
    let reason = refused.refusal.unwrap();
    assert!(!refused.applied && reason.contains("Studio 1") && reason.contains("Rendez l'antenne au serveur"));
    release_control(&julie, &held).await;
    assert_eq!(lines(&world, hour), before);

    let stale = ask(true, Some("apercu-perime")).await;
    assert!(!stale.applied);
    assert_eq!(stale.refusal.as_deref(), Some(loaded_hour_regeneration::PREVIEW_CHANGED));

    let applied = ask(true, Some(&token)).await;
    assert!(applied.applied, "{:?}", applied.refusal);
    let added: Vec<i64> = applied.added.iter().map(|l| l.playlist_entry_id.unwrap()).collect();
    assert!(!added.is_empty());
    assert_eq!(lines(&world, hour), added);
    assert_eq!(planned(&world, hour).await.edited_by.as_deref(), Some("prog"));

    let audit = world.audit("log.regenerate-loaded").await;
    assert_eq!(
        audit.len(),
        3,
        "l'apercu n'ecrit rien au journal ; les deux refus et la regeneration y sont"
    );
    assert_audited(&audit, "prog", false, |d| d.contains("Studio 1"));
    assert_audited(&audit, "prog", false, |d| d.contains("aperçu"));
    assert_audited(&audit, "prog", true, |_| true);
    world.stop().await;
}

/// Les routes du log modifient une heure chargee sans toucher a la playlist ; seul le rechargement les rapproche.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_log_of_a_loaded_hour_is_editable_and_reloading_it_needs_the_hours_right_and_is_audited() {
    let world = World::with_log().await;
    let hour = hour();
    let route = route(hour, "reload");
    let before = load(&world, hour).await;
    let row = planned(&world, hour).await.entries.swap_remove(3);
    let mut db = world.bench.database.db.context();
    let gone = db.query::<LogEntryRow>().filter("`Id` = ?", params![row.id]).first().await;
    let gone = gone.unwrap().unwrap().playlist_entry_id.expect("ligne chargee");

    let prog = world.login("prog").await;
    let edited: LogHourDto = prog.delete(&format!("{S}/log/entries/{}", row.id)).await.dto();
    assert_eq!(edited.state, 1);
    assert!(loaded_hour_reload::changed_since_load(&edited));
    assert_eq!(lines(&world, hour), before, "la playlist ne bouge pas sans « Recharger »");

    let visitor = world.login("visiteur").await;
    visitor.post(&route, json!({})).await.refusal(403);
    let preview: LoadedHourReloadDto = prog.post(&route, json!({})).await.dto();
    assert_eq!((preview.refusal, preview.removed.len()), (None, 1));
    assert!(preview.confirm_question.unwrap().starts_with("Recharger l'heure"));
    let confirm = json!({ "confirmed": true, "previewToken": preview.preview_token });

    let julie = world.login("julie").await;
    let held = take_control(&julie).await;
    let refused: LoadedHourReloadDto = prog.post(&route, confirm.clone()).await.dto();
    assert!(!refused.applied && refused.refusal.unwrap().contains("Studio 1"));
    release_control(&julie, &held).await;

    let applied: LoadedHourReloadDto = prog.post(&route, confirm).await.dto();
    assert!(applied.applied, "{:?}", applied.refusal);
    let left: Vec<i64> = before.iter().copied().filter(|id| *id != gone).collect();
    assert_eq!(lines(&world, hour), left, "seule la ligne retiree du log sort");
    assert!(!loaded_hour_reload::changed_since_load(&planned(&world, hour).await));

    let audit = world.audit("log.reload").await;
    assert_eq!(
        audit.len(),
        2,
        "l'apercu n'ecrit rien au journal ; le refus et le rechargement y sont"
    );
    assert_audited(&audit, "prog", false, |d| d.contains("Studio 1"));
    let (title, line) = (format!("« {} »", row.title), format!("ligne n° {gone}"));
    assert_audited(&audit, "prog", true, |d| {
        d.contains("1 sorti(s)") && d.contains(&title) && d.contains(&line)
    });
    world.stop().await;
}
