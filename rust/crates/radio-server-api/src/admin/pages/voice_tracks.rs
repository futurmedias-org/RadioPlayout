//! Voice tracks, en lecture seule : les 7 prochains jours de la station, a son heure, les voix a enregistrer par jour et par heure, et la liste des
//! emplacements vides avec ce qui les entoure. L'enregistrement se fait au poste, qui a un micro. Meme lecture que `GET S/log/voicetracks`.

use askama::Template;
use axum::http::StatusCode;
use chrono::{Datelike, Days, NaiveDate};
use radio_contracts::{
    DateTime, VoiceTrackContextDto, VoiceTrackScheduleDayDto, VoiceTrackScheduleDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleState,
    perm, text,
};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::voice_tracking::VoiceTrackScheduleService;

use crate::admin::frame::{Frame, Head, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::ui;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new("/admin/voicetracks", PageDecision::Need(&[perm::VOIX_VOIR]), &[Handler::GET]).of_station();

const DAYS: u64 = 7;

#[derive(Template)]
#[template(path = "admin/voice_tracks.html")]
struct View {
    p: Frame,
    schedule: Option<Schedule>,
}

struct Schedule {
    plan: VoiceTrackScheduleDto,
    /// Emplacements encore vides, dans l'ordre d'antenne.
    pending: Vec<Pending>,
    /// Le premier qui peut l'etre maintenant : son heure, et en dessous son jour et son libelle.
    next: Option<(String, String)>,
    not_generated: usize,
}

struct Pending {
    day: String,
    at: String,
    item: VoiceTrackScheduleItemDto,
    /// Pourquoi il ne se remplit plus.
    read_only: String,
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let schedule = match &ctx.station.current {
        None => None,
        Some(st) => {
            let today = DateTime::utc_now().in_zone(find_time_zone(Some(&st.time_zone))).naive().date();
            let service = VoiceTrackScheduleService::new(ctx.context.db.clone());
            let plan = service.get(st.id, today, today + Days::new(DAYS - 1), None).await?;
            Some(Schedule::new(plan, &st.time_zone))
        }
    };
    let view = View {
        p: Frame::new(&ctx, Head::new("Voice tracks", "voicetracks")).await?,
        schedule,
    };
    show(StatusCode::OK, &view)
}

impl Schedule {
    fn new(plan: VoiceTrackScheduleDto, zone: &str) -> Self {
        let mut pending = Vec::new();
        for hour in plan.days.iter().flat_map(|d| &d.hours) {
            for item in hour.items.iter().filter(|i| i.state == VoiceTrackScheduleState::ToRecord) {
                pending.push(Pending {
                    day: day_label(&hour.date),
                    // « 07:12:30 ».
                    at: ui::in_zone(item.scheduled_at_utc, zone)[6..].to_owned(),
                    read_only: hour.read_only_reason.as_deref().map_or("NON MODIFIABLE".into(), text::upper),
                    item: item.clone(),
                });
            }
        }
        let next = pending.iter().find(|p| p.item.editable).map(|p| {
            let local = p.item.scheduled_at_utc.in_zone(find_time_zone(Some(zone))).naive().date();
            let label = p.item.label.as_ref().map(|l| format!(", {l}")).unwrap_or_default();
            (p.at[..5].to_owned(), day_label(&local) + &label)
        });
        Self {
            next,
            pending,
            not_generated: plan.days.iter().filter(|d| d.generated_hours == 0).count(),
            plan,
        }
    }
}

/// « mardi 01/12 ».
fn day_label(day: &NaiveDate) -> String {
    const NAMES: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
    format!("{} {}", NAMES[day.weekday().num_days_from_monday() as usize], day.format("%d/%m"))
}

/// « 2 min 05 s », « 20 s ».
fn seconds(ms: &i32) -> String {
    let seconds = (i64::from(*ms).max(0) + 500) / 1000;
    match seconds {
        60.. => format!("{} min {:02} s", seconds / 60, seconds % 60),
        _ => format!("{seconds} s"),
    }
}

/// Ligne voisine : « Artiste – Titre », ou le titre seul ; « — » sans voisin.
fn neighbour(line: &Option<VoiceTrackContextDto>) -> String {
    match line {
        None => "—".into(),
        Some(line) if text::is_blank(Some(&line.artist)) => line.title.clone(),
        Some(line) => format!("{} – {}", line.artist, line.title),
    }
}

/// « 07 h : 2 · 08 h : 1 ».
fn by_hour(day: &VoiceTrackScheduleDayDto) -> String {
    let hours = day.hours.iter().filter(|h| h.to_record > 0);
    let hours: Vec<_> = hours.map(|h| format!("{:02} h : {}", h.hour, h.to_record)).collect();
    hours.join(" · ")
}
