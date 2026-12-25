mod calage;
mod display;
pub mod flow;
mod level_history;
pub(super) mod level_text;
mod orders;
mod timeline;

use std::{
    cell::{Cell, RefCell},
    fmt,
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_audio::{AudioError, TimeSpan};
use radio_automation::{
    PlaylistEntry,
    voice_tracking::{VoiceTrackOptions, VoiceTrackPlanResult, VoiceTrackState, voice_track_planner},
};
use radio_client_core::{Error, Result, voice_track_store::VoiceTrackStore, voice_track_studio::VoiceTrackReplayRequest, wav_peak_reader};
use radio_contracts::{VoiceDuckDto, WaveformDto, voice_overlay_rules};
use radio_ui::{
    bindable,
    instruments::{VoiceTrackHandle, VoiceTrackHandleMove},
    model::{Command, Observable},
};

use super::{ItemType, time_text};
use crate::{
    abstractions::{Answer, LocalEvent, Subscription, background},
    services::{ConfirmRequest, DialogService, Tick, UiClock},
    session::{VoiceSessions, VoiceTrackTake},
};
use flow::SpaceAction;
pub use flow::{
    TakeState, VoiceTrackCounterTone, VoiceTrackPlacement, VoiceTrackPrimaryTone, VoiceTrackStepKind, VoiceTrackStepState,
    VoiceTrackStepViewModel,
};
pub use level_history::VoiceLevelHistory;
pub use orders::TakeOrders;
pub use timeline::VoiceTrackTimelineModel;

const REPLAY_LEAD_IN_MS: i32 = 3000;

/// Depose une voix validee ailleurs que dans la playlist d'antenne ; rend la phrase de statut.
pub type VoiceTrackCommit = Rc<dyn Fn(VoiceTrackPlanResult) -> Answer<Result<String>>>;
/// Recoit la voix deposee et sa ligne d'ancrage ; rend la raison quand la playlist la refuse.
pub type VoiceTrackCommitted = Rc<dyn Fn(i64, &VoiceTrackPlanResult) -> std::result::Result<(), String>>;

/// Ce sur quoi la voix se pose : deux elements, le precedent seul, ou le suivant seul.
#[derive(Debug, Clone, Default)]
pub struct VoiceTrackPlace {
    pub previous: Option<PlaylistEntry>,
    pub next: Option<PlaylistEntry>,
    /// Ligne apres laquelle la voix s'insere : A, ou l'element qui precede B ; 0 quand B est en tete.
    pub anchor_entry_id: i64,
    /// Ligne de B, pour inserer avant lui sans ancre.
    pub next_entry_id: Option<i64>,
    pub previous_wave: Option<WaveformDto>,
    pub next_wave: Option<WaveformDto>,
}

/// Forme d'onde d'un voisin, telle que la ligne de temps la dessine.
type Wave = Option<(Rc<[u8]>, i32)>;

pub(super) fn wave(waveform: Option<&WaveformDto>) -> Wave {
    waveform.map(|wave| (Rc::from(wave.peaks.as_slice()), wave.ms_per_column))
}

/// Reperes d'une prise sur l'axe de la ligne de temps (ms depuis le debut de l'ecoute, ou de la prise sans ecoute).
#[derive(Default)]
struct Axis {
    ms: Cell<f64>,
    is_running: Cell<bool>,
    /// Position de A (ms fichier) a l'axe 0 ; `None` s'il n'a pas ete ecoute.
    preview_start_file_ms: Cell<Option<i32>>,
    record_start: Cell<Option<i32>>,
    next_start: Cell<Option<i32>>,
    /// Temps des tics recus pendant un ordre, compte au premier tic qui le suit.
    held_ms: Cell<f64>,
}

impl Axis {
    fn now(&self) -> i32 {
        self.ms.get().round_ties_even() as i32
    }
}

/// Voice track pose entre deux elements, apres le precedent ou avant le suivant : ecoute de la fin de A, prise, depart de B sous la voix, arret, calage, reecoute,
/// validation. La session s'ouvre et s'execute sur son propre fil ; positions et niveaux sont relus a chaque tic de l'horloge de l'interface.
pub struct VoiceTrackViewModel {
    this: Weak<Self>,
    sessions: VoiceSessions,
    store: Arc<dyn VoiceTrackStore>,
    clock: Rc<dyn UiClock>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,
    options: VoiceTrackOptions,
    commit_handler: RefCell<Option<VoiceTrackCommit>>,
    committed: RefCell<Option<VoiceTrackCommitted>>,
    /// La session est finie, validee ou abandonnee.
    pub close_requested: LocalEvent<()>,
    /// Gestes en cours : les touches attendent leur tour.
    pub orders: Rc<TakeOrders>,

    take: RefCell<Option<VoiceTrackTake>>,
    ticks: RefCell<Option<Subscription>>,
    history: RefCell<VoiceLevelHistory>,
    axis: Axis,
    previous: Observable<Option<Rc<PlaylistEntry>>>,
    next: Observable<Option<Rc<PlaylistEntry>>>,
    waves: RefCell<(Wave, Wave)>,
    anchor_entry_id: Observable<i64>,
    next_entry_id: Observable<Option<i64>>,

    pub state: Observable<VoiceTrackState>,
    has_session: Observable<bool>,
    can_replay: Observable<bool>,
    has_replayed: Observable<bool>,
    pub is_replaying: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub is_closed: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    plan: Observable<Option<VoiceTrackPlanResult>>,
    steps: Observable<Vec<Rc<VoiceTrackStepViewModel>>>,

    /// Son du resultat : gain de la voix, baisse de ce qui joue sous elle.
    pub voice_gain_db: Observable<f64>,
    pub duck_db: Observable<f64>,
    pub duck_down_ms: Observable<i32>,
    pub duck_up_ms: Observable<i32>,

    pub previous_remaining_ms: Observable<Option<i32>>,
    pub previous_position_ms: Observable<Option<i32>>,
    pub next_position_ms: Observable<Option<i32>>,
    recording_elapsed: Observable<TimeSpan>,
    pub counter_label: Observable<String>,
    pub counter_text: Observable<String>,
    pub counter_tone: Observable<VoiceTrackCounterTone>,
    /// L'autre valeur, en petit.
    pub counter_secondary_text: Observable<String>,

    pub input_peak_dbfs: Observable<f64>,
    pub gain_reduction_db: Observable<f64>,
    pub gate_open: Observable<bool>,

    pub timeline: Rc<VoiceTrackTimelineModel>,
    /// Comment caler, ou pourquoi un deplacement a ete refuse.
    pub adjust_hint: Observable<String>,

    pub start_preview_command: Command,
    pub start_recording_command: Command,
    pub start_next_command: Command,
    pub stop_command: Command,
    pub advance_command: Command,
    pub abandon_command: Command,
    pub commit_command: Command,
    pub retake_command: Command,
    pub replay_result_command: Command,
    pub nudge_selected_command: Command,
    pub nudge_voice_command: Command,
    pub nudge_next_command: Command,
    pub move_handle_command: Command,
    pub select_handle_command: Command,
}

bindable!(VoiceTrackViewModel {
    fn anchor_entry_id, fn next_entry_id, fn placement, fn has_previous, fn has_next, fn window_title, fn placement_text,
    fn previous_title, fn previous_artist, fn previous_segue_text, fn previous_kind_label, fn previous_kind_brush_key, fn previous_type,
    fn next_title, fn next_artist, fn next_intro_text, fn next_kind_label, fn next_kind_brush_key, fn next_type,
    fn state, fn state_label, fn state_hint, fn is_idle, fn is_previewing, fn is_recording, fn is_done, fn is_cancelled, fn show_primary_button,
    fn show_result_buttons, is_busy, is_closed, status, fn has_status, has_error, fn warnings, fn has_warnings, fn warnings_text,
    fn steps, fn current_step, fn hint_text, fn primary_label, fn primary_tone, is_replaying, fn can_replay, fn replay_label,
    voice_gain_db, fn voice_gain_text, duck_db, fn duck_text, duck_down_ms, duck_up_ms, fn duck_times_text, fn sound_summary, fn min_duck_db,
    fn min_gain_db, fn max_gain_db,
    previous_remaining_ms, fn previous_remaining_text, previous_position_ms, fn previous_position_text, next_position_ms, fn next_position_text,
    fn next_intro_remaining_text, fn recording_elapsed_text, counter_label, counter_text, counter_tone, counter_secondary_text,
    input_peak_dbfs, fn input_level, fn input_level_text, fn is_input_hot, fn mic_zone_label, gain_reduction_db, fn is_compressing,
    fn gain_reduction_text, gate_open, fn gate_label,
    timeline, fn voice_offset_text, fn next_offset_text, adjust_hint, fn calage_handle, fn is_voice_handle_chosen, fn is_next_handle_chosen,
    start_preview_command, start_recording_command, start_next_command, stop_command, advance_command, abandon_command, commit_command,
    retake_command, replay_result_command, nudge_selected_command, nudge_voice_command, nudge_next_command, move_handle_command,
    select_handle_command
});

impl fmt::Debug for VoiceTrackViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceTrackViewModel({:?})", self.state)
    }
}

/// Met fin a une prise, sur son fil. `take_file` : fichier d'une prise finie jamais validee ; la session reelle ne le supprime plus une fois la prise finie.
fn end_take(take: VoiceTrackTake, cancel: bool, take_file: Option<String>) {
    let is_done = take.session.state() == VoiceTrackState::Done;
    if let Some(replay) = &take.replay {
        replay.stop_replay();
    }
    if cancel && take.session.state() != VoiceTrackState::Cancelled {
        take.session.cancel();
    }
    drop(take);
    if let Some(file) = take_file.filter(|_| cancel && is_done) {
        delete_quietly(&file);
    }
}

/// Un fichier encore ouvert reste au nettoyage du dossier.
pub(super) fn delete_quietly(path: &str) {
    if !path.is_empty() {
        let _ = std::fs::remove_file(path);
    }
}

/// Pics du fichier d'une prise, s'il se lit et n'est pas vide de son.
pub(super) fn file_peaks(path: &str, ms_per_column: i32) -> Option<WaveformDto> {
    wav_peak_reader::try_read(Path::new(path), ms_per_column).filter(|wave| !wave.peaks.is_empty() && wave.ms_per_column == ms_per_column)
}

pub(super) fn is_silent(wave: &WaveformDto) -> bool {
    wave.peaks.iter().all(|peak| *peak == 0)
}

pub(super) fn interrupted() -> AudioError {
    AudioError::InvalidOperation("Ordre interrompu.".to_owned())
}

pub(super) const NO_MICROPHONE: &str = "Micro indisponible : choisissez une entrée dans Paramètres › Audio";

impl VoiceTrackViewModel {
    pub const NUDGE_STEP_MS: i32 = 100;

    pub fn new(
        sessions: VoiceSessions,
        store: Arc<dyn VoiceTrackStore>,
        clock: Rc<dyn UiClock>,
        dialogs: Rc<dyn DialogService>,
        station_id: i32,
        options: VoiceTrackOptions,
    ) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| {
            let act = |order: fn(Rc<Self>) -> Answer<()>| Command::new(this, move |vm: &Self| vm.order(order));
            let nudge = |nudge: fn(&Self, i32)| {
                Command::with(this, move |vm: &Self, delta_ms: i32| {
                    vm.order(move |vm| Box::pin(async move { nudge(&vm, delta_ms) }));
                })
            };
            Self {
                this: this.clone(),
                sessions,
                store,
                clock,
                dialogs,
                station_id,
                options,
                commit_handler: RefCell::default(),
                committed: RefCell::default(),
                close_requested: LocalEvent::new(),
                orders: Rc::default(),
                take: RefCell::default(),
                ticks: RefCell::default(),
                history: RefCell::default(),
                axis: Axis::default(),
                previous: Observable::default(),
                next: Observable::default(),
                waves: RefCell::default(),
                anchor_entry_id: Observable::default(),
                next_entry_id: Observable::default(),
                state: Observable::new(VoiceTrackState::Idle),
                has_session: Observable::default(),
                can_replay: Observable::default(),
                has_replayed: Observable::default(),
                is_replaying: Observable::default(),
                is_busy: Observable::default(),
                is_closed: Observable::default(),
                status: Observable::default(),
                has_error: Observable::default(),
                plan: Observable::default(),
                steps: Observable::default(),
                voice_gain_db: Observable::default(),
                duck_db: Observable::new(voice_overlay_rules::DEFAULT_DUCK_DB),
                duck_down_ms: Observable::new(voice_overlay_rules::DEFAULT_DOWN_MS),
                duck_up_ms: Observable::new(voice_overlay_rules::DEFAULT_UP_MS),
                previous_remaining_ms: Observable::default(),
                previous_position_ms: Observable::default(),
                next_position_ms: Observable::default(),
                recording_elapsed: Observable::new(TimeSpan::ZERO),
                counter_label: Observable::default(),
                counter_text: Observable::new("—".to_owned()),
                counter_tone: Observable::default(),
                counter_secondary_text: Observable::default(),
                input_peak_dbfs: Observable::new(f64::NEG_INFINITY),
                gain_reduction_db: Observable::default(),
                gate_open: Observable::default(),
                timeline: Rc::default(),
                adjust_hint: Observable::default(),
                start_preview_command: act(|vm| Box::pin(vm.start_preview())).when(this, Self::can_start_preview),
                start_recording_command: act(|vm| Box::pin(vm.start_recording())).when(this, Self::can_start_recording),
                start_next_command: act(|vm| Box::pin(vm.start_next())).when(this, Self::can_start_next),
                stop_command: act(|vm| Box::pin(vm.stop())).when(this, Self::can_stop),
                advance_command: act(|vm| Box::pin(vm.advance())).when(this, |vm| vm.is_open() && vm.space_action() != SpaceAction::None),
                abandon_command: Command::future(this, |vm: Rc<Self>| vm.abandon()).when(this, Self::can_cancel),
                commit_command: Command::future(this, |vm: Rc<Self>| vm.commit()).when(this, Self::can_commit),
                retake_command: act(|vm| Box::pin(vm.retake())).when(this, Self::can_retake),
                replay_result_command: act(|vm| Box::pin(vm.replay_result())).when(this, Self::can_replay_result),
                nudge_selected_command: nudge(Self::nudge_selected).when(this, Self::can_nudge_selected),
                nudge_voice_command: nudge(Self::nudge_voice).when(this, Self::can_nudge_voice),
                nudge_next_command: nudge(Self::nudge_next).when(this, Self::can_nudge_next),
                move_handle_command: Command::with(this, |vm: &Self, to: Rc<VoiceTrackHandleMove>| {
                    vm.order(move |vm| Box::pin(async move { vm.move_handle(&to) }));
                }),
                select_handle_command: Command::with(this, |vm: &Self, handle: Option<VoiceTrackHandle>| {
                    vm.order(move |vm| Box::pin(async move { vm.select_handle(handle) }));
                }),
            }
        })
    }

    /// Depot vers une heure planifiee, a la place de la playlist d'antenne.
    pub fn set_commit_handler(&self, handler: VoiceTrackCommit) {
        self.commit_handler.replace(Some(handler));
    }

    /// Insertion dans la playlist, une fois la voix deposee.
    pub fn set_committed(&self, committed: VoiceTrackCommitted) {
        self.committed.replace(Some(committed));
    }

    fn order(&self, order: impl FnOnce(Rc<Self>) -> Answer<()> + 'static) {
        let this = self.this.clone();
        self.orders.push(async move {
            if let Some(vm) = this.upgrade() {
                order(vm).await;
            }
        });
    }

    // ---- ouverture

    /// Ouvre une session. Une prise encore ouverte est abandonnee. Erreur sans precedent ni suivant.
    pub async fn open(&self, place: VoiceTrackPlace) -> Result<()> {
        if place.previous.is_none() && place.next.is_none() {
            return Err(Error::InvalidArgument(
                "Un voice track se pose sur au moins un element (precedent ou suivant).".to_owned(),
            ));
        }
        self.drop_take(true);
        self.waves
            .replace((wave(place.previous_wave.as_ref()), wave(place.next_wave.as_ref())));
        self.previous.set(place.previous.map(Rc::new));
        self.next.set(place.next.map(Rc::new));
        self.anchor_entry_id.set(place.anchor_entry_id);
        self.next_entry_id.set(place.next_entry_id);
        self.is_closed.set(false);
        if self.ticks.borrow().is_none() {
            let this = self.this.clone();
            let ticks = self.clock.tick().subscribe(move |tick| {
                if let Some(vm) = this.upgrade() {
                    vm.on_tick(tick);
                }
            });
            self.ticks.replace(Some(ticks));
        }
        self.order(|vm| Box::pin(async move { vm.start_session().await }));
        self.orders.settled().await;
        Ok(())
    }

    async fn start_session(&self) {
        let copy = |entry: &Option<Rc<PlaylistEntry>>| entry.as_deref().cloned();
        let opened = self.sessions.track(self.previous.with(copy), self.next.with(copy)).await;
        self.reset_take();
        match opened {
            Ok(take) => {
                self.can_replay.set(take.replay.is_some());
                self.has_session.set(true);
                let state = take.session.state();
                self.take.replace(Some(take));
                self.state.set(state);
                self.say("");
            }
            Err(error) => {
                self.can_replay.set(false);
                self.has_session.set(false);
                self.state.set(VoiceTrackState::Cancelled);
                self.fail(format!("{NO_MICROPHONE} ({error})."));
            }
        }
        let steps = flow::steps(self.placement(), self.can_replay.get());
        let kinds = |steps: &[Rc<VoiceTrackStepViewModel>]| steps.iter().map(|step| step.kind).collect::<Vec<_>>();
        if self.steps.with(|shown| kinds(shown) != kinds(&steps)) {
            self.steps.set(steps);
        }
        self.refresh();
    }

    fn reset_take(&self) {
        self.plan.set(None);
        self.previous_remaining_ms.set(None);
        self.previous_position_ms.set(None);
        self.next_position_ms.set(None);
        self.recording_elapsed.set(TimeSpan::ZERO);
        self.input_peak_dbfs.set(f64::NEG_INFINITY);
        self.gain_reduction_db.set(0.0);
        self.gate_open.set(false);
        self.is_replaying.set(false);
        self.has_replayed.set(false);
        self.axis.ms.set(0.0);
        self.axis.is_running.set(false);
        self.axis.preview_start_file_ms.set(None);
        self.axis.record_start.set(None);
        self.axis.next_start.set(None);
        self.history.borrow_mut().reset();
        self.adjust_hint.set("");
        self.timeline.selected_handle.set(None);
    }

    /// La prise finit sur son fil, avant l'ouverture de la suivante.
    fn drop_take(&self, cancel: bool) {
        if let Some(take) = self.take.take() {
            let file = self.plan.with(|plan| plan.as_ref().map(|plan| plan.voice_track.file_path.clone()));
            drop(self.sessions.run(move || end_take(take, cancel, file)));
        }
    }

    // ---- conditions

    fn is_free(&self) -> bool {
        !self.is_busy.get() && !self.is_closed.get()
    }

    /// Une session prete a recevoir un geste.
    fn is_open(&self) -> bool {
        self.has_session.get() && self.is_free()
    }

    fn has_result(&self) -> bool {
        self.is_open() && self.is_done() && self.has_plan()
    }

    fn has_plan(&self) -> bool {
        self.plan.with(Option::is_some)
    }

    fn can_start_preview(&self) -> bool {
        self.is_open() && self.is_idle() && self.has_previous()
    }

    fn can_start_recording(&self) -> bool {
        self.is_open() && (self.is_idle() || self.is_previewing())
    }

    fn can_start_next(&self) -> bool {
        self.is_open() && self.state.get() == VoiceTrackState::Recording && self.has_next()
    }

    fn can_stop(&self) -> bool {
        self.is_open() && (self.is_previewing() || self.is_recording())
    }

    fn can_cancel(&self) -> bool {
        self.is_free()
    }

    fn can_commit(&self) -> bool {
        self.has_result()
    }

    fn can_retake(&self) -> bool {
        self.is_free() && (self.has_previous() || self.has_next()) && (self.is_done() || self.is_cancelled())
    }

    fn can_replay_result(&self) -> bool {
        self.has_result() && self.can_replay.get()
    }

    fn space_action(&self) -> SpaceAction {
        flow::space_action(self.state.get(), self.placement(), self.can_replay.get())
    }

    // ---- deroule

    /// Donne un ordre a la session, sur son fil ; rend sa reponse et l'etat ou elle se trouve.
    async fn ask<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&VoiceTrackTake) -> std::result::Result<T, AudioError> + Send + 'static,
    ) -> (std::result::Result<T, AudioError>, VoiceTrackState) {
        let take = self.take.borrow().clone();
        let answer = match take {
            Some(take) => {
                self.sessions
                    .run(move || {
                        let answer = ask(&take);
                        (answer, take.session.state())
                    })
                    .await
            }
            None => None,
        };
        answer.unwrap_or_else(|| (Err(interrupted()), self.state.get()))
    }

    /// Fin d'un geste : la phrase d'erreur s'il a echoue, puis l'etat de la session.
    fn settle<T>(&self, what: &str, answer: std::result::Result<T, AudioError>, state: VoiceTrackState) {
        match answer {
            Ok(_) => self.say(""),
            Err(error) => self.fail(format!("{what} : {error}")),
        }
        self.state.set(state);
        self.refresh();
    }

    async fn start_preview(self: Rc<Self>) {
        let Some(previous) = self.previous.get().filter(|_| self.can_start_preview()) else {
            return;
        };
        let (answer, state) = self
            .ask(|take| take.session.start_preview().map(|()| take.session.previous_position_ms()))
            .await;
        if let Ok(position) = &answer
            && state == VoiceTrackState::Previewing
        {
            self.axis.ms.set(0.0);
            self.axis.is_running.set(true);
            let planned = previous.cue_in_ms().max(previous.next_start_ms() - self.options.preroll_ms.max(0));
            self.axis.preview_start_file_ms.set(Some(position.unwrap_or(planned)));
        }
        self.settle("Écoute impossible", answer, state);
    }

    async fn start_recording(self: Rc<Self>) {
        if !self.can_start_recording() {
            return;
        }
        let is_listening = self.is_previewing();
        let (gain, down_ms) = (level_text::duck_gain(self.duck_db.get()) as f32, self.duck_down_ms.get());
        let (answer, state) = self
            .ask(move |take| {
                take.session.start_recording()?;
                if take.session.state() == VoiceTrackState::Recording {
                    // Au casque comme a l'antenne : A descend sous la voix, B partira baisse.
                    if let Some(monitor) = take.monitor() {
                        monitor.set_next_start_gain(gain);
                        if is_listening && gain < 1.0 {
                            monitor.duck_previous(gain, down_ms);
                        }
                    }
                    // Les cretes accumulees avant la prise ne sont pas de la voix.
                    if let Some(live) = &take.live_wave {
                        live.take_peak();
                    }
                }
                Ok(())
            })
            .await;
        if answer.is_ok() && state == VoiceTrackState::Recording {
            if !self.axis.is_running.replace(true) {
                self.axis.ms.set(0.0);
            }
            self.axis.record_start.set(Some(self.axis.now()));
            self.history.borrow_mut().reset();
        }
        self.settle("Enregistrement impossible", answer, state);
    }

    async fn start_next(self: Rc<Self>) {
        if !self.can_start_next() {
            return;
        }
        let (answer, state) = self.ask(|take| take.session.start_next()).await;
        if answer.is_ok() && state == VoiceTrackState::RecordingWithNext {
            self.axis.next_start.set(Some(self.axis.now()));
        }
        self.settle("Départ du suivant impossible", answer, state);
    }

    /// Pendant l'ecoute, retour au repos sur une session neuve ; pendant la prise, elle se finit et le resultat se cale.
    async fn stop(self: Rc<Self>) {
        if !self.can_stop() {
            return;
        }
        if self.is_previewing() {
            return self.restart("Écoute arrêtée.").await;
        }
        let ms_per_column = self.history.borrow().ms_per_column();
        let (answer, state) = self
            .ask(move |take| {
                let plan = take.session.stop()?;
                let peaks = file_peaks(&plan.voice_track.file_path, ms_per_column);
                Ok((plan, peaks))
            })
            .await;
        let answer = answer.map(|(plan, peaks)| {
            let recording_ms = plan.timeline.recording_duration_ms;
            self.axis.is_running.set(false);
            self.recording_elapsed.set(TimeSpan::from_millis(recording_ms.into()));
            self.plan.set(Some(plan));
            // Un fichier de demonstration ou tronque ne correspond pas a la prise : l'onde dessinee en direct reste.
            if let Some(wave) = peaks.filter(|wave| (wave.duration_ms - recording_ms).abs() <= 500 && !is_silent(wave)) {
                self.history.borrow_mut().replace(wave.peaks);
            }
            self.adjust_hint.set(calage::default_hint());
        });
        self.settle("Arrêt impossible", answer, state);
    }

    async fn restart(&self, done: &str) {
        self.drop_take(true);
        self.start_session().await;
        if !self.has_error.get() {
            self.say(done);
        }
    }

    /// La barre d'espace.
    async fn advance(self: Rc<Self>) {
        match self.space_action() {
            SpaceAction::StartPreview => self.start_preview().await,
            SpaceAction::StartRecording => self.start_recording().await,
            SpaceAction::StartNext => self.start_next().await,
            SpaceAction::Stop => self.stop().await,
            SpaceAction::ToggleReplay => self.replay_result().await,
            SpaceAction::None => {}
        }
    }

    /// Recommence sur les memes elements ; la prise precedente est supprimee.
    async fn retake(self: Rc<Self>) {
        if self.can_retake() {
            self.restart("Nouvelle prise.").await;
        }
    }

    // ---- fin

    /// La question a poser avant d'abandonner ; `None` quand rien n'est perdu.
    pub fn cancel_question(&self) -> Option<ConfirmRequest> {
        const VERB: &str = "Abandonner la prise";
        if self.is_recording() {
            let detail = "La prise s'arrête et son fichier est supprimé ; la playlist ne change pas.";
            return Some(ConfirmRequest::destructive("Abandonner l'enregistrement en cours ?", detail, VERB).or_else("Continuer la prise"));
        }
        (self.is_done() && self.has_plan()).then(|| {
            let detail = format!(
                "La prise de {} n'est pas insérée dans la playlist et son fichier est supprimé.",
                time_text::duration(self.recording_elapsed.get())
            );
            ConfirmRequest::destructive("Abandonner la prise sans la valider ?", detail, VERB).or_else("Revenir à la prise")
        })
    }

    /// Abandonne, apres une question si une prise serait perdue. Jamais pendant un depot, qui lit le fichier de la prise.
    pub async fn abandon(self: Rc<Self>) {
        self.orders.settled().await;
        if let Some(question) = self.cancel_question()
            && !self.dialogs.confirm(question).await
        {
            return;
        }
        self.orders.settled().await;
        if self.can_cancel() {
            self.abandon_now();
        }
    }

    /// Ferme sans question une session ou rien ne serait perdu.
    pub fn close_if_free(&self) {
        if self.can_cancel() && self.cancel_question().is_none() {
            self.abandon_now();
        }
    }

    fn abandon_now(&self) {
        self.drop_take(true);
        self.has_session.set(false);
        self.state.set(VoiceTrackState::Cancelled);
        self.say("Voice track abandonné.");
        self.finish();
    }

    async fn commit(self: Rc<Self>) {
        self.orders.settled().await;
        let Some(raw) = self.plan.get().filter(|_| self.can_commit()) else {
            return;
        };
        let mut plan = voice_track_planner::with_sound(&raw, self.voice_gain_db.get(), self.duck().as_ref());
        self.is_busy.set(true);
        self.stop_replay();
        self.orders.settled().await;
        let handler = self.commit_handler.borrow().clone();
        let done = match handler {
            Some(commit) => commit(plan.clone()).await,
            None => {
                let (store, station, anchor) = (self.store.clone(), self.station_id, self.anchor_entry_id.get());
                let sent = plan.clone();
                let stored = background(async move {
                    let mut plan = sent;
                    let id = store.commit(station, anchor, &mut plan).await?;
                    Ok((id, plan))
                })
                .await;
                stored.map(|(id, stored)| {
                    plan = stored;
                    format!("Voice track validé (n° {id}).")
                })
            }
        };
        self.is_busy.set(false);
        let done = match done {
            Ok(done) => done,
            Err(error) => return self.fail(format!("Échec de la validation : {error}")),
        };
        self.say(&done);
        self.drop_take(false);
        self.has_session.set(false);
        let committed = self.committed.borrow().clone();
        if let Some(Err(refusal)) = committed.map(|committed| committed(self.anchor_entry_id.get(), &plan)) {
            // La voix est deposee mais pas dans la playlist : on le dit, sans permettre de la deposer deux fois.
            self.plan.set(None);
            self.fail(format!(
                "{} mais non inséré dans la playlist : {refusal}",
                done.trim_end_matches('.')
            ));
            return;
        }
        self.finish();
    }

    fn finish(&self) {
        self.is_closed.set(true);
        drop(self.ticks.take());
        self.close_requested.raise(&());
    }

    // ---- reecoute

    /// Rejoue le resultat comme a l'antenne depuis 3 s avant la voix ; un second appel arrete.
    async fn replay_result(self: Rc<Self>) {
        let Some(plan) = self.plan.get().filter(|_| self.can_replay_result()) else {
            return;
        };
        if self.is_replaying.get() {
            self.stop_replay();
            self.say("");
            return self.refresh();
        }
        let sounded = voice_track_planner::with_sound(&plan, self.voice_gain_db.get(), self.duck().as_ref());
        let neighbor = |entry: &Observable<Option<Rc<PlaylistEntry>>>| entry.with(|entry| entry.as_deref().cloned());
        let request = VoiceTrackReplayRequest {
            lead_in_ms: REPLAY_LEAD_IN_MS,
            ..VoiceTrackReplayRequest::new(
                neighbor(&self.previous),
                sounded.previous_cues,
                sounded.voice_track,
                neighbor(&self.next),
            )
        };
        let replay = self.take.borrow().as_ref().and_then(|take| take.replay.clone());
        let Some(replay) = replay else { return };
        match self.sessions.run(move || replay.play_result(&request)).await {
            Some(Ok(())) => {
                self.is_replaying.set(true);
                self.has_replayed.set(true);
                self.say("");
            }
            Some(Err(error)) => self.fail(format!("Réécoute impossible : {error}")),
            None => self.fail(format!("Réécoute impossible : {}", interrupted())),
        }
        self.refresh();
    }

    fn stop_replay(&self) {
        let replay = self.take.borrow().as_ref().and_then(|take| take.replay.clone());
        if let Some(replay) = replay.filter(|_| self.is_replaying.set(false)) {
            let stopped = self.sessions.run(move || replay.stop_replay());
            self.orders.push(async move {
                stopped.await;
            });
        }
    }

    // ---- tic

    fn on_tick(&self, tick: &Tick) {
        let elapsed_ms = tick.delta.total_milliseconds().max(0.0) + self.axis.held_ms.take();
        if self.orders.is_working() {
            // La session est peut-etre occupee pour longtemps : on ne l'interroge pas.
            self.axis.held_ms.set(elapsed_ms);
            return;
        }
        let Some(take) = self.take.borrow().clone().filter(|_| !self.is_closed.get()) else {
            return;
        };
        let session = &take.session;
        self.state.set(session.state());
        let position = session.previous_position_ms();
        self.previous_position_ms.set(position);
        self.previous_remaining_ms.set(match (position, self.previous.get()) {
            (Some(position), Some(previous)) => Some((previous.next_start_ms() - position).max(0)),
            _ => (!self.is_idle()).then_some(0),
        });
        self.next_position_ms.set(session.next_position_ms());
        let (peak, gate) = (session.input_peak_dbfs(), session.gate_open());
        self.input_peak_dbfs.set(peak);
        self.gain_reduction_db.set(session.gain_reduction_db());
        self.gate_open.set(gate);
        if self.axis.is_running.get() {
            self.axis.ms.set(self.axis.ms.get() + elapsed_ms);
        }
        if self.is_recording() {
            self.recording_elapsed.set(session.recording_elapsed());
            let peak = match &take.live_wave {
                Some(live) => live.take_peak(),
                None => VoiceLevelHistory::linear_from_dbfs(peak),
            };
            self.history.borrow_mut().append(elapsed_ms, peak, gate);
        }
        if self.is_done() && take.replay.as_ref().is_some_and(|replay| !replay.is_replaying()) {
            self.is_replaying.set(false);
        }
        self.refresh();
    }

    fn say(&self, status: &str) {
        self.status.set(status);
        self.has_error.set(false);
    }

    fn fail(&self, status: String) {
        self.status.set(status);
        self.has_error.set(true);
    }

    // ---- lecture

    pub fn plan(&self) -> Option<VoiceTrackPlanResult> {
        self.plan.get()
    }

    pub fn steps(&self) -> Vec<Rc<VoiceTrackStepViewModel>> {
        self.steps.get()
    }

    pub fn anchor_entry_id(&self) -> i64 {
        self.anchor_entry_id.get()
    }

    pub fn next_entry_id(&self) -> Option<i64> {
        self.next_entry_id.get()
    }

    /// Baisse appliquee au resultat ; `None` a 0 dB : la fin de A fond alors a son enchainement.
    pub fn duck(&self) -> Option<VoiceDuckDto> {
        let duck_db = self.duck_db.get();
        (!level_text::has_no_duck(duck_db)).then(|| VoiceDuckDto {
            duck_db,
            down_ms: self.duck_down_ms.get(),
            up_ms: self.duck_up_ms.get(),
        })
    }
}

impl Drop for VoiceTrackViewModel {
    /// Le micro se rend sur le fil des prises. Une prise finie que personne n'a validee garde son fichier.
    fn drop(&mut self) {
        if let Some(take) = self.take.take() {
            drop(self.sessions.run(move || {
                if let Some(replay) = &take.replay {
                    replay.stop_replay();
                }
                drop(take);
            }));
        }
    }
}
