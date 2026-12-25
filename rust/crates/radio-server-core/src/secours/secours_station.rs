use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, PlaylistEntry, Subscription};
use radio_contracts::text::{eq_ignore_case, is_blank};
use radio_contracts::{
    DateTime, EncoderProfileDto, EncoderSignalSource, EncoderStatusDto, ItemKind, MetadataMode, StreamCodec, StreamServerKind,
};
use radio_server_encoders::{BoxFuture, FfmpegStreamEncoder, NowPlayingOptions, Relay, now_playing_formatter};

use super::icecast_status::IcecastStatusSample;
use super::secours_model::{
    LineStarted, SecoursFactory, SecoursLive, SecoursOptions, SecoursOutput, SecoursPlan, SecoursPlayout, SecoursStationInfo,
};
use crate::encoders::{HouseIcecastOptions, relay_rules};
use crate::error::Result;
use crate::support::lock;

/// Veille : pas encore de nouvelles de la source au demarrage (`Waiting`), source vue (`Standby`). Coupure : le moteur joue (`OnAir`). Retour : la source est revenue,
/// Icecast y a deja ramene les auditeurs ; le moteur continue un court moment (`Returning`), puis son fondu (`Fading`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecoursState {
    Waiting,
    Standby,
    OnAir,
    Returning,
    Fading,
}

impl std::fmt::Display for SecoursState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

/// Lecture d'un instantane frais.
pub type Refresh = Arc<dyn Fn() -> BoxFuture<'static, Result<SecoursLive>> + Send + Sync>;

/// Le secours d'une station (ADR-0051) : tient l'encodeur permanent vers `/<station>-secours` et les relais, suit l'instantane de la base, decide au rythme du sondage
/// d'Icecast. Tout se decide dans [`tick`](Self::tick), un appel a la fois ; l'instantane arrive d'une autre boucle : une base lente ou absente ne retarde jamais la
/// detection. Rien ici n'ecrit en base.
pub struct SecoursStation {
    options: Arc<SecoursOptions>,
    factory: Arc<dyn SecoursFactory>,
    refresh: Option<Refresh>,
    shared: Arc<Shared>,
    /// Tenu le temps d'un tour ou de l'arret.
    turn: tokio::sync::Mutex<Turn>,
}

/// Ce que lisent les autres taches et la boucle du moteur.
struct Shared {
    info: SecoursStationInfo,
    clock: Arc<dyn Clock>,
    live: Mutex<Option<Arc<SecoursLive>>>,
    plan: Mutex<Option<Arc<SecoursPlan>>>,
    view: Mutex<View>,
    titles: Mutex<Titles>,
}

struct View {
    state: SecoursState,
    primary: Option<EncoderProfileDto>,
    playout: Option<Arc<dyn SecoursPlayout>>,
}

/// Le titre en cours et ceux qui le recoivent. Le verrou couvre l'envoi (qui n'attend jamais) : une sortie qui vient d'ouvrir ne manque pas un titre.
#[derive(Default)]
struct Titles {
    display: Option<String>,
    output: Option<Arc<dyn SecoursOutput>>,
    relays: IndexMap<i64, RunningRelay>,
}

struct RunningRelay {
    target: EncoderProfileDto,
    url: String,
    relay: Arc<dyn Relay>,
}

#[derive(Default)]
struct Turn {
    disposed: bool,
    reconciled: Option<Arc<SecoursLive>>,
    plan_in_playout: Option<Arc<SecoursPlan>>,
    listening: Option<Subscription>,
    refusals: HashSet<(String, String)>,
    last_notice: Option<String>,
    first_answer_utc: Option<DateTime>,
    no_primary_reason: Option<String>,
    waiting_since_utc: Option<DateTime>,
    waiting_warned: bool,
    return_at_utc: DateTime,
    fade_end_utc: DateTime,
}

/// La sortie vers l'Icecast local : /<code> de preference, sinon la premiere qui le vise. Sans Icecast maison connu, /<code> seulement.
pub fn select_primary<'p>(
    profiles: &'p [EncoderProfileDto],
    relays: &BTreeMap<i64, String>,
    station_code: &str,
    house: Option<&HouseIcecastOptions>,
) -> Option<&'p EncoderProfileDto> {
    let mount = HouseIcecastOptions::mount_for(station_code);
    let at_mount = |p: &EncoderProfileDto| relay_rules::normalize(Some(&p.mount)).is_some_and(|m| eq_ignore_case(&m, &mount));
    profiles
        .iter()
        .filter(|p| p.is_enabled && p.server_kind == StreamServerKind::Icecast2 && !relays.contains_key(&p.id))
        .filter(|p| house.map_or_else(|| at_mount(p), |house| house.targets(p)))
        .min_by_key(|p| (!at_mount(p), p.id))
}

/// Le profil de l'encodeur permanent : ceux de la sortie locale (codec, debit, frequence, arguments ffmpeg, identifiants, nom du flux : le repli d'Icecast ne supporte
/// pas un autre format), sur le montage de secours, cache des annuaires, titres tout de suite. Pas de processeur externe : le secours n'a pas de traitement.
pub fn secours_profile(primary: &EncoderProfileDto) -> EncoderProfileDto {
    EncoderProfileDto {
        name: "secours".to_owned(),
        mount: format!("{}{}", primary.mount.trim_end_matches('/'), SecoursOptions::MOUNT_SUFFIX),
        is_public: false,
        metadata_mode: MetadataMode::Immediate,
        metadata_delay_seconds: 0,
        metadata_mount: None,
        processor_command: None,
        signal_source: EncoderSignalSource::Dry,
        ..primary.clone()
    }
}

fn codec_name(p: &EncoderProfileDto) -> String {
    p.codec.to_string().to_ascii_uppercase()
}

impl SecoursStation {
    /// `refresh` : lecture d'un instantane frais a la perte de la source (bornee par `loss_refresh_timeout`) ; `None` : ce qu'on a.
    pub fn new(
        info: SecoursStationInfo,
        options: Arc<SecoursOptions>,
        factory: Arc<dyn SecoursFactory>,
        clock: Arc<dyn Clock>,
        refresh: Option<Refresh>,
    ) -> Self {
        SecoursStation {
            options,
            factory,
            refresh,
            shared: Arc::new(Shared {
                info,
                clock,
                live: Mutex::new(None),
                plan: Mutex::new(None),
                view: Mutex::new(View {
                    state: SecoursState::Waiting,
                    primary: None,
                    playout: None,
                }),
                titles: Mutex::default(),
            }),
            turn: tokio::sync::Mutex::default(),
        }
    }

    pub fn info(&self) -> &SecoursStationInfo {
        &self.shared.info
    }

    pub fn state(&self) -> SecoursState {
        lock(&self.shared.view).state
    }

    /// La sortie locale surveillee ; `None` sans sortie vers l'Icecast local (rien a secourir).
    pub fn primary(&self) -> Option<EncoderProfileDto> {
        lock(&self.shared.view).primary.clone()
    }

    pub fn output_status(&self) -> Option<EncoderStatusDto> {
        self.output().map(|output| output.status())
    }

    pub fn relay_statuses(&self) -> Vec<EncoderStatusDto> {
        let relays: Vec<_> = lock(&self.shared.titles).relays.values().map(|r| Arc::clone(&r.relay)).collect();
        relays.iter().map(|relay| relay.status()).collect()
    }

    pub fn current(&self) -> Option<PlaylistEntry> {
        self.playout()?.current()
    }

    pub fn position(&self) -> TimeSpan {
        self.playout().map_or(TimeSpan::ZERO, |playout| playout.position())
    }

    pub fn update_live(&self, live: Arc<SecoursLive>) {
        *lock(&self.shared.live) = Some(live);
    }

    pub fn update_plan(&self, plan: Arc<SecoursPlan>) {
        *lock(&self.shared.plan) = Some(plan);
    }

    fn output(&self) -> Option<Arc<dyn SecoursOutput>> {
        lock(&self.shared.titles).output.clone()
    }

    fn playout(&self) -> Option<Arc<dyn SecoursPlayout>> {
        lock(&self.shared.view).playout.clone()
    }

    fn set_state(&self, state: SecoursState) {
        lock(&self.shared.view).state = state;
    }

    /// Un tour : aligne l'encodeur et les relais sur l'instantane, publie le titre, puis decide d'apres le releve d'Icecast. A mener jusqu'au bout : un tour abandonne
    /// laisserait un encodeur en route. Sans effet apres [`dispose`](Self::dispose).
    pub async fn tick(&self, status: &IcecastStatusSample) -> Result<()> {
        let turn = &mut *self.turn.lock().await;
        if turn.disposed {
            return Ok(());
        }
        let now = self.shared.clock.utc_now();
        let live = lock(&self.shared.live).clone();
        if let Some(live) = live.filter(|live| !turn.reconciled.as_ref().is_some_and(|known| Arc::ptr_eq(known, live))) {
            turn.reconciled = Some(Arc::clone(&live));
            self.reconcile(turn, &live, now).await?;
        }
        self.watch_waiting(turn, now, status);
        let Some(primary) = self.primary() else { return Ok(()) };
        if !status.reachable() {
            return Ok(()); // Icecast ne repond pas : ni perte ni retour, personne ne peut rien entendre de toute facon.
        }
        let first_answer = *turn.first_answer_utc.get_or_insert(now);
        let has_source = status.has_source(&primary.mount);
        let (code, mount) = (&self.shared.info.code, &primary.mount);
        match self.state() {
            SecoursState::Waiting => {
                if has_source {
                    self.set_state(SecoursState::Standby);
                    tracing::info!("Secours {code} : source {mount} vue, en veille");
                } else if now.since(first_answer) >= self.options.initial_grace {
                    self.try_take_over(turn, now, mount).await?;
                }
            }
            SecoursState::Standby => {
                if !has_source {
                    self.try_take_over(turn, now, mount).await?;
                }
            }
            SecoursState::OnAir => {
                if has_source {
                    self.set_state(SecoursState::Returning);
                    let delay = self.options.return_delay;
                    turn.return_at_utc = now.plus(delay);
                    tracing::info!(
                        "Secours {code} : source {mount} revenue, les auditeurs y retournent ; fin du secours dans {} s",
                        delay.total_seconds()
                    );
                } else {
                    self.top_up(turn);
                }
            }
            SecoursState::Returning => {
                if !has_source {
                    self.set_state(SecoursState::OnAir);
                    tracing::warn!("Secours {code} : source {mount} de nouveau perdue, le secours continue");
                } else if now >= turn.return_at_utc {
                    let fade = self.options.return_fade;
                    if let Some(playout) = self.playout() {
                        playout.fade_out(fade);
                    }
                    turn.fade_end_utc = now.plus(fade);
                    self.set_state(SecoursState::Fading);
                }
            }
            SecoursState::Fading => {
                if now >= turn.fade_end_utc {
                    self.stop_playout(turn).await;
                    self.set_state(SecoursState::Standby);
                    tracing::info!("Secours {code} : retour au silence");
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------ attente

    /// En attente, le secours ne protege personne : sans sortie locale, il n'a meme pas d'encodeur. Le serveur le sait aussi (administration, alerte, metrique), mais un
    /// serveur arrete ne dit plus rien : le journal de ce processus le dit de son cote, une fois par episode.
    fn watch_waiting(&self, turn: &mut Turn, now: DateTime, status: &IcecastStatusSample) {
        let code = &self.shared.info.code;
        if self.state() != SecoursState::Waiting {
            if turn.waiting_warned {
                tracing::info!("Secours {code} : de nouveau une source, en veille");
            }
            turn.waiting_since_utc = None;
            turn.waiting_warned = false;
            return;
        }
        let waited = now.since(*turn.waiting_since_utc.get_or_insert(now));
        if turn.waiting_warned || waited < self.options.waiting_warning {
            return;
        }
        turn.waiting_warned = true;
        tracing::warn!(
            "Secours {code} : sans source depuis {:.0} s : {}. Le secours ne peut pas prendre le relais tant que cela dure : si le serveur s'arrête, les auditeurs n'entendront rien.",
            waited.total_seconds(),
            self.waiting_reason(turn, status)
        );
    }

    fn waiting_reason(&self, turn: &Turn, status: &IcecastStatusSample) -> String {
        match self.primary() {
            None => turn.no_primary_reason.clone().unwrap_or_else(|| {
                let mount = HouseIcecastOptions::mount_for(&self.shared.info.code);
                format!("aucune sortie locale active vers {mount} (désactivée ou supprimée)")
            }),
            Some(p) if !status.reachable() => format!("Icecast {}:{} ne répond pas", p.host, p.port),
            Some(p) => format!("pas de source sur {} et rien à reprendre", p.mount),
        }
    }

    // ------------------------------------------------------------------ prise d'antenne

    async fn try_take_over(&self, turn: &mut Turn, now: DateTime, mount: &str) -> Result<()> {
        let Some(live) = self.fresh_snapshot().await else {
            self.notice(
                turn,
                format!("source {mount} perdue, mais aucun instantane de la base : rien a reprendre"),
            );
            return Ok(());
        };
        // Le studio tient l'antenne : le flux du serveur etait du silence, rien a reprendre. Le bail expire vite si le serveur est mort (il passe par lui) : on regarde a
        // chaque tour.
        if live.studio_holds(now) {
            let holder = live.lock_holder.as_deref().unwrap_or_default();
            self.notice(
                turn,
                format!("source {mount} perdue, mais le studio « {holder} » tient l'antenne : silence"),
            );
            return Ok(());
        }
        let plan = lock(&self.shared.plan).clone();
        if live.lines.is_empty() && plan.as_ref().is_none_or(|plan| plan.hours.is_empty()) {
            self.notice(
                turn,
                format!("source {mount} perdue, playlist vide et aucune heure a venir : silence"),
            );
            return Ok(());
        }
        turn.last_notice = None;
        let playout = self.factory.create_playout(&self.shared.info)?;
        let shared = Arc::clone(&self.shared);
        let listening = playout.line_started().subscribe(move |line| shared.on_line_started(line));
        if let Err(error) = playout.start(&live, plan.as_ref()) {
            playout.line_started().unsubscribe(listening);
            playout.dispose().await;
            return Err(error);
        }
        turn.listening = Some(listening);
        turn.plan_in_playout = plan;
        if let Some(output) = self.output() {
            output.attach(Some(playout.pcm()));
        }
        {
            let mut view = lock(&self.shared.view);
            view.playout = Some(playout);
            view.state = SecoursState::OnAir;
        }
        let line = live.on_air_line().map(|l| format!(" sur « {} - {} »", l.artist, l.title));
        tracing::warn!(
            "Secours {} : source {mount} perdue, le secours prend le relais{} (instantane vieux de {:.1} s)",
            self.shared.info.code,
            line.unwrap_or_default(),
            now.since(live.read_at_utc).total_seconds().max(0.0)
        );
        Ok(())
    }

    /// L'instantane le plus frais possible, sans jamais attendre : la position notee par un arret propre arrive en base dans la seconde, mais la base a pu tomber aussi.
    async fn fresh_snapshot(&self) -> Option<Arc<SecoursLive>> {
        let known = lock(&self.shared.live).clone();
        let Some(refresh) = &self.refresh else { return known };
        let error = match tokio::time::timeout(self.options.loss_refresh_timeout, refresh()).await {
            Ok(Ok(fresh)) => {
                let fresh = Arc::new(fresh);
                self.update_live(Arc::clone(&fresh));
                return Some(fresh);
            }
            Ok(Err(error)) => error.to_string(),
            Err(_) => "A task was canceled.".to_owned(),
        };
        tracing::warn!(
            "Secours {} : base pas lue a la perte de la source ({error}) : dernier instantane",
            self.shared.info.code
        );
        known
    }

    /// Coupure longue : les heures du log lues depuis le debut de la coupure rejoignent la playlist (sans effet si la base est absente, ou sur une heure deja la).
    fn top_up(&self, turn: &mut Turn) {
        let Some(plan) = lock(&self.shared.plan).clone() else { return };
        if turn.plan_in_playout.as_ref().is_some_and(|known| Arc::ptr_eq(known, &plan)) {
            return;
        }
        if let Some(playout) = self.playout() {
            playout.add_hours(&plan.hours);
        }
        turn.plan_in_playout = Some(plan);
    }

    async fn stop_playout(&self, turn: &mut Turn) {
        if let Some(output) = self.output() {
            output.attach(None);
        }
        let playout = lock(&self.shared.view).playout.take();
        if let Some(playout) = playout {
            if let Some(listening) = turn.listening.take() {
                playout.line_started().unsubscribe(listening);
            }
            playout.dispose().await;
        }
    }

    fn notice(&self, turn: &mut Turn, message: String) {
        if turn.last_notice.as_ref() != Some(&message) {
            tracing::warn!("Secours {} : {message}", self.shared.info.code);
            turn.last_notice = Some(message);
        }
    }

    // ------------------------------------------------------------------ encodeur, relais, titre

    async fn reconcile(&self, turn: &mut Turn, live: &SecoursLive, now: DateTime) -> Result<()> {
        self.reconcile_output(turn, live).await?;
        self.reconcile_relays(turn, live).await;
        // Hors coupure, le titre suit la ligne a l'antenne d'apres la base : les auditeurs passes au secours et les relais l'ont deja au bon moment. Pendant une coupure,
        // c'est le moteur.
        let follows = matches!(
            self.state(),
            SecoursState::Waiting | SecoursState::Standby | SecoursState::Returning
        );
        if follows
            && !live.studio_holds(now)
            && let Some(line) = live.on_air_line()
        {
            self.shared.publish_line(line, now);
        }
        Ok(())
    }

    async fn reconcile_output(&self, turn: &mut Turn, live: &SecoursLive) -> Result<()> {
        let code = &self.shared.info.code;
        let mut primary = select_primary(&live.profiles, &live.relays, code, self.options.icecast.as_ref());
        turn.no_primary_reason = None;
        if let Some(p) = primary.filter(|p| !matches!(p.codec, StreamCodec::Mp3 | StreamCodec::Aac)) {
            let output = format!("sortie locale {} en {}", p.mount, codec_name(p));
            self.notice(
                turn,
                format!("{output} : le repli ne prend que MP3 et AAC, pas de secours pour cette station"),
            );
            turn.no_primary_reason = Some(format!("{output}, le repli ne prend que MP3 et AAC"));
            primary = None;
        }
        let output = self.output();
        let Some(primary) = primary else {
            if self.primary().is_none() && output.is_none() {
                return Ok(());
            }
            // Sortie retiree ou desactivee : plus rien a secourir, le silence ne protege plus personne.
            tracing::info!("Secours {code} : plus de sortie locale active, encodeur de secours arrete");
            self.stop_playout(turn).await;
            self.stop_output().await;
            {
                let mut view = lock(&self.shared.view);
                view.primary = None;
                view.state = SecoursState::Waiting;
            }
            turn.first_answer_utc = None;
            return Ok(());
        };
        let set_primary = || lock(&self.shared.view).primary = Some(primary.clone());
        let profile = secours_profile(primary);
        if let Some(output) = output {
            if *output.profile() == profile {
                set_primary();
                return Ok(());
            }
            if !matches!(self.state(), SecoursState::Waiting | SecoursState::Standby) {
                return Ok(()); // pendant une coupure, on ne touche a rien : au retour
            }
        }
        self.stop_output().await;
        set_primary();
        let format = FfmpegStreamEncoder::describe(profile.codec, profile.bitrate_kbps);
        tracing::info!(
            "Secours {code} : encodeur vers {}:{}{}, {format}",
            profile.host,
            profile.port,
            profile.mount
        );
        let output = self.factory.create_output(&self.shared.info, profile);
        if let Err(error) = output.start() {
            output.dispose().await;
            return Err(error);
        }
        let mut titles = lock(&self.shared.titles);
        if let Some(display) = &titles.display {
            output.set_metadata(display);
        }
        titles.output = Some(output);
        Ok(())
    }

    async fn stop_output(&self) {
        let output = lock(&self.shared.titles).output.take();
        if let Some(output) = output {
            output.dispose().await;
        }
    }

    async fn reconcile_relays(&self, turn: &mut Turn, live: &SecoursLive) {
        let code = &self.shared.info.code;
        let mut wanted: IndexMap<i64, (&EncoderProfileDto, String, &str)> = IndexMap::new();
        for target in live.profiles.iter().filter(|p| p.is_enabled) {
            let Some(mount) = live.relays.get(&target.id) else { continue };
            let source = relay_rules::find_source(&live.profiles, mount, target.id);
            let source_is_relayed = source.is_some_and(|s| live.relays.contains_key(&s.id));
            match (relay_rules::refusal(target, source, mount, source_is_relayed), source) {
                (None, Some(source)) => {
                    wanted.insert(target.id, (target, relay_rules::input_url(source), mount));
                }
                (refusal, _) => {
                    // Une seule fois par raison : le refus reste affiche dans le journal sans le noyer.
                    let refusal = refusal.unwrap_or_default();
                    if turn.refusals.insert((target.name.clone(), refusal.clone())) {
                        tracing::error!("Secours {code} : relais « {} » refuse : {refusal}", target.name);
                    }
                }
            }
        }
        let same = |id: &i64, r: &RunningRelay| wanted.get(id).is_some_and(|(target, url, _)| **target == r.target && *url == r.url);
        let to_stop: Vec<RunningRelay> = {
            let mut titles = lock(&self.shared.titles);
            let (kept, stopped): (IndexMap<_, _>, IndexMap<_, _>) =
                std::mem::take(&mut titles.relays).into_iter().partition(|(id, r)| same(id, r));
            titles.relays = kept;
            stopped.into_values().collect()
        };
        for stopped in to_stop {
            tracing::info!("Secours {code} : relais « {} » arrete", stopped.target.name);
            stopped.relay.dispose().await;
        }
        for (id, (target, url, mount)) in wanted {
            if lock(&self.shared.titles).relays.contains_key(&id) {
                continue;
            }
            let relay = self.factory.create_relay(&self.shared.info, target.clone(), &url);
            relay.start();
            {
                let mut titles = lock(&self.shared.titles);
                if let Some(display) = &titles.display {
                    relay.set_metadata(display);
                }
                let target = target.clone();
                titles.relays.insert(id, RunningRelay { target, url, relay });
            }
            tracing::info!("Secours {code} : relais {}", relay_rules::describe(target, mount));
        }
    }

    /// Attend la fin du tour en cours, puis arrete tout. Sans effet la seconde fois.
    pub async fn dispose(&self) {
        let turn = &mut *self.turn.lock().await;
        turn.disposed = true;
        self.stop_playout(turn).await;
        self.stop_output().await;
        let relays = std::mem::take(&mut lock(&self.shared.titles).relays);
        for (_, running) in relays {
            running.relay.dispose().await;
        }
    }
}

impl Shared {
    /// Sur la boucle du moteur.
    fn on_line_started(&self, line: &LineStarted) {
        let (entry, seconds) = (&line.entry, line.position.total_seconds() as i64);
        tracing::info!(
            "Secours {} : a l'antenne « {} - {} » a {}:{:02}",
            self.info.code,
            entry.artist,
            entry.title,
            seconds / 60 % 60,
            seconds % 60
        );
        self.publish_line(entry, self.clock.utc_now());
    }

    fn publish_line(&self, line: &PlaylistEntry, now: DateTime) {
        let plan = lock(&self.plan).clone();
        let default = || NowPlayingOptions {
            default_display: Some(self.info.code.clone()),
            ..Default::default()
        };
        let options = plan.map_or_else(default, |plan| plan.now_playing.clone());
        let duration_ms = line.air_length().total_milliseconds() as i32;
        let started = line.started_at_utc.unwrap_or(now);
        let kind: ItemKind = line.kind;
        let display = now_playing_formatter::display(&options, &self.info.code, kind, &line.artist, &line.title, duration_ms, started);
        let Some(display) = display.filter(|d| !is_blank(Some(d))) else {
            return;
        };
        let mut titles = lock(&self.titles);
        if titles.display.as_ref() == Some(&display) {
            return;
        }
        if let Some(output) = &titles.output {
            output.set_metadata(&display);
        }
        for running in titles.relays.values() {
            running.relay.set_metadata(&display);
        }
        titles.display = Some(display);
    }
}
