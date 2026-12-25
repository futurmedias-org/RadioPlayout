//! Tableau de bord : ce qui est a l'antenne et ce qui ne va pas, station par station, en une phrase puis une ligne par station ; en dessous la fiche de la station
//! choisie (`?station=CODE`), version et contrat du serveur en bas. Lecture seule, rafraichi toutes les 30 s sans JavaScript : la station choisie tient dans
//! l'adresse, elle survit au rafraichissement.

use askama::Template;
use axum::http::StatusCode;
use chrono::TimeDelta;
use radio_contracts::{
    AudioLoggerStatusDto, DateTime, EncoderState, EncoderStatusDto, LockHolderKind, PlaylistEntryDto, StereoToolStatusDto, perm, text,
};
use radio_server_core::administration::StationAdminService;
use radio_server_data::{IncidentRow, params};

use crate::admin::frame::{Frame, Head, show};
use crate::admin::page_access::{Handler, Page, PageDecision};
use crate::admin::station_signals::{Problem, SECOURS_LABEL, StationAttention, StationSignal, check_label};
use crate::admin::ui;
use crate::hosting::StationRuntime;
use crate::http::url::escape;
use crate::http::{Ctx, Reply};

pub(super) static PAGE: Page = Page::new(
    "/admin",
    PageDecision::SignedIn("tableau de bord : seulement les stations où ce compte a un droit"),
    &[Handler::GET],
)
.of_station();

#[derive(Template)]
#[template(path = "admin/index.html")]
struct View {
    p: Frame,
    views: Vec<StationView>,
    /// La fiche.
    selected: Option<usize>,
    /// La reponse a « tout va bien ? », en une phrase : le titre de la page.
    sentence: String,
    summary: String,
    worst: StationAttention,
    read_at: String,
    uptime: String,
    started_utc: DateTime,
    multi_station: bool,
    hosted: String,
    stations_note: String,
}

impl View {
    fn chosen(&self) -> Option<&StationView> {
        self.views.get(self.selected?)
    }

    fn is_chosen(&self, view: &StationView) -> bool {
        self.chosen().is_some_and(|v| v.signal.station.id == view.signal.station.id)
    }
}

struct StationView {
    signal: StationSignal,
    problems: Vec<Problem>,
    air: Option<Air>,
    outputs: Vec<EncoderStatusDto>,
    logger: Option<AudioLoggerStatusDto>,
    stereo_tool: Option<StereoToolStatusDto>,
    incidents: Vec<IncidentRow>,
}

/// L'antenne d'une station tenue ici.
struct Air {
    mode: i32,
    is_paused: bool,
    /// « Artiste – Titre » de l'element a l'antenne.
    now: Option<String>,
    remaining_ms: i32,
    offset_ms: i32,
    held_by: Option<String>,
    conflicts: String,
}

impl Air {
    fn read(runtime: &StationRuntime) -> Self {
        let state = runtime.service.get_state();
        let current = state.current_entry_id.and_then(|id| state.playlist.iter().find(|e| e.id == id));
        let conflicts: Vec<_> = state.conflicts.iter().take(3).map(String::as_str).collect();
        Self {
            mode: state.mode,
            is_paused: state.is_paused,
            now: current.map(now_label),
            remaining_ms: state.current_remaining_ms,
            offset_ms: state.offset_ms,
            conflicts: conflicts.join(" · "),
            held_by: (state.lock.holder_kind == LockHolderKind::Client).then(|| state.lock.holder_name.unwrap_or_default()),
        }
    }
}

impl StationView {
    fn hosted(&self) -> bool {
        self.air.is_some()
    }

    fn now(&self) -> Option<&String> {
        self.air.as_ref()?.now.as_ref()
    }

    fn secours_problem(&self) -> Option<&String> {
        self.signal.secours.as_ref()?.problem.as_ref()
    }

    /// Raison d'une station qui ne tourne pas alors qu'elle le devrait.
    fn reason(&self) -> Option<&String> {
        self.signal
            .hosting
            .reason
            .as_ref()
            .filter(|_| self.signal.attention != StationAttention::None)
    }
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let head = Head {
        refresh: Some(30),
        own_heading: true,
        ..Head::new("Tableau de bord", "dashboard")
    };
    let mut p = Frame::new(&ctx, head).await?;
    let since = DateTime::from(DateTime::utc_now().to_utc() - TimeDelta::days(2));
    let hosting = &ctx.context.hosting;
    let mut views = Vec::with_capacity(p.signals.len());
    let mut db = ctx.context.db.context();
    for signal in p.signals.clone() {
        let incidents = db
            .query::<IncidentRow>()
            .filter("`StationId` = ? AND `AtUtc` >= ?", params![signal.station.id, since])
            .order_by("`AtUtc` DESC")
            .take(8)
            .to_list()
            .await?;
        let runtime = hosting.get(&signal.station.code);
        views.push(StationView {
            problems: signal.problem_lines(),
            air: runtime.as_deref().map(Air::read),
            outputs: runtime
                .as_ref()
                .and_then(|r| Some(r.encoders.as_ref()?.statuses()))
                .unwrap_or_default(),
            logger: runtime.as_ref().and_then(|r| r.audio_logger_status()),
            stereo_tool: runtime.as_ref().and_then(|r| Some(r.stereo_tool.as_ref()?.status())),
            incidents,
            signal,
        });
    }
    // Les stations tenues d'abord, puis les autres par code : une ligne ne change pas de place d'un rafraichissement a l'autre.
    views.sort_by_key(|v| !v.signal.hosted);

    let attention = views.iter().filter(|v| v.signal.attention != StationAttention::None).count();
    if attention > 0 {
        p.head.title = format!("{attention} à regarder · Tableau de bord");
    }
    let total = StationAdminService::new(&ctx.context.db).list().await?.len();
    let mine = ctx.station.all.len();
    let hosted: Vec<String> = hosting.runtimes().iter().map(|r| r.station_code().to_owned()).collect();
    let hosted: Vec<_> = hosted.into_iter().filter(|code| ctx.rights.can_see_station(code)).collect();
    let view = View {
        selected: ctx
            .station
            .current
            .as_ref()
            .and_then(|s| views.iter().position(|v| v.signal.station.id == s.id)),
        sentence: sentence(&views),
        summary: summary(&views),
        worst: views.iter().map(|v| v.signal.attention).max().unwrap_or(StationAttention::None),
        read_at: ui::local(DateTime::utc_now())[11..].to_owned(),
        uptime: ui::duration(DateTime::utc_now().to_utc() - ctx.context.started_utc.to_utc()),
        started_utc: ctx.context.started_utc,
        multi_station: hosting.mode() != "single",
        hosted: if hosted.is_empty() { "aucune".into() } else { hosted.join(", ") },
        // Le nombre de stations du serveur ne regarde pas un compte limite : il lit le nombre des siennes.
        stations_note: if mine < total {
            format!("{mine} station(s) autorisée(s) pour ce compte")
        } else {
            format!("{total} station(s) déclarée(s) sur ce serveur")
        },
        p,
        views,
    };
    show(StatusCode::OK, &view)
}

fn sentence(views: &[StationView]) -> String {
    let total = views.len();
    let name = |v: &StationView| v.signal.station.name.clone();
    let concerned: Vec<_> = views.iter().filter(|v| v.signal.attention != StationAttention::None).collect();
    let running = views.iter().filter(|v| v.hosted()).count();
    match (concerned.as_slice(), running) {
        _ if total == 0 => "Aucune station visible pour ce compte.".into(),
        ([one], _) => format!("{} demande votre attention.", name(one)),
        ([_, _, ..], _) => format!("{} stations demandent votre attention.", concerned.len()),
        (_, 0) => "Aucune antenne ne tourne sur ce serveur.".into(),
        _ if total == 1 => format!("{} tourne, rien à signaler.", name(&views[0])),
        _ if running == total => format!("Les {total} stations tournent, rien à signaler."),
        (_, 1) => format!("Une station sur {total} tourne ici, rien à signaler."),
        _ => format!("{running} stations sur {total} tournent ici, rien à signaler."),
    }
}

/// Le compte des etats, dans l'ordre de ce qui compte : « 3 à l'antenne, 1 en attente, 1 désactivée(s). »
fn summary(views: &[StationView]) -> String {
    let count = |is: fn(&StationSignal) -> bool| views.iter().filter(|v| is(&v.signal)).count();
    let states = [
        (count(|s| s.short_label == "ON AIR"), "à l'antenne"),
        (count(|s| s.short_label == "AU STUDIO"), "au studio"),
        (count(|s| s.tone == "error"), "en panne"),
        (count(|s| s.tone == "warning"), "en attente"),
        (count(|s| s.tone == "info"), "en transition"),
        (count(|s| s.short_label == "DÉSACTIVÉE"), "désactivée(s)"),
        (count(|s| s.short_label == "ARRÊTÉE" && s.tone == "neutral"), "arrêtée(s)"),
        (count(|s| s.short_label == "AILLEURS"), "tenue(s) ailleurs"),
    ];
    let states: Vec<_> = states
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, text)| format!("{n} {text}"))
        .collect();
    if states.is_empty() {
        String::new()
    } else {
        states.join(", ") + ". "
    }
}

/// « Artiste – Titre », ou le titre seul.
fn now_label(entry: &PlaylistEntryDto) -> String {
    match text::is_blank(Some(&entry.artist)) {
        true => entry.title.clone(),
        false => format!("{} – {}", entry.artist, entry.title),
    }
}

/// Pastille de la nature d'un incident.
pub(super) fn incident(kind: &str) -> ui::Html {
    let tone = match kind {
        "silence" | "reprise" | "logger" | "traitement" => "warning",
        _ => "neutral",
    };
    ui::pill(&text::upper(kind), tone)
}

/// Derniere erreur d'une sortie qui ne diffuse pas.
pub(super) fn output_error(output: &EncoderStatusDto) -> Option<&String> {
    output.last_error.as_ref().filter(|_| output.state != EncoderState::Streaming)
}
