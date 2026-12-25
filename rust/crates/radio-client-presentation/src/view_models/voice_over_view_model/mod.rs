mod display;
mod timeline;

use std::{
    cell::{Cell, RefCell},
    fmt,
    path::Path,
    rc::{Rc, Weak},
};

use radio_audio::{AudioError, TimeSpan};
use radio_automation::{
    PlaylistEntry,
    voice_tracking::{VoiceOverlayPlanResult, VoiceOverlaySound, VoiceTrackState, voice_overlay_planner},
};
use radio_client_core::{Result, wav_peak_reader};
use radio_contracts::{VoiceOverlayDto, WaveformDto, voice_overlay_rules};
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::{
    ItemType, item_type, time_text,
    voice_track_view_model::{NO_MICROPHONE, TakeOrders, VoiceLevelHistory, delete_quietly, file_peaks, interrupted, is_silent},
};
use crate::{
    abstractions::{Answer, LocalEvent, Subscription},
    services::{ConfirmRequest, DialogService, Tick, UiClock, wording},
    session::{VoiceOverTake, VoiceSessions},
};
pub use timeline::VoiceOverTimelineModel;

const PREROLL_MS: i32 = 5000;

/// Depose la voix validee et la pose sur l'element ; rend la phrase de statut.
pub type VoiceOverCommit = Rc<dyn Fn(VoiceOverlayPlanResult) -> Answer<Result<String>>>;
/// Retire la voix deja posee ; rend la phrase de statut.
pub type VoiceOverRemove = Rc<dyn Fn() -> Answer<Result<String>>>;
/// Choisit le WAV a importer.
pub type WavPicker = Rc<dyn Fn() -> Answer<Option<String>>>;

/// L'element sur lequel la voix se pose, et celle qui s'y trouve deja.
#[derive(Debug, Clone)]
pub struct VoiceOverPlace {
    /// Son fichier se lit depuis ce poste.
    pub host: PlaylistEntry,
    pub host_wave: Option<WaveformDto>,
    pub existing: Option<VoiceOverlayDto>,
    pub existing_wave: Option<WaveformDto>,
}

impl VoiceOverPlace {
    pub fn on(host: PlaylistEntry) -> Self {
        Self {
            host,
            host_wave: None,
            existing: None,
            existing_wave: None,
        }
    }
}

/// Voice track pose pendant un element, qui baisse sous elle : ecoute depuis 5 s avant l'endroit choisi, prise, calage, reglage de la baisse, reecoute, validation.
/// Un WAV deja monte peut remplacer la prise. Ouvert sur une voix deja posee, il la deplace, la regle ou la retire.
pub struct VoiceOverViewModel {
    this: Weak<Self>,
    sessions: VoiceSessions,
    clock: Rc<dyn UiClock>,
    dialogs: Rc<dyn DialogService>,
    commit_handler: RefCell<Option<VoiceOverCommit>>,
    remove_handler: RefCell<Option<VoiceOverRemove>>,
    pick_wav: RefCell<Option<WavPicker>>,
    /// La session est finie : validee, retiree ou abandonnee.
    pub close_requested: LocalEvent<()>,
    /// Gestes en cours : les touches attendent leur tour.
    pub orders: Rc<TakeOrders>,

    take: RefCell<Option<VoiceOverTake>>,
    ticks: RefCell<Option<Subscription>>,
    history: RefCell<VoiceLevelHistory>,
    host: Observable<Option<Rc<PlaylistEntry>>>,
    existing: RefCell<Option<VoiceOverlayDto>>,
    /// La voix deja posee, telle qu'affichee a l'ouverture.
    opened: RefCell<Option<VoiceOverlayDto>>,
    record_start_axis: Cell<Option<i32>>,
    is_committed: Observable<bool>,
    is_syncing_sound: Cell<bool>,
    /// Le plan vient d'une prise, dont le fichier est a nous, et non d'un fichier importe.
    is_take_recorded: Cell<bool>,
    /// Temps des tics recus pendant un ordre, compte au premier tic qui le suit.
    held_ms: Cell<f64>,

    pub host_title: Observable<String>,
    pub host_artist: Observable<String>,
    pub host_type: Observable<ItemType>,
    pub is_editing: Observable<bool>,
    pub state: Observable<VoiceTrackState>,
    has_session: Observable<bool>,
    can_replay: Observable<bool>,
    host_position_ms: Observable<Option<i32>>,
    host_replay_position_ms: Observable<Option<i32>>,
    recording_elapsed: Observable<TimeSpan>,

    /// Debut de la voix, en ms depuis le debut de l'element.
    pub offset_ms: Observable<i32>,
    pub duck_db: Observable<f64>,
    pub duck_down_ms: Observable<i32>,
    pub duck_up_ms: Observable<i32>,
    pub gain_db: Observable<f64>,
    pub input_peak_dbfs: Observable<f64>,
    pub gain_reduction_db: Observable<f64>,
    pub gate_open: Observable<bool>,

    plan: Observable<Option<VoiceOverlayPlanResult>>,
    pub is_replaying: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub is_closed: Observable<bool>,
    pub timeline: Rc<VoiceOverTimelineModel>,

    pub listen_command: Command,
    pub talk_command: Command,
    pub stop_command: Command,
    pub advance_command: Command,
    pub replay_result_command: Command,
    pub retake_command: Command,
    pub import_file_command: Command,
    pub commit_command: Command,
    pub remove_voice_command: Command,
    pub abandon_command: Command,
    pub nudge_command: Command,
    pub move_voice_command: Command,
}

bindable!(VoiceOverViewModel {
    timeline, host_title, host_artist, host_type, is_editing, fn window_title, fn host_label,
    fn state, fn is_idle, fn is_previewing, fn is_recording, fn is_done, fn is_cancelled, fn show_flow_buttons, fn show_result_buttons, fn show_sound,
    fn state_label, fn state_hint, fn hint_text, fn primary_label, fn primary_tone,
    offset_ms, fn offset_text, fn counter_label, fn counter_text, fn voice_length_text,
    duck_db, duck_down_ms, duck_up_ms, gain_db, fn duck_text, fn down_text, fn up_text, fn gain_text, fn min_duck_db, fn min_gain_db, fn max_gain_db,
    fn max_fade_ms,
    input_peak_dbfs, gain_reduction_db, gate_open, fn input_level_text, fn is_compressing, fn gain_reduction_text, fn gate_label,
    fn has_plan, fn warnings, fn has_warnings, fn warnings_text, is_replaying, fn replay_label, fn can_replay, fn can_remove,
    status, fn has_status, has_error, is_busy, is_closed,
    listen_command, talk_command, stop_command, advance_command, replay_result_command, retake_command, import_file_command, commit_command,
    remove_voice_command, abandon_command, nudge_command, move_voice_command
});

impl fmt::Debug for VoiceOverViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceOverViewModel({:?})", self.state)
    }
}

/// Reponse d'un ordre, et ou il laisse la session.
struct Reply<T> {
    answer: std::result::Result<T, AudioError>,
    state: VoiceTrackState,
    host_position_ms: Option<i32>,
}

fn stop_replay_of(take: &VoiceOverTake) {
    if let Some(replay) = &take.replay {
        replay.stop_replay();
    }
}

impl VoiceOverViewModel {
    pub const NUDGE_STEP_MS: i32 = 100;
    pub const REPLAY_LEAD_IN_MS: i32 = 3000;

    pub fn new(sessions: VoiceSessions, clock: Rc<dyn UiClock>, dialogs: Rc<dyn DialogService>) -> Rc<Self> {
        let vm = Rc::new_cyclic(|this: &Weak<Self>| {
            let act = |order: fn(Rc<Self>) -> Answer<()>| Command::new(this, move |vm: &Self| vm.order(order));
            Self {
                this: this.clone(),
                sessions,
                clock,
                dialogs,
                commit_handler: RefCell::default(),
                remove_handler: RefCell::default(),
                pick_wav: RefCell::default(),
                close_requested: LocalEvent::new(),
                orders: Rc::default(),
                take: RefCell::default(),
                ticks: RefCell::default(),
                history: RefCell::default(),
                host: Observable::default(),
                existing: RefCell::default(),
                opened: RefCell::default(),
                record_start_axis: Cell::default(),
                is_committed: Observable::default(),
                is_syncing_sound: Cell::default(),
                is_take_recorded: Cell::default(),
                held_ms: Cell::default(),
                host_title: Observable::default(),
                host_artist: Observable::default(),
                host_type: Observable::new(ItemType::Music),
                is_editing: Observable::default(),
                state: Observable::new(VoiceTrackState::Idle),
                has_session: Observable::default(),
                can_replay: Observable::default(),
                host_position_ms: Observable::default(),
                host_replay_position_ms: Observable::default(),
                recording_elapsed: Observable::new(TimeSpan::ZERO),
                offset_ms: Observable::default(),
                duck_db: Observable::new(voice_overlay_rules::DEFAULT_DUCK_DB),
                duck_down_ms: Observable::new(voice_overlay_rules::DEFAULT_DOWN_MS),
                duck_up_ms: Observable::new(voice_overlay_rules::DEFAULT_UP_MS),
                gain_db: Observable::default(),
                input_peak_dbfs: Observable::new(f64::NEG_INFINITY),
                gain_reduction_db: Observable::default(),
                gate_open: Observable::default(),
                plan: Observable::default(),
                is_replaying: Observable::default(),
                status: Observable::default(),
                has_error: Observable::default(),
                is_busy: Observable::default(),
                is_closed: Observable::default(),
                timeline: Rc::default(),
                listen_command: act(|vm| Box::pin(vm.listen())).when(this, Self::can_listen),
                talk_command: act(|vm| Box::pin(vm.talk())).when(this, Self::can_talk),
                stop_command: act(|vm| Box::pin(vm.stop())).when(this, Self::can_stop),
                advance_command: act(|vm| Box::pin(vm.advance())).when(this, |vm| {
                    vm.can_talk() || vm.can_stop() || (vm.has_session.get() && vm.can_replay_result())
                }),
                replay_result_command: act(|vm| Box::pin(vm.replay_result())).when(this, Self::can_replay_result),
                retake_command: act(|vm| Box::pin(vm.retake())).when(this, Self::can_retake),
                import_file_command: Command::future(this, |vm: Rc<Self>| vm.import_file()).when(this, Self::can_import),
                commit_command: Command::future(this, |vm: Rc<Self>| vm.commit()).when(this, Self::can_commit),
                remove_voice_command: Command::future(this, |vm: Rc<Self>| vm.remove_voice())
                    .when(this, |vm| vm.is_free() && vm.can_remove()),
                abandon_command: Command::future(this, |vm: Rc<Self>| vm.abandon()).when(this, Self::is_free),
                nudge_command: Command::with(this, |vm: &Self, delta_ms: i32| {
                    vm.order(move |vm| Box::pin(async move { vm.move_offset(vm.offset_ms.get().saturating_add(delta_ms)) }));
                })
                .when(this, Self::can_nudge),
                move_voice_command: Command::with(this, |vm: &Self, axis_ms: i32| {
                    vm.order(move |vm| Box::pin(async move { vm.move_offset(axis_ms) }));
                }),
            }
        });
        vm.duck_db.changed(&vm.this, |vm, _| vm.sound_changed());
        vm.duck_down_ms.changed(&vm.this, |vm, _| vm.sound_changed());
        vm.duck_up_ms.changed(&vm.this, |vm, _| vm.sound_changed());
        vm.gain_db.changed(&vm.this, |vm, _| vm.sound_changed());
        vm
    }

    pub fn set_commit_handler(&self, handler: VoiceOverCommit) {
        self.commit_handler.replace(Some(handler));
    }

    /// Offre le retrait de la voix deja posee. A donner avant l'ouverture.
    pub fn set_remove_handler(&self, handler: VoiceOverRemove) {
        self.remove_handler.replace(Some(handler));
    }

    /// Selecteur de fichier du poste, a la place de celui des dialogues.
    pub fn set_wav_picker(&self, pick: WavPicker) {
        self.pick_wav.replace(Some(pick));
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

    /// Ouvre une session. Le curseur part de la voix deja posee, sinon de la fin d'intro de l'element : on parle sur l'instrumental.
    pub async fn open(&self, place: VoiceOverPlace) {
        self.drop_take(true);
        let host = Rc::new(place.host);
        let existing = place.existing.as_ref().map(voice_overlay_rules::normalize);
        self.host.set(Some(host.clone()));
        self.is_committed.set(false);
        self.is_closed.set(false);
        self.host_title.set(&*host.title);
        self.host_artist.set(&*host.artist);
        self.host_type.set(item_type(host.kind));
        self.is_editing.set(existing.is_some());

        let timeline = &self.timeline;
        let wave = super::voice_track_view_model::wave(place.host_wave.as_ref());
        timeline.host_ms_per_column.set(wave.as_ref().map_or(20, |(_, step)| *step));
        timeline.host_peaks.set(wave.map(|(peaks, _)| peaks));
        timeline.host_cue_in_ms.set(host.cue_in_ms());
        timeline.host_cue_out_ms.set(host.cue_out_ms());
        timeline.host_next_start_ms.set(host.next_start_ms());
        timeline.host_intro_end_ms.set(host.cues.intro_end_ms);
        timeline.host_label.set(wording::type_name(self.host_type.get()));

        self.is_syncing_sound.set(true);
        let sound = existing.as_ref();
        self.duck_db
            .set(sound.map_or(voice_overlay_rules::DEFAULT_DUCK_DB, |voice| voice.duck_db));
        self.duck_down_ms
            .set(sound.map_or(voice_overlay_rules::DEFAULT_DOWN_MS, |voice| voice.duck_down_ms));
        self.duck_up_ms
            .set(sound.map_or(voice_overlay_rules::DEFAULT_UP_MS, |voice| voice.duck_up_ms));
        self.gain_db.set(sound.map_or(0.0, |voice| voice.gain_db));
        self.is_syncing_sound.set(false);
        self.existing.replace(existing.clone());

        self.order(move |vm| Box::pin(async move { vm.start(&host, existing, place.existing_wave).await }));
        self.orders.settled().await;
    }

    async fn start(&self, host: &PlaylistEntry, existing: Option<VoiceOverlayDto>, voice_wave: Option<WaveformDto>) {
        self.plan.set(None);
        self.opened.replace(None);
        self.history.borrow_mut().reset();
        self.start_session(host).await;
        if let Some(voice) = existing {
            let (offset_ms, path) = (voice.offset_ms, voice.file_path.clone());
            let placed = VoiceOverlayPlanResult {
                overlay: voice,
                warnings: Vec::new(),
            };
            let shown = voice_overlay_planner::revise(&placed, host, offset_ms);
            self.opened.replace(Some(shown.overlay.clone()));
            self.adopt(shown);
            let step = self.history.borrow().ms_per_column();
            let peaks = match voice_wave.filter(|wave| !wave.peaks.is_empty() && wave.ms_per_column == step) {
                Some(wave) => Some(wave),
                None => self.sessions.run(move || file_peaks(&path, step)).await.flatten(),
            };
            if let Some(wave) = peaks {
                self.history.borrow_mut().replace(wave.peaks);
            }
            self.state.set(VoiceTrackState::Done);
        } else {
            let (min, max) = voice_overlay_planner::offset_range(host);
            self.offset_ms.set(host.intro_ms().unwrap_or(0).max(0).clamp(min, max));
        }
        if self.ticks.borrow().is_none() {
            let this = self.this.clone();
            let ticks = self.clock.tick().subscribe(move |tick| {
                if let Some(vm) = this.upgrade() {
                    vm.on_tick(tick);
                }
            });
            self.ticks.replace(Some(ticks));
        }
        let voice_ms = self.plan.with(|plan| plan.as_ref().map(|plan| plan.overlay.voice_ms()));
        self.timeline.fit_around(self.offset_ms.get(), voice_ms.unwrap_or(12_000));
        self.refresh_timeline();
    }

    async fn start_session(&self, host: &PlaylistEntry) {
        self.record_start_axis.set(None);
        self.host_position_ms.set(None);
        self.host_replay_position_ms.set(None);
        self.recording_elapsed.set(TimeSpan::ZERO);
        self.is_replaying.set(false);
        self.held_ms.set(0.0);
        match self.sessions.over(host.clone()).await {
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
    }

    /// Fichier d'une prise jamais posee, a supprimer avec elle ; un fichier importe, choisi par l'operateur, ne l'est jamais.
    fn lost_file(&self) -> Option<String> {
        let is_recorded = self.is_take_recorded.replace(false);
        self.plan
            .with(|plan| plan.as_ref().map(|plan| plan.overlay.clone()))
            .filter(|voice| is_recorded && !self.is_committed.get() && voice.media_item_id.is_none())
            .map(|voice| voice.file_path)
    }

    /// La session finit sur son fil, avant l'ouverture de la suivante.
    fn drop_take(&self, cancel: bool) {
        let lost = self.lost_file();
        if let Some(take) = self.take.take() {
            drop(self.sessions.run(move || {
                stop_replay_of(&take);
                if cancel && take.session.state() != VoiceTrackState::Cancelled {
                    take.session.cancel();
                }
                drop(take);
                if let Some(file) = lost {
                    delete_quietly(&file);
                }
            }));
        }
    }

    // ---- conditions

    fn is_free(&self) -> bool {
        !self.is_busy.get() && !self.is_closed.get()
    }

    fn is_open(&self) -> bool {
        self.has_session.get() && self.is_free()
    }

    fn has_host(&self) -> bool {
        self.host.with(Option::is_some)
    }

    fn can_listen(&self) -> bool {
        self.is_open() && self.is_idle()
    }

    fn can_talk(&self) -> bool {
        self.is_open() && (self.is_idle() || self.is_previewing())
    }

    fn can_stop(&self) -> bool {
        self.is_open() && (self.is_previewing() || self.is_recording())
    }

    fn can_replay_result(&self) -> bool {
        self.is_free() && self.is_done() && self.has_plan() && self.can_replay.get()
    }

    fn can_retake(&self) -> bool {
        self.is_free() && self.has_host() && (self.is_done() || self.is_cancelled())
    }

    fn can_import(&self) -> bool {
        self.is_free() && self.has_host() && (self.is_idle() || self.is_done())
    }

    fn can_commit(&self) -> bool {
        self.is_free() && self.is_done() && self.has_plan() && self.commit_handler.borrow().is_some()
    }

    fn can_nudge(&self) -> bool {
        self.is_free() && self.has_host() && !self.is_recording() && !self.is_cancelled()
    }

    // ---- deroule

    /// Donne un ordre a la session, sur son fil.
    async fn ask<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&VoiceOverTake) -> std::result::Result<T, AudioError> + Send + 'static,
    ) -> Reply<T> {
        let take = self.take.borrow().clone();
        let reply = match take {
            Some(take) => {
                self.sessions
                    .run(move || Reply {
                        answer: ask(&take),
                        state: take.session.state(),
                        host_position_ms: take.session.host_position_ms(),
                    })
                    .await
            }
            None => None,
        };
        let reply = reply.unwrap_or_else(|| Reply {
            answer: Err(interrupted()),
            state: self.state.get(),
            host_position_ms: None,
        });
        self.host_position_ms.set(reply.host_position_ms);
        reply
    }

    fn settle<T>(&self, what: &str, reply: Reply<T>) {
        match reply.answer {
            Ok(_) => self.say(""),
            Err(error) => self.fail(format!("{what} : {error}")),
        }
        self.state.set(reply.state);
        self.refresh_timeline();
    }

    async fn listen(self: Rc<Self>) {
        let Some(host) = self.host.get().filter(|_| self.can_listen()) else {
            return;
        };
        let from_ms = host.cue_in_ms() + (self.offset_ms.get() - PREROLL_MS).max(0);
        let reply = self.ask(move |take| take.session.start_preview(from_ms)).await;
        self.settle("Écoute impossible", reply);
    }

    /// Le micro s'ouvre ; l'element ecoute baisse comme il baissera a l'antenne.
    async fn talk(self: Rc<Self>) {
        let Some(host) = self.host.get().filter(|_| self.can_talk()) else {
            return;
        };
        let is_listening = self.is_previewing();
        let sound = self.sound();
        let reply = self
            .ask(move |take| {
                take.session.start_recording(&sound)?;
                if let Some(live) = take
                    .live_wave
                    .as_ref()
                    .filter(|_| take.session.state() == VoiceTrackState::Recording)
                {
                    live.take_peak();
                }
                Ok(())
            })
            .await;
        if reply.answer.is_ok() && reply.state == VoiceTrackState::Recording {
            self.history.borrow_mut().reset();
            self.recording_elapsed.set(TimeSpan::ZERO);
            let heard = reply.host_position_ms.filter(|_| is_listening).map(|at| at - host.cue_in_ms());
            let start = heard.unwrap_or(self.offset_ms.get());
            self.record_start_axis.set(Some(start));
            if is_listening {
                // La voix commence la ou l'element en etait, pas a l'endroit choisi avant l'ecoute.
                self.offset_ms.set(start.max(0));
            }
        }
        self.settle("Enregistrement impossible", reply);
    }

    /// Fin de l'ecoute, ou de la prise.
    async fn stop(self: Rc<Self>) {
        if !self.can_stop() {
            return;
        }
        if self.is_previewing() {
            let reply = self
                .ask(|take| {
                    take.session.stop_preview();
                    Ok(())
                })
                .await;
            self.state.set(reply.state);
            return self.refresh_timeline();
        }
        let (offset_ms, sound, step) = (self.offset_ms.get(), self.sound(), self.history.borrow().ms_per_column());
        let mut reply = self
            .ask(move |take| {
                let plan = take.session.stop(offset_ms, &sound)?;
                let peaks = file_peaks(&plan.overlay.file_path, step);
                Ok((plan, peaks))
            })
            .await;
        if let Ok((plan, peaks)) = &reply.answer {
            let duration_ms = plan.overlay.duration_ms;
            // Un fichier de demonstration ou tronque ne correspond pas a la prise : l'onde dessinee en direct reste.
            let has_live = self.history.borrow().count() > 0;
            if let Some(wave) = peaks
                .as_ref()
                .filter(|wave| !has_live || ((wave.duration_ms - duration_ms).abs() <= 500 && !is_silent(wave)))
            {
                self.history.borrow_mut().replace(wave.peaks.clone());
            }
            self.is_take_recorded.set(true);
            self.adopt(plan.clone());
            self.fit_plan();
            reply.state = VoiceTrackState::Done;
        }
        self.settle("Arrêt impossible", reply);
    }

    /// La barre d'espace.
    async fn advance(self: Rc<Self>) {
        match self.state.get() {
            VoiceTrackState::Idle => self.listen().await,
            VoiceTrackState::Previewing => self.talk().await,
            VoiceTrackState::Recording | VoiceTrackState::RecordingWithNext => self.stop().await,
            VoiceTrackState::Done if self.has_session.get() => self.replay_result().await,
            VoiceTrackState::Done | VoiceTrackState::Cancelled => {}
        }
    }

    async fn replay_result(self: Rc<Self>) {
        let Some((plan, host)) = self.plan.get().zip(self.host.get()).filter(|_| self.can_replay_result()) else {
            return;
        };
        if self.is_replaying.get() {
            self.stop_replay();
            self.say("");
            return self.refresh_timeline();
        }
        let replay = self.take.borrow().as_ref().and_then(|take| take.replay.clone());
        let Some(replay) = replay else { return };
        let host = PlaylistEntry::clone(&host);
        let played = self
            .sessions
            .run(move || {
                let played = replay.play_overlay(&host, &plan.overlay, Self::REPLAY_LEAD_IN_MS);
                played.map(|()| replay.host_replay_position_ms())
            })
            .await;
        match played {
            Some(Ok(position)) => {
                self.host_replay_position_ms.set(position);
                self.is_replaying.set(true);
                self.say("");
            }
            Some(Err(error)) => self.fail(format!("Réécoute impossible : {error}")),
            None => self.fail(format!("Réécoute impossible : {}", interrupted())),
        }
        self.refresh_timeline();
    }

    fn stop_replay(&self) {
        let take = self.take.borrow().clone();
        if self.is_replaying.set(false)
            && let Some(take) = take
        {
            let stopped = self.sessions.run(move || stop_replay_of(&take));
            self.orders.push(async move {
                stopped.await;
            });
        }
    }

    /// Une nouvelle prise au meme endroit ; la voix deja posee n'est touchee qu'a la validation.
    async fn retake(self: Rc<Self>) {
        let Some(host) = self.host.get().filter(|_| self.can_retake()) else {
            return;
        };
        self.drop_take(true);
        self.plan.set(None);
        self.history.borrow_mut().reset();
        self.start_session(&host).await;
        self.refresh_timeline();
        if !self.has_error.get() {
            self.say("Nouvelle prise.");
        }
    }

    // ---- import

    async fn import_file(self: Rc<Self>) {
        let pick = self.pick_wav.borrow().clone();
        let picked = match pick {
            Some(pick) => pick().await,
            None => self.dialogs.pick_file("Fichier WAV|*.wav", None).await,
        };
        if let Some(path) = picked {
            self.import_path(path).await;
        }
    }

    /// Remplace la prise par un WAV deja monte, qui commence a l'endroit choisi.
    pub async fn import_path(&self, path: String) {
        self.order(move |vm| Box::pin(vm.import(path)));
        self.orders.settled().await;
    }

    async fn import(self: Rc<Self>, path: String) {
        let Some(host) = self.host.get().filter(|_| self.can_import()) else {
            return;
        };
        let step = self.history.borrow().ms_per_column();
        let read = {
            let path = path.clone();
            move || {
                let duration_ms = wav_peak_reader::try_read(Path::new(&path), 20)?.duration_ms;
                (duration_ms > 0).then(|| (duration_ms, file_peaks(&path, step)))
            }
        };
        let name = Path::new(&path).file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some((duration_ms, peaks)) = self.sessions.run(read).await.flatten() else {
            return self.fail(format!("Fichier illisible : « {name} » n'est pas un WAV lisible."));
        };
        let title = Path::new(&path).file_stem().map(|stem| stem.to_string_lossy().into_owned());
        let plan = voice_overlay_planner::from_file(&host, &path, duration_ms, self.offset_ms.get(), &self.sound(), title.as_deref());
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => return self.fail(format!("Import impossible : {error}")),
        };
        self.stop_replay();
        if let Some((lost, take)) = self.lost_file().zip(self.take.borrow().clone()) {
            // L'ecoute peut encore tenir le fichier.
            drop(self.sessions.run(move || {
                stop_replay_of(&take);
                delete_quietly(&lost);
            }));
        }
        self.history.borrow_mut().reset();
        if let Some(wave) = peaks {
            self.history.borrow_mut().replace(wave.peaks);
        }
        self.adopt(plan);
        self.fit_plan();
        self.state.set(VoiceTrackState::Done);
        self.say(&format!(
            "Fichier importé : « {name} » ({}).",
            time_text::seconds_ms(duration_ms.into(), 1)
        ));
        self.refresh_timeline();
    }

    // ---- calage et son

    fn adopt(&self, plan: VoiceOverlayPlanResult) {
        self.offset_ms.set(plan.overlay.offset_ms);
        self.plan.set(Some(plan));
    }

    fn fit_plan(&self) {
        if let Some(voice_ms) = self.plan.with(|plan| plan.as_ref().map(|plan| plan.overlay.voice_ms())) {
            self.timeline.fit_around(self.offset_ms.get(), voice_ms);
        }
    }

    fn move_offset(&self, target_ms: i32) {
        let Some(host) = self.host.get().filter(|_| self.can_nudge()) else {
            return;
        };
        let (min, max) = voice_overlay_planner::offset_range(&host);
        match self.plan.get() {
            Some(plan) => self.adopt(voice_overlay_planner::revise(&plan, &host, target_ms)),
            None => {
                self.offset_ms.set(target_ms.clamp(min, max));
            }
        }
        if target_ms < min {
            self.say("La voix ne peut pas commencer avant l'élément.");
        } else if target_ms > max {
            self.say("La voix ne peut pas commencer après le départ du suivant.");
        } else if !self.has_error.get() {
            self.say("");
        }
        self.refresh_timeline();
    }

    pub fn sound(&self) -> VoiceOverlaySound {
        VoiceOverlaySound {
            duck_db: self.duck_db.get(),
            duck_down_ms: self.duck_down_ms.get(),
            duck_up_ms: self.duck_up_ms.get(),
            gain_db: self.gain_db.get(),
        }
    }

    /// Un reglage change le plan sans le deplacer ; une reecoute ne joue jamais d'anciens reglages.
    fn sound_changed(&self) {
        if self.is_syncing_sound.get() {
            return;
        }
        if let Some(plan) = self.plan.get() {
            self.plan.set(Some(VoiceOverlayPlanResult {
                overlay: voice_overlay_planner::with_sound(&plan.overlay, &self.sound()),
                ..plan
            }));
        }
        self.stop_replay();
        self.refresh_timeline();
    }

    // ---- fin

    async fn commit(self: Rc<Self>) {
        self.orders.settled().await;
        let handler = self.commit_handler.borrow().clone();
        let Some((plan, commit)) = self.plan.get().zip(handler).filter(|_| self.can_commit()) else {
            return;
        };
        self.is_busy.set(true);
        self.stop_replay();
        self.orders.settled().await;
        let done = commit(plan).await;
        self.is_busy.set(false);
        self.conclude("Échec de la validation", done);
    }

    async fn remove_voice(self: Rc<Self>) {
        let handler = self.remove_handler.borrow().clone();
        let Some(remove) = handler else { return };
        let voice_ms = self.existing.borrow().as_ref().map_or(0, VoiceOverlayDto::voice_ms);
        let question = ConfirmRequest::destructive(
            format!("Retirer la voix posée pendant « {} » ?", self.host_title.get()),
            format!(
                "La voix de {} ne passera plus sur cet élément ; son fichier reste dans la médiathèque.",
                time_text::duration_ms(voice_ms.into())
            ),
            "Retirer la voix",
        );
        if !self.dialogs.confirm(question.or_else("Garder la voix")).await {
            return;
        }
        self.orders.settled().await;
        if !self.is_free() {
            return;
        }
        self.is_busy.set(true);
        let done = remove().await;
        self.is_busy.set(false);
        self.conclude("Retrait impossible", done);
    }

    fn conclude(&self, what: &str, done: Result<String>) {
        match done {
            Ok(done) => {
                self.is_committed.set(true);
                self.say(&done);
                self.finish();
            }
            Err(error) => self.fail(format!("{what} : {error}")),
        }
    }

    /// La question a poser avant d'abandonner ; `None` quand rien n'est perdu.
    pub fn cancel_question(&self) -> Option<ConfirmRequest> {
        if self.is_recording() {
            let detail = "La prise s'arrête et son fichier est supprimé ; rien n'est posé sur l'élément.";
            return Some(
                ConfirmRequest::destructive("Abandonner l'enregistrement en cours ?", detail, "Abandonner la prise")
                    .or_else("Continuer la prise"),
            );
        }
        self.has_new_voice().then(|| {
            ConfirmRequest::destructive(
                "Abandonner la voix sans la poser ?",
                "La voix n'est pas posée sur l'élément.",
                "Abandonner la voix",
            )
            .or_else("Revenir à la voix")
        })
    }

    /// Question avant de fermer le poste : celle de l'abandon, ou les reglages changes d'une voix deja posee.
    pub fn close_question(&self) -> Option<ConfirmRequest> {
        self.cancel_question().or_else(|| {
            self.has_changed_voice().then(|| {
                ConfirmRequest::destructive(
                    "Fermer sans enregistrer les réglages de la voix ?",
                    "La voix reste posée comme elle l'était avant ces réglages.",
                    "Fermer sans enregistrer",
                )
                .or_else("Continuer l'édition")
            })
        })
    }

    fn has_changed_voice(&self) -> bool {
        let is_changed = |plan: &VoiceOverlayPlanResult| {
            plan.overlay.media_item_id.is_some() && self.opened.borrow().as_ref().is_some_and(|opened| *opened != plan.overlay)
        };
        self.is_done() && !self.is_committed.get() && self.plan.with(|plan| plan.as_ref().is_some_and(is_changed))
    }

    /// Une voix prete, prise ou importee, n'est pas encore posee.
    pub fn has_new_voice(&self) -> bool {
        self.is_done()
            && !self.is_committed.get()
            && self
                .plan
                .with(|plan| plan.as_ref().is_some_and(|plan| plan.overlay.media_item_id.is_none()))
    }

    async fn abandon(self: Rc<Self>) {
        self.orders.settled().await;
        if let Some(question) = self.cancel_question()
            && !self.dialogs.confirm(question).await
        {
            return;
        }
        self.orders.settled().await;
        if self.is_free() {
            self.abandon_now();
        }
    }

    /// Ferme sans question une session ou rien ne serait perdu.
    pub fn close_if_free(&self) {
        if self.is_free() && self.cancel_question().is_none() {
            self.abandon_now();
        }
    }

    fn abandon_now(&self) {
        self.drop_take(true);
        self.state.set(VoiceTrackState::Cancelled);
        self.say("Voice track abandonné.");
        self.finish();
    }

    fn finish(&self) {
        self.is_closed.set(true);
        self.is_replaying.set(false);
        self.drop_take(!self.is_committed.get());
        self.has_session.set(false);
        drop(self.ticks.take());
        self.close_requested.raise(&());
    }

    // ---- tic

    fn on_tick(&self, tick: &Tick) {
        let elapsed_ms = tick.delta.total_milliseconds().max(0.0) + self.held_ms.take();
        if self.orders.is_working() {
            // La session est peut-etre occupee pour longtemps : on ne l'interroge pas.
            self.held_ms.set(elapsed_ms);
            return;
        }
        if self.is_closed.get() {
            return;
        }
        let take = self.take.borrow().clone();
        if let Some(take) = &take {
            let session = &take.session;
            if !self.is_done() {
                self.state.set(session.state());
            }
            let (peak, gate) = (session.input_peak_dbfs(), session.gate_open());
            self.input_peak_dbfs.set(peak);
            self.gain_reduction_db.set(session.gain_reduction_db());
            self.gate_open.set(gate);
            self.host_position_ms.set(session.host_position_ms());
            if self.is_recording() {
                self.recording_elapsed.set(session.recording_elapsed());
                let peak = match &take.live_wave {
                    Some(live) => live.take_peak(),
                    None => VoiceLevelHistory::linear_from_dbfs(peak),
                };
                self.history.borrow_mut().append(elapsed_ms, peak, gate);
            }
            if self.is_replaying.get()
                && let Some(replay) = &take.replay
            {
                self.is_replaying.set(replay.is_replaying());
                self.host_replay_position_ms.set(replay.host_replay_position_ms());
            }
        }
        self.refresh_timeline();
    }

    fn say(&self, status: &str) {
        self.status.set(status);
        self.has_error.set(false);
    }

    fn fail(&self, status: String) {
        self.status.set(status);
        self.has_error.set(true);
    }

    pub fn plan(&self) -> Option<VoiceOverlayPlanResult> {
        self.plan.get()
    }
}

impl Drop for VoiceOverViewModel {
    /// Le micro se rend sur le fil des prises. Une prise finie que personne n'a validee garde son fichier.
    fn drop(&mut self) {
        if let Some(take) = self.take.take() {
            drop(self.sessions.run(move || {
                stop_replay_of(&take);
                drop(take);
            }));
        }
    }
}
