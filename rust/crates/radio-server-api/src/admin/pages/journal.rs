//! Journal d'audit : actions sensibles des postes, de l'API et de cette administration, les plus recentes d'abord, filtrees par periode (jours locaux du serveur),
//! compte, action, station et issue. Lecture seule : la consultation elle-meme n'est pas auditee (elle ne change rien).

use askama::Template;
use axum::http::StatusCode;
use chrono::{Days, Local, NaiveDate, NaiveTime, TimeZone};
use radio_contracts::{AuditEntryDto, DateTime, perm};
use radio_server_core::administration::{StationAdminService, StationInfo};

use crate::admin::frame::{Frame, Head, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply};
use crate::security::AuditFilter;

pub(super) static PAGE: Page = Page::new("/admin/journal", PageDecision::Need(&[perm::SERVEUR_JOURNAL]), &[Handler::GET]);

const TAKE_CHOICES: [i32; 4] = [100, 200, 500, 1000];

#[derive(Template)]
#[template(path = "admin/journal.html")]
struct View {
    p: Frame,
    from: NaiveDate,
    to: NaiveDate,
    account: String,
    action_filter: String,
    /// Familles d'actions (« stereotool. ») qui en ont plusieurs.
    groups: Vec<String>,
    actions: Vec<String>,
    station_id: Option<i32>,
    stations: Vec<StationInfo>,
    outcome: &'static str,
    take: i32,
    entries: Vec<AuditEntryDto>,
}

impl View {
    fn station_label(&self, id: &Option<i32>) -> String {
        match id {
            None => "—".into(),
            Some(id) => match self.stations.iter().find(|s| s.id == *id) {
                Some(station) => station.code.clone(),
                None => format!("#{id}"),
            },
        }
    }

    fn limited(&self) -> bool {
        self.entries.len() >= self.take as usize
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let input = ctx.input();
    let today = Local::now().date_naive();
    let from = input.date("du").unwrap_or(today - Days::new(7));
    let to = input.date("au").unwrap_or(today);
    let (from, to) = (from.min(to), from.max(to));
    let take = input.int("nombre").filter(|n| TAKE_CHOICES.contains(n)).unwrap_or(200);
    let (outcome, success) = match input.text("issue") {
        Some("ok") => ("ok", Some(true)),
        Some("refus") => ("refus", Some(false)),
        _ => ("", None),
    };
    let station_id = input.int("station");
    let filter = AuditFilter {
        user: input.text("compte").map(str::trim),
        action_prefix: input.text("action").map(str::trim),
        station_id,
        success,
    };
    // Fin incluse.
    let entries = ctx.audit.query(midnight(from), midnight(to + Days::new(1)), &filter, take).await?;
    let actions = ctx.audit.actions().await?;
    let mut groups: Vec<String> = Vec::new();
    for action in &actions {
        let group = format!("{}.", action.split('.').next().unwrap_or_default());
        if !groups.contains(&group) && actions.iter().filter(|a| a.starts_with(&group)).count() > 1 {
            groups.push(group);
        }
    }
    let view = View {
        p: Frame::new(&ctx, Head::new("Journal d'audit", "journal")).await?,
        from,
        to,
        account: input.string("compte").unwrap_or_default(),
        action_filter: input.string("action").unwrap_or_default(),
        groups,
        actions,
        station_id,
        stations: StationAdminService::new(&ctx.context.db).list().await?,
        outcome,
        take,
        entries,
    };
    show(StatusCode::OK, &view)
}

/// Debut d'un jour, a l'heure du serveur.
fn midnight(day: NaiveDate) -> DateTime {
    let start = day.and_time(NaiveTime::MIN);
    // Minuit saute au passage a l'heure d'ete, dans quelques fuseaux : la premiere heure qui existe.
    let local = Local
        .from_local_datetime(&start)
        .earliest()
        .or_else(|| Local.from_local_datetime(&(start + chrono::TimeDelta::hours(1))).earliest());
    match local {
        Some(at) => at.to_utc().into(),
        None => start.and_utc().into(),
    }
}
