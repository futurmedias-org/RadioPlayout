//! Stations : etat d'hebergement de chacune avec la raison, adresse du flux, encodeurs et derniers incidents ; creation, nom, fuseau, activation, nouvel essai,
//! suppression avec le code tape en confirmation. Memes regles que `radio-server station add` et que l'API ([`StationAdminService`]). En mode plusieurs stations
//! (ADR-0049), une station creee ou activee demarre a chaud, desactivee elle s'arrete proprement ; en mode une station, ce serveur ne tient que la sienne.

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{DateTime, StationHostingDto, perm, station_hosting_states as states, text};
use radio_server_core::administration::{SUGGESTED_TIME_ZONES, StationAdminService, StationInfo};

use super::index::{incident, output_error};
use super::{core_refusal, refusal};
use crate::admin::frame::{Frame, Head, audit, done, fail, note, refused, show};
use crate::admin::page_access::{Handler, Page, PageDecision, refuse};
use crate::admin::ui;
use crate::admin_operations;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Reply, empty};

pub(super) static PAGE: Page = Page::new(
    "/admin/stations",
    PageDecision::Need(&[perm::STATIONS_VOIR]),
    &[
        Handler::GET,
        Handler::post("create").need(&[perm::STATIONS_CREER]),
        Handler::post("update").need(&[perm::STATIONS_MODIFIER]),
        Handler::post("toggle").need(&[perm::STATIONS_ACTIVER]),
        Handler::post("retry").need(&[perm::STATIONS_ACTIVER]),
        Handler::post("delete").need(&[perm::STATIONS_SUPPRIMER]),
    ],
);

/// Juste apres l'action, le gestionnaire n'a pas encore vu le changement : la page attend un peu avant de conclure que rien ne bouge.
const FOLLOW_GRACE_SECONDS: i64 = 10;

#[derive(Template)]
#[template(path = "admin/stations.html")]
struct View {
    p: Frame,
    stations: Vec<(StationInfo, StationHostingDto)>,
    mode: String,
    max_stations: i32,
    hosted_here: usize,
    multi_station: bool,
    /// Ce compte voit l'hebergement de toutes les stations : le total et la limite du serveur le concernent.
    sees_whole_server: bool,
    /// Creer une station demande son propre droit, sans station : elle n'existe pas encore.
    can_create: bool,
    /// Le suivi (`?suivi=...`) ne montre aucun formulaire : lui seul se recharge, et la page complete revient d'elle-meme quand plus rien ne bouge.
    following: bool,
    transitioning: bool,
    /// Refus de la creation : ecrit a cote du formulaire, tout en bas de la page, pas en haut ou personne ne le voit.
    create_error: Option<String>,
    code: String,
    name: String,
    time_zone: String,
}

impl View {
    fn count(&self, state: &str) -> usize {
        self.stations.iter().filter(|(_, h)| h.state == state).count()
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    match ctx.handler {
        "create" => create(ctx).await,
        "update" => update(ctx).await,
        "toggle" => toggle(ctx).await,
        "retry" => retry(ctx).await,
        "delete" => delete(ctx).await,
        _ => render(&ctx, None).await,
    }
}

fn multi_station(ctx: &Ctx) -> bool {
    ctx.context.hosting.mode() != "single"
}

fn now_seconds() -> i64 {
    DateTime::utc_now().to_utc().timestamp()
}

fn follow() -> String {
    format!("{}?suivi={}", PAGE.template, now_seconds())
}

async fn render(ctx: &Ctx, create_error: Option<String>) -> Reply {
    let mut stations = StationAdminService::new(&ctx.context.db).list().await?;
    stations.retain(|s| ctx.rights.can(perm::STATIONS_VOIR, Some(&s.code)));
    let overview = admin_operations::hosting(ctx, stations.clone()).await?;
    let transitioning = overview
        .stations
        .iter()
        .any(|h| h.state == states::STARTING || h.state == states::STOPPING);
    let input = ctx.input();
    let since = input.long("suivi");
    let following = since.is_some_and(|since| transitioning || now_seconds().saturating_sub(since) < FOLLOW_GRACE_SECONDS);
    let sees_whole_server = ctx.rights.can_everywhere(perm::STATIONS_VOIR);
    let head = Head {
        refresh: following.then_some(3),
        ..Head::new("Stations", "stations")
    };
    let text = |name| input.string(name).unwrap_or_default();
    let view = View {
        p: Frame::new(ctx, head).await?,
        // Le nombre de stations a l'antenne : celles de ce compte quand il est limite, jamais le total du serveur.
        hosted_here: if sees_whole_server {
            ctx.context.hosting.runtimes().len()
        } else {
            overview.stations.iter().filter(|h| h.hosted).count()
        },
        stations: stations.into_iter().zip(overview.stations).collect(),
        mode: overview.mode,
        max_stations: overview.max_stations,
        multi_station: multi_station(ctx),
        sees_whole_server,
        can_create: ctx.rights.can(perm::STATIONS_CREER, None),
        following,
        transitioning,
        create_error,
        code: text("Code"),
        name: text("Name"),
        time_zone: input.string("TimeZone").unwrap_or_else(StationAdminService::default_time_zone),
    };
    show(StatusCode::OK, &view)
}

async fn create(ctx: Ctx) -> Reply {
    let input = ctx.input();
    let code = input.text("Code").unwrap_or_default();
    let service = StationAdminService::new(&ctx.context.db);
    match service.create(code, input.text("Name"), input.text("TimeZone"), false).await {
        Ok((st, _)) => {
            let details = format!("{} « {} » ({})", st.code, st.name, st.time_zone);
            audit(&ctx, "station.create", Some(st.id), &details).await;
            ctx.context.hosting.refresh();
            if multi_station(&ctx) {
                let message = format!("Station {} créée : elle démarre sur ce serveur dans quelques secondes.", st.code);
                return done(&ctx, message, &follow()).await;
            }
            let message = format!(
                "Station {code} créée. Pour la mettre à l'antenne, lancez un serveur qui la tient (radio-server run {code}, ou RADIO_STATION / station.code du \
                 chart), ou passez ce serveur en mode plusieurs stations (run --all, station.mode: all).",
                code = st.code
            );
            done(&ctx, message, PAGE.template).await
        }
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(&ctx, "station.create", None, &format!("{code} : {refusal}")).await;
            render(&ctx, Some(refusal)).await
        }
    }
}

/// La station du formulaire, parmi celles que ce compte voit, s'il y a ce droit.
async fn station_for(ctx: &Ctx, permission: &'static str) -> Result<StationInfo, Failure> {
    let asked = ctx.input().text("Code").unwrap_or_default();
    let stations = StationAdminService::new(&ctx.context.db).list().await?;
    let found = stations.into_iter().find(|s| text::eq_ignore_case(&s.code, asked));
    found
        .filter(|s| ctx.rights.can(permission, Some(&s.code)))
        .ok_or_else(|| refuse(&[permission]).into())
}

async fn update(ctx: Ctx) -> Reply {
    let before = station_for(&ctx, perm::STATIONS_MODIFIER).await?;
    let input = ctx.input();
    let enabled = input.flag("Enabled");
    // Le formulaire de la fiche porte aussi l'activation : la changer demande son propre droit.
    if enabled != before.is_enabled && !ctx.rights.can(perm::STATIONS_ACTIVER, Some(&before.code)) {
        return Ok(refuse(&[perm::STATIONS_ACTIVER]));
    }
    let zone = input.text("TimeZone").unwrap_or_default();
    save(&ctx, &before, input.text("Name"), zone, enabled).await
}

/// Activer ou desactiver d'un clic ; le nom et le fuseau ne changent pas.
async fn toggle(ctx: Ctx) -> Reply {
    let before = station_for(&ctx, perm::STATIONS_ACTIVER).await?;
    let enabled = ctx.input().flag("Enabled");
    save(&ctx, &before, Some(&before.name), &before.time_zone, enabled).await
}

async fn save(ctx: &Ctx, before: &StationInfo, name: Option<&str>, time_zone: &str, enabled: bool) -> Reply {
    let updated = StationAdminService::new(&ctx.context.db)
        .update(&before.code, name, time_zone, enabled)
        .await;
    let after = match updated {
        Ok(after) => after,
        Err(failure) => {
            let refusal = core_refusal(failure)?;
            refused(ctx, "station.update", Some(before.id), &format!("{} : {refusal}", before.code)).await;
            return fail(ctx, refusal, ctx.path_and_query()).await;
        }
    };
    let details = format!("{} : {}", after.code, admin_operations::station_changes_text(before, &after));
    audit(ctx, "station.update", Some(after.id), &details).await;
    let hosting = &ctx.context.hosting;
    hosting.refresh();
    let multi_station = multi_station(ctx);
    let moves = after.is_enabled != before.is_enabled && multi_station;
    let note = if moves && after.is_enabled {
        " Elle démarre sur ce serveur dans quelques secondes."
    } else if moves {
        " Son antenne s'arrête : verrou rendu, sorties fermées."
    } else if after.time_zone == before.time_zone || hosting.get(&after.code).is_none() {
        ""
    } else if multi_station {
        " Le nouveau fuseau s'appliquera au prochain démarrage de la station (désactivez-la puis réactivez-la)."
    } else {
        " Le nouveau fuseau s'appliquera au prochain redémarrage du serveur."
    };
    let message = format!("Station {} enregistrée.{note}", after.code);
    done(ctx, message, &if moves { follow() } else { PAGE.template.to_owned() }).await
}

async fn retry(ctx: Ctx) -> Reply {
    let st = station_for(&ctx, perm::STATIONS_ACTIVER).await?;
    let here = ctx.path_and_query();
    match ctx.context.hosting.retry(&st.code).await {
        Ok(status) => {
            let ok = status.state != states::ERROR;
            let state = state_label(&status.state);
            let reason = status.reason.unwrap_or_default();
            let details = if reason.is_empty() {
                String::new()
            } else {
                format!(" — {reason}")
            };
            note(&ctx, "station.retry", Some(st.id), &format!("{} : {state}{details}", st.code), ok).await;
            if ok {
                done(&ctx, format!("Station {} : {state}.", st.code), here).await
            } else {
                fail(&ctx, format!("Station {} toujours en erreur : {reason}", st.code), here).await
            }
        }
        Err(failure) => {
            let refusal = refusal(failure)?;
            refused(&ctx, "station.retry", Some(st.id), &format!("{} : {refusal}", st.code)).await;
            fail(&ctx, refusal, here).await
        }
    }
}

async fn delete(ctx: Ctx) -> Reply {
    let input = ctx.input();
    let asked = input.text("Code").unwrap_or_default();
    let service = StationAdminService::new(&ctx.context.db);
    let here = ctx.path_and_query();
    let Some(st) = service.list().await?.into_iter().find(|s| text::eq_ignore_case(&s.code, asked)) else {
        return Ok(empty(StatusCode::NOT_FOUND));
    };
    if input.text("ConfirmCode").map(str::trim) != Some(&st.code) {
        let refusal = format!(
            "Tapez exactement le code « {} » pour confirmer la suppression : rien n'a été supprimé.",
            st.code
        );
        return fail(&ctx, refusal, here).await;
    }
    let deleted = match ctx.context.hosting.suspend(&st.code).await {
        Ok(suspension) => {
            let deleted = service.delete(&st.code).await;
            suspension.release().await;
            deleted.map_err(Into::into)
        }
        Err(failure) => Err(failure),
    };
    match deleted {
        Ok(_) => {
            let details = format!("{} « {} » ({} élément(s) en médiathèque)", st.code, st.name, st.media_count);
            audit(&ctx, "station.delete", None, &details).await;
            let message = format!(
                "Station {} supprimée : ses données ont quitté la base ; ses fichiers (audio, piges, voice tracks) restent sur le disque.",
                st.code
            );
            done(&ctx, message, here).await
        }
        Err(failure) => {
            let refusal = refusal(failure)?;
            refused(&ctx, "station.delete", Some(st.id), &format!("{} : {refusal}", st.code)).await;
            fail(&ctx, refusal, here).await
        }
    }
}

/// Pastille de l'etat d'hebergement, texte toujours ecrit.
fn state_pill(state: &str) -> ui::Html {
    match state {
        states::ON_AIR => ui::pill("À L'ANTENNE", "onair"),
        states::STARTING => ui::pill("DÉMARRAGE", "info"),
        states::STOPPING => ui::pill("ARRÊT EN COURS", "info"),
        states::PENDING => ui::pill("EN ATTENTE", "warning"),
        states::ERROR => ui::pill("EN ERREUR", "error"),
        _ => ui::pill("ARRÊTÉE", "neutral"),
    }
}

fn reason_tone(state: &str) -> &'static str {
    match state {
        states::ERROR => "error",
        states::PENDING => "warning",
        _ => "info",
    }
}

fn state_label(state: &str) -> &'static str {
    match state {
        states::ON_AIR => "à l'antenne",
        states::STARTING => "démarrage en cours",
        states::STOPPING => "arrêt en cours",
        states::PENDING => "en attente",
        states::ERROR => "en erreur",
        _ => "arrêtée",
    }
}

/// Une station en erreur ou en attente se retente.
fn can_retry(state: &str) -> bool {
    state == states::ERROR || state == states::PENDING
}
