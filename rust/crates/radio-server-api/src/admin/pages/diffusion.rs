//! Diffusion : sorties Icecast et SHOUTcast d'une station (les memes que `GET S/outputs` et `radio-server encoder`), avec l'etat du flux quand ce serveur tient la
//! station, et le titrage. Activer ou desactiver s'applique tout de suite en ne redemarrant que la sortie concernee ; sur une station tenue ailleurs, son serveur le
//! reprend a sa prochaine relecture (60 s).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use askama::Template;
use axum::http::StatusCode;
use radio_contracts::{
    BroadcastOutputDto, DateTime, EncoderProfileDto, EncoderSignalSource, EncoderState, EncoderStatusDto, ItemKind, MetadataMode,
    StreamCodec, StreamServerKind, perm, text,
};
use radio_server_core::ServerAirState;
use radio_server_core::administration::StationInfo;
use radio_server_core::encoders::{EncoderProfileService, NowPlayingDisplay};
use radio_server_core::secours::SecoursReadiness;
use radio_server_encoders::{NowPlayingOptions, now_playing_formatter};

use super::core_refusal;
use crate::admin::frame::{Frame, Head, audit, done, fail, secours_watch, show};
use crate::admin::page_access::{Handler, Page, PageDecision, refuse};
use crate::admin::ui;
use crate::hosting::StationRuntime;
use crate::http::url::escape;
use crate::http::{Ctx, Failure, Reply, empty};

pub(super) static PAGE: Page = Page::new(
    "/admin/diffusion",
    PageDecision::Need(&[perm::DIFFUSION_SORTIES]),
    &[Handler::GET, Handler::post("titles"), Handler::post("toggle")],
)
.of_station();

/// Natures proposees dans le titrage, dans l'ordre de l'ecran (« Commande » ne prend jamais l'antenne : elle n'a rien a titrer).
const TITLE_KINDS: [ItemKind; 11] = [
    ItemKind::Music,
    ItemKind::Jingle,
    ItemKind::Id,
    ItemKind::Sweeper,
    ItemKind::Ad,
    ItemKind::News,
    ItemKind::Voicetrack,
    ItemKind::Bed,
    ItemKind::Hook,
    ItemKind::Stream,
    ItemKind::Other,
];

#[derive(Template)]
#[template(path = "admin/diffusion.html")]
struct View {
    p: Frame,
    of: Option<OfStation>,
}

struct OfStation {
    st: StationInfo,
    hosted: bool,
    secours: Option<SecoursReadiness>,
    outputs: Vec<Output>,
    titles: NowPlayingOptions,
    /// Texte par defaut tel qu'enregistre (vide = code de la station).
    default_display: String,
    /// Aucune ligne en base : la station garde les valeurs par defaut (musique seule).
    titles_are_default: bool,
    /// Ce compte peut modifier le titrage (droit de l'API `PUT S/nowplaying`).
    can_edit_titles: bool,
    preview: Option<TitlePreview>,
}

struct Output {
    o: BroadcastOutputDto,
    /// Sortie relayee par le flux de secours (ADR-0051), depuis ce montage : ce serveur ne l'encode pas, son etat n'est pas ici.
    relayed_from: Option<String>,
    /// Sortie vers l'Icecast de ce serveur : l'adresse a donner aux auditeurs, pas le nom interne que l'encodeur utilise.
    listen_url: Option<String>,
    /// La desactiver laisserait la station sans flux de secours : le bouton laisse la place a un second geste, sur la fiche de la sortie.
    disabling_loses_secours: bool,
}

/// L'element a l'antenne et le titre que les reglages enregistres lui donnent.
struct TitlePreview {
    kind: String,
    shown_as: String,
    display: Option<String>,
}

/// Les sorties d'une station et leurs relais, tels qu'ils decident du secours.
pub(super) struct Outputs {
    pub service: EncoderProfileService,
    pub profiles: Vec<EncoderProfileDto>,
    pub relays: BTreeMap<i64, String>,
}

impl Outputs {
    pub async fn read(ctx: &Ctx, st: &StationInfo) -> Result<Self, Failure> {
        let service = EncoderProfileService::new(&ctx.context.db);
        Ok(Self {
            profiles: service.get(st.id).await?,
            relays: service.get_relays(st.id).await?.into_iter().collect(),
            service,
        })
    }

    /// Le secours de cette station, avec ces sorties telles qu'elles seraient.
    pub fn secours(
        &self,
        ctx: &Ctx,
        st: &StationInfo,
        change: impl Fn(&EncoderProfileDto) -> Option<EncoderProfileDto>,
    ) -> Option<SecoursReadiness> {
        let profiles: Vec<_> = self.profiles.iter().filter_map(change).collect();
        secours_watch(ctx).evaluate(&st.code, st.is_enabled, &profiles, &self.relays)
    }

    fn with_enabled(&self, ctx: &Ctx, st: &StationInfo, id: i64, enabled: bool) -> Option<SecoursReadiness> {
        self.secours(ctx, st, |p| {
            Some(EncoderProfileDto {
                is_enabled: if p.id == id { enabled } else { p.is_enabled },
                ..p.clone()
            })
        })
    }

    pub fn disabling_loses_secours(&self, ctx: &Ctx, st: &StationInfo, id: i64) -> bool {
        works(&self.secours(ctx, st, |p| Some(p.clone()))) && fails(&self.with_enabled(ctx, st, id, false))
    }

    fn enabling_restores_secours(&self, ctx: &Ctx, st: &StationInfo, id: i64) -> bool {
        fails(&self.secours(ctx, st, |p| Some(p.clone()))) && works(&self.with_enabled(ctx, st, id, true))
    }
}

pub(super) fn works(secours: &Option<SecoursReadiness>) -> bool {
    secours.as_ref().is_some_and(SecoursReadiness::can_take_over)
}

pub(super) fn fails(secours: &Option<SecoursReadiness>) -> bool {
    secours.as_ref().is_some_and(|s| !s.can_take_over())
}

pub(super) fn runtime(ctx: &Ctx, st: &StationInfo) -> Option<Arc<StationRuntime>> {
    ctx.context.hosting.get(&st.code)
}

/// Etat des flux quand ce serveur tient la station.
pub(super) fn statuses(ctx: &Ctx, st: &StationInfo) -> Vec<EncoderStatusDto> {
    let runtime = runtime(ctx, st);
    runtime.and_then(|r| Some(r.encoders.as_ref()?.statuses())).unwrap_or_default()
}

/// Les encodeurs reprennent les reglages tout de suite quand ce serveur tient la station.
pub(super) async fn reload(ctx: &Ctx, st: &StationInfo) -> Result<(), Failure> {
    if let Some(encoders) = runtime(ctx, st).and_then(|r| r.encoders.clone()) {
        encoders.reload().await?;
    }
    Ok(())
}

pub(super) async fn handle(ctx: Ctx) -> Reply {
    let Some(st) = ctx.station.current.clone() else {
        return match ctx.handler {
            "get" => render(&ctx, None).await,
            _ => Ok(empty(StatusCode::NOT_FOUND)),
        };
    };
    match ctx.handler {
        "titles" => titles(ctx, st).await,
        "toggle" => toggle(ctx, st).await,
        _ => {
            let of = OfStation::read(&ctx, st).await?;
            render(&ctx, Some(of)).await
        }
    }
}

async fn render(ctx: &Ctx, of: Option<OfStation>) -> Reply {
    let view = View {
        p: Frame::new(ctx, Head::new("Diffusion", "diffusion")).await?,
        of,
    };
    show(StatusCode::OK, &view)
}

fn can_edit_titles(ctx: &Ctx, st: &StationInfo) -> bool {
    ctx.rights.can(perm::DIFFUSION_ENCODEURS, Some(&st.code))
}

impl OfStation {
    async fn read(ctx: &Ctx, st: StationInfo) -> Result<Self, Failure> {
        let runtime = runtime(ctx, &st);
        let statuses = statuses(ctx, &st);
        let all = Outputs::read(ctx, &st).await?;
        let house = ctx.context.icecast.as_ref();
        let mut outputs: Vec<_> = all
            .profiles
            .iter()
            .map(|p| Output {
                o: EncoderProfileService::to_output(p, statuses.iter().find(|s| s.name == p.name).cloned()),
                relayed_from: all.relays.get(&p.id).cloned(),
                listen_url: house.and_then(|h| h.listen_url(p)),
                disabling_loses_secours: p.is_enabled && all.disabling_loses_secours(ctx, &st, p.id),
            })
            .collect();
        outputs.sort_by(|a, b| a.o.name.cmp(&b.o.name));
        let row = all.service.get_now_playing_row(st.id).await?;
        let titles = all.service.get_now_playing(st.id, &st.code).await?;
        let on_air = runtime.as_ref().filter(|r| r.service.state() == ServerAirState::OnAir);
        let preview = on_air.and_then(|r| r.service.engine().current()).map(|entry| {
            let entry = entry.snapshot();
            let (kind, artist, title) = (entry.kind, &entry.artist, &entry.title);
            let length = entry.air_length().total_milliseconds() as i32;
            let started = entry.started_at_utc.unwrap_or_else(DateTime::utc_now);
            TitlePreview {
                kind: ui::kind_label(kind).to_lowercase(),
                shown_as: match text::is_blank(Some(artist)) {
                    true => title.clone(),
                    false => format!("{artist} - {title}"),
                },
                display: now_playing_formatter::display(&titles, &st.code, kind, artist, title, length, started),
            }
        });
        Ok(Self {
            hosted: runtime.is_some(),
            secours: all.secours(ctx, &st, |p| Some(p.clone())),
            outputs,
            titles_are_default: row.is_none(),
            default_display: row.and_then(|r| r.default_display).unwrap_or_default(),
            titles,
            can_edit_titles: can_edit_titles(ctx, &st),
            preview,
            st,
        })
    }

    fn feeds_secours(&self, id: &i64) -> bool {
        self.secours.as_ref().is_some_and(|s| s.feeds(*id))
    }

    /// La sortie qui devrait alimenter le secours, et ne le peut pas.
    fn fails_secours(&self, id: &i64) -> bool {
        fails(&self.secours) && self.secours.as_ref().and_then(|s| s.feed_id) == Some(*id)
    }
}

impl Output {
    /// Derniere erreur d'un flux coupe, et son prochain essai.
    fn failure(&self) -> Option<(&String, String)> {
        let status = self.o.status.as_ref().filter(|s| s.state != EncoderState::Streaming)?;
        let retry = status.next_retry_utc.map(|at| format!(", nouvel essai à {}", ui::local(at)));
        Some((status.last_error.as_ref()?, retry.unwrap_or_default()))
    }

    fn row_class(&self) -> &'static str {
        match (self.o.is_enabled, self.failure().is_some()) {
            (true, false) => "",
            (true, true) => "has-note",
            (false, false) => "is-off",
            (false, true) => "is-off has-note",
        }
    }

    fn format(&self) -> String {
        match self.o.codec {
            StreamCodec::Flac => "FLAC (sans perte)".into(),
            codec => format!("{} {} kb/s", text::upper(codec.name().unwrap_or_default()), self.o.bitrate_kbps),
        }
    }

    fn titles(&self) -> String {
        match self.o.metadata_mode {
            MetadataMode::Off => "non envoyés".into(),
            MetadataMode::Immediate => "tout de suite".into(),
            _ => format!("après {} s", self.o.metadata_delay_seconds),
        }
    }

    fn is_icecast(&self) -> bool {
        self.o.server_kind == StreamServerKind::Icecast2
    }

    fn target(&self) -> String {
        let mount = if self.is_icecast() { self.o.mount.as_str() } else { "" };
        format!("{}:{}{mount}", self.o.host, self.o.port)
    }

    fn signal(&self) -> &'static str {
        if self.o.signal_source == EncoderSignalSource::Dry {
            "brut"
        } else {
            "traité"
        }
    }
}

/// Meme droit et meme service que `PUT S/nowplaying`, fichiers et webhook gardes. Le formulaire est sur cette page : il faut la voir et, en plus, avoir ce droit.
async fn titles(ctx: Ctx, st: StationInfo) -> Reply {
    if !can_edit_titles(&ctx, &st) {
        return Ok(refuse(&[perm::DIFFUSION_ENCODEURS]));
    }
    let input = ctx.input_of("TitleSettings.");
    // Raccourcis de l'ecran : ils remplacent les cases cochees.
    let kinds = match input.text("Preset") {
        Some("all") => TITLE_KINDS.to_vec(),
        Some("music") => vec![ItemKind::Music],
        _ => {
            let mut kinds = Vec::new();
            for kind in input.texts("Kinds").iter().filter_map(|k| ItemKind::parse(k.trim())) {
                if TITLE_KINDS.contains(&kind) && !kinds.contains(&kind) {
                    kinds.push(kind);
                }
            }
            kinds
        }
    };
    let back = ctx.station.here(&ctx) + "#titrage";
    let display = NowPlayingDisplay {
        title_format: input.text("Format").unwrap_or_default(),
        default_display: input.text("DefaultDisplay"),
        kinds: &kinds,
        reset_on_other_kinds: input.flag("ResetOnOtherKinds"),
    };
    let service = EncoderProfileService::new(&ctx.context.db);
    let saved = match service.save_now_playing_display(st.id, &st.code, &display).await {
        Ok(saved) => saved,
        Err(failure) => return fail(&ctx, core_refusal(failure)?, &back).await,
    };
    let summary = kinds_summary(&saved.kinds);
    let others = if saved.reset_on_other_kinds {
        "texte par défaut"
    } else {
        "titre précédent gardé"
    };
    let details = format!(
        "format « {} », titrés : {summary}, autres : {others}, texte par défaut « {} »",
        saved.title_format,
        saved.default_display.as_deref().unwrap_or_default()
    );
    audit(&ctx, "nowplaying.save", Some(st.id), &details).await;
    reload(&ctx, &st).await?;
    let elsewhere = match runtime(&ctx, &st) {
        None => ", pris en compte par le serveur de la station sous 60 s",
        Some(_) => "",
    };
    let message = format!("Titrage enregistré ({summary}){elsewhere}. Il s'applique à partir du prochain élément.");
    done(&ctx, message, &back).await
}

/// « tous les éléments », « musique seule » ou la liste des natures cochees.
fn kinds_summary(kinds: &[ItemKind]) -> String {
    let chosen: Vec<ItemKind> = TITLE_KINDS.into_iter().filter(|k| kinds.contains(k)).collect();
    match chosen.as_slice() {
        [] => "aucun élément".into(),
        [ItemKind::Music] => "musique seule".into(),
        all if all.len() == TITLE_KINDS.len() => "tous les éléments".into(),
        some => some.iter().map(ui::kind_label).collect::<Vec<_>>().join(", ").to_lowercase(),
    }
}

/// Puce de la carte : courte, pour tenir sur un telephone (au-dela de trois natures, leur nombre).
fn kinds_badge(kinds: &[ItemKind]) -> String {
    let chosen: HashSet<_> = TITLE_KINDS.iter().filter(|k| kinds.contains(k)).collect();
    text::upper(&match chosen.len() {
        n if n > 3 && n < TITLE_KINDS.len() => format!("{n} natures sur {}", TITLE_KINDS.len()),
        _ => kinds_summary(kinds),
    })
}

async fn toggle(ctx: Ctx, st: StationInfo) -> Reply {
    let input = ctx.input();
    let (id, enable) = (input.long("OutputId").unwrap_or(0), input.flag("Enable"));
    let here = ctx.station.here(&ctx);
    let outputs = Outputs::read(&ctx, &st).await?;
    let Some(name) = outputs.profiles.iter().find(|p| p.id == id).map(|p| p.name.clone()) else {
        return fail(&ctx, "Sortie introuvable : actualisez la page.", &here).await;
    };
    // Second geste : une page ouverte avant le changement, ou un formulaire forge, ne desactive pas la source du secours d'un clic.
    if !enable && outputs.disabling_loses_secours(&ctx, &st, id) {
        let refusal = format!("La sortie « {name} » alimente le flux de secours : confirmez ici pour la désactiver.");
        let form = format!("/admin/diffusion/sortie?station={}&id={id}#desactiver", escape(&st.code));
        return fail(&ctx, refusal, &form).await;
    }
    let regained = enable && outputs.enabling_restores_secours(&ctx, &st, id);
    outputs.service.set_enabled(st.id, &name, enable).await?;
    let state = if enable { "activée" } else { "désactivée" };
    audit(&ctx, "output.save", Some(st.id), &format!("{name} : {state}")).await;
    reload(&ctx, &st).await?;
    let elsewhere = match runtime(&ctx, &st) {
        None => " (prise en compte par le serveur de la station sous 60 s)",
        Some(_) => "",
    };
    let secours = if regained { " Le flux de secours retrouve sa source." } else { "" };
    done(&ctx, format!("Sortie « {name} » {state}{elsewhere}.{secours}"), &here).await
}
