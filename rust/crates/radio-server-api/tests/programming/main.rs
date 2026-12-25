//! Programmation par l'API, sans station a l'antenne (mode « donnees seules ») : portage des tests `Api/*` et `Scheduling/GenerationJobsTests.cs`,
//! `VoiceTracking/VoiceSlotApiTests.cs`. Les regles elles-memes sont prouvees avec `radio-server-core`.

#[path = "../common/mod.rs"]
mod common;
#[path = "../../../radio-server-core/tests/scheduling/library_station.rs"]
mod library_station;
#[path = "../../../radio-server-core/tests/scheduling/station.rs"]
mod station;
#[path = "../../../radio-server-core/tests/scheduling/support.rs"]
#[allow(dead_code)]
mod support;

mod bulk_removal;
mod category_rules;
mod clock_condition;
mod free_hour;
mod generation_jobs;
mod generation_jobs_api;
mod media_move;
mod screens_in_hour;
mod sequence_delete;
mod sync_versions;
mod voice_slots;

use std::time::{Duration, Instant};

use chrono::TimeDelta;
use common::Http;
use radio_contracts::{DateTime, LogListDto, PermissionRuleDto, UserRole, UserUpsertRequest, perm};
use radio_server_api::ApiServer;
use radio_server_api::security::UserService;
use radio_server_core::grid_time::floor_hour;
use radio_server_data::{LogHourRow, RadioDb, params};
use serde_json::Value;

const S: &str = "/api/stations/RADIO";
const MAIN: i32 = LogListDto::MAIN_ID;

/// L'API seule, avec les comptes des tests : le mot de passe est « motdepasse- » suivi du nom.
struct Desk {
    api: ApiServer,
}

fn password(name: &str) -> String {
    format!("motdepasse-{name}")
}

fn rules(codes: &[&str]) -> Option<Vec<PermissionRuleDto>> {
    let rule = |code: &&str| PermissionRuleDto {
        pattern: (*code).into(),
        station: Some("RADIO".into()),
        deny: false,
    };
    Some(codes.iter().map(rule).collect())
}

impl Desk {
    /// prog et mael programmeurs, julie animatrice et visiteur observateur ; droits par compte (ADR-0059) : « grille » la grille sans les horloges, « horloger »
    /// les horloges seules.
    async fn start(db: &RadioDb) -> Self {
        let users = UserService::new(db);
        let account = |name: &str, role| common::account(name, Some(&password(name)), role, &["RADIO"]);
        let with = |name: &str, codes: &[&str]| UserUpsertRequest {
            rules: rules(codes),
            ..account(name, UserRole::Observer)
        };
        for request in [
            account("prog", UserRole::Programmer),
            account("mael", UserRole::Programmer),
            account("julie", UserRole::Host),
            account("visiteur", UserRole::Observer),
            with(
                "grille",
                &[perm::PROGRAMMATION_VOIR, perm::PROGRAMMATION_GRILLE, perm::PROGRAMMATION_GENERER],
            ),
            with("horloger", &[perm::PROGRAMMATION_VOIR, perm::PROGRAMMATION_HORLOGES]),
        ] {
            users.upsert(&request, None).await.unwrap();
        }
        let mut context = common::context(db);
        context.voice_track_root = common::TempDir::new().join("vt");
        let api = ApiServer::start(common::options(), context).await.unwrap();
        Desk { api }
    }

    async fn login(&self, name: &str) -> Http {
        let http = Http::new(&self.api);
        let answer = http.login(name, &password(name)).await;
        http.bearer(&answer.read("token"))
    }

    async fn stop(self) {
        self.api.stop().await;
    }
}

fn body(dto: &impl serde::Serialize) -> Value {
    serde_json::to_value(dto).unwrap()
}

/// L'heure en cours, plus `n` heures : a venir, quelle que soit l'heure a laquelle le test tourne.
fn ahead(n: i64) -> DateTime {
    floor_hour(DateTime::utc_now()) + TimeDelta::hours(n)
}

/// Dans une adresse.
fn at(hour: DateTime) -> String {
    hour.naive().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// Dans l'audit (« :u » du .NET).
fn plain(hour: DateTime) -> String {
    hour.naive().format("%Y-%m-%d %H:%M:%SZ").to_string()
}

/// Etat d'une heure de la liste principale, pose comme l'aurait fait le chargeur.
async fn set_state(db: &RadioDb, station_id: i32, hour: DateTime, state: i32) {
    let mut ctx = db.context();
    let row = ctx.query::<LogHourRow>().filter(
        "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?",
        params![station_id, hour],
    );
    assert_eq!(row.update("`State` = ?", params![state]).await.unwrap(), 1);
}

async fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(60);
    while !condition() {
        assert!(Instant::now() < limit, "delai depasse : {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
