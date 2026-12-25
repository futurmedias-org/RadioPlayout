mod entries;
mod recorder;
mod slots;

use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
};

use radio_client_core::{Error, Result};
use radio_contracts::VoiceOverlayDto;
use radio_ui::{
    bindable,
    instruments::VoiceTrackHandle,
    model::{Command, Observable, ToValue, Watch, watch},
};

use super::{EditorScreenViewModel, editor_screen::Origin};
use crate::{
    abstractions::{Answer, FilePickerService, Keep, LocalEvent, background, start},
    local_time::machine_zone,
    programming::{LogVoiceTrackFactory, OverlayDeposit, ProgrammingScreenViewModel, VoiceSlotRecording, VoiceTrackChain},
    services::{ConfirmRequest, UiClock, answered},
    session::{StationSession, VoiceSessions},
    shell::{
        Screen, ScreenSite, ScreenViewModel, ShellViewModel,
        screen_keys::{gesture, is, nudge_ms, press},
    },
    shortcuts::{KeyChord, KeyModifiers, KeyUse, ShortcutScope, shortcut_catalog},
    view_models::{
        LogVoicePlacement, LogVoiceTrackRequest, PlaylistItemViewModel, VoiceOverPlace, VoiceOverViewModel, VoiceTrackPlace,
        VoiceTrackReply, VoiceTrackViewModel, voice_overlay_text, voice_track_view_model::TakeOrders,
    },
};

type Line = Rc<PlaylistItemViewModel>;

/// Ce que demande la fermeture d'une prise, dans une suite de voix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CloseIntent {
    #[default]
    None,
    Skip,
    Stop,
}

/// Ecran « Voice track », dans ses deux modes : une voix entre deux elements, ou posee pendant un element. Une prise a la fois : une nouvelle demande ramene
/// l'ecran sur la prise en cours. Le rail ecrit « REC » pendant la prise, « ● » quand elle attend sa validation.
pub struct VoiceTrackScreenViewModel {
    base: Rc<EditorScreenViewModel>,
    this: Weak<Self>,
    session: Rc<StationSession>,
    clock: Rc<dyn UiClock>,
    files: Option<Rc<dyn FilePickerService>>,
    /// Prises simulees d'un poste sans studio.
    demo: RefCell<Option<VoiceSessions>>,
    pub track: Observable<Option<Rc<VoiceTrackViewModel>>>,
    pub over: Observable<Option<Rc<VoiceOverViewModel>>>,
    /// Suites de la prise ouverte.
    followed: Keep,
    /// Touches frappees pendant qu'un geste precedent s'execute.
    typed: Rc<TakeOrders>,
    pub is_opening: Observable<bool>,
    /// Aucun micro utilisable : l'ecran l'ecrit en permanence.
    pub is_simulated: Observable<bool>,
    /// Ce que la voix ouverte remplit ; vide hors emplacement.
    pub slot_text: Observable<String>,
    /// Suite de voix en cours.
    pub chain: Observable<Option<Rc<VoiceTrackChain>>>,
    recording: RefCell<Option<VoiceSlotRecording>>,
    /// La voix de l'emplacement vient d'etre validee.
    is_slot_done: Cell<bool>,
    intent: Cell<CloseIntent>,
    badge_watch: RefCell<Option<Watch>>,
    pub skip_in_chain_command: Command,
    pub stop_chain_command: Command,
}

bindable!(VoiceTrackScreenViewModel: ScreenViewModel {
    track, over, is_opening, is_simulated, fn is_between, fn is_over, fn has_content, fn is_empty, fn keys_of_mode, fn simulated_text, fn is_busy_with_take,
    slot_text, fn has_slot, chain, fn has_chain, fn chain_text, skip_in_chain_command, stop_chain_command, ..base
});

impl fmt::Debug for VoiceTrackScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VoiceTrackScreenViewModel")
    }
}

impl VoiceTrackScreenViewModel {
    pub fn new(site: &ScreenSite) -> Rc<Self> {
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: EditorScreenViewModel::new(site, "voicetrack", "Voice track", "Icon.mic", ShortcutScope::VoiceTrack),
            this: this.clone(),
            session: site.session.clone(),
            clock: site.clock.clone(),
            files: site.files.clone(),
            demo: RefCell::default(),
            track: Observable::default(),
            over: Observable::default(),
            followed: Keep::default(),
            typed: Rc::default(),
            is_opening: Observable::default(),
            is_simulated: Observable::default(),
            slot_text: Observable::default(),
            chain: Observable::default(),
            recording: RefCell::default(),
            is_slot_done: Cell::default(),
            intent: Cell::default(),
            badge_watch: RefCell::default(),
            skip_in_chain_command: Command::future(this, |screen: Rc<Self>| screen.close_take(CloseIntent::Skip))
                .when(this, Self::can_skip_in_chain),
            stop_chain_command: Command::future(this, |screen: Rc<Self>| screen.close_take(CloseIntent::Stop)).when(this, Self::has_chain),
        });
        let (read, shown) = (screen.this.clone(), screen.this.clone());
        screen.badge_watch.replace(Some(watch(
            move || read.upgrade().map(|screen| screen.badge()),
            move |badge| {
                if let Some((screen, (text, tone))) = shown.upgrade().zip(badge.as_ref()) {
                    screen.base.badge(text, tone);
                }
            },
        )));
        screen
    }

    pub fn screen(&self) -> &EditorScreenViewModel {
        &self.base
    }

    pub fn is_between(&self) -> bool {
        self.track.with(Option::is_some)
    }

    pub fn is_over(&self) -> bool {
        self.over.with(Option::is_some)
    }

    /// Ce que la fermeture du poste ferait perdre : une prise en cours ou pas encore validee, une voix posee dont les reglages ont change.
    fn close_question(&self) -> Option<ConfirmRequest> {
        match (self.track.get(), self.over.get()) {
            (Some(track), _) => track.cancel_question(),
            (None, Some(over)) => over.close_question(),
            (None, None) => None,
        }
    }

    pub fn has_content(&self) -> bool {
        self.is_between() || self.is_over()
    }

    pub fn is_empty(&self) -> bool {
        !self.has_content()
    }

    /// Touches du mode ouvert, dans l'aide F1.
    pub fn keys_of_mode(&self) -> Vec<Rc<KeyUse>> {
        if self.is_over() {
            shortcut_catalog::keys_in(ShortcutScope::VoiceOver)
        } else {
            self.base.keys.clone()
        }
    }

    pub fn simulated_text(&self) -> &'static str {
        "PRISE SIMULÉE : aucun micro sur ce poste (démonstration) ; le déroulé, la ligne de temps et la validation sont réels."
    }

    /// Une prise est en cours ou attend : une nouvelle demande ne l'ecrase pas.
    pub fn is_busy_with_take(&self) -> bool {
        let track = self.track.get().filter(|track| !track.is_closed.get());
        let over = self.over.get().filter(|over| !over.is_closed.get());
        track.is_some_and(|track| track.is_recording() || track.is_previewing() || track.is_done())
            || over.is_some_and(|over| over.is_recording() || over.is_previewing() || over.has_new_voice())
    }

    fn is_taken(&self) -> bool {
        self.is_busy_with_take() || self.is_opening.get()
    }

    /// Dans une suite sans prise en attente, le nombre de voix restantes.
    fn badge(&self) -> (String, &'static str) {
        let (track, over) = (self.track.get(), self.over.get());
        if track.as_ref().is_some_and(|track| track.is_recording()) || over.as_ref().is_some_and(|over| over.is_recording()) {
            return ("REC".to_owned(), "onair");
        }
        let has_take = track.is_some_and(|track| track.is_done() && !track.is_closed.get() && track.plan().is_some());
        let has_voice = over.is_some_and(|over| !over.is_closed.get() && over.has_new_voice());
        let text = if has_take || has_voice {
            "●".to_owned()
        } else {
            let remaining = self.chain.get().map_or(0, |chain| chain.remaining());
            if remaining > 0 { remaining.to_string() } else { String::new() }
        };
        (text, "warning")
    }

    // ---- ouverture

    fn sessions(&self) -> VoiceSessions {
        match self.session.studio() {
            Some(studio) => studio.sessions(),
            None => self.demo.borrow_mut().get_or_insert_with(VoiceSessions::demo).clone(),
        }
    }

    fn new_track(&self) -> Rc<VoiceTrackViewModel> {
        VoiceTrackViewModel::new(
            self.sessions(),
            self.session.voice_tracks.clone(),
            self.clock.clone(),
            self.base.dialogs.clone(),
            self.session.station_id,
            Default::default(),
        )
    }

    async fn show_track(&self, track: Rc<VoiceTrackViewModel>, place: VoiceTrackPlace) -> Result<()> {
        track.open(place).await?;
        self.follow(&track.close_requested);
        self.show_simulated();
        self.track.set(Some(track));
        Ok(())
    }

    async fn show_over(&self, over: Rc<VoiceOverViewModel>, place: VoiceOverPlace) {
        if let Some(files) = &self.files {
            let files = files.clone();
            over.set_wav_picker(Rc::new(move || {
                let picked = files.pick_file("Importer un fichier WAV (voix déjà montée)", &["*.wav"], None);
                Box::pin(async move { picked.await.map(|path| path.to_string_lossy().into_owned()) })
            }));
        }
        over.open(place).await;
        self.follow(&over.close_requested);
        self.show_simulated();
        self.over.set(Some(over));
    }

    fn follow(&self, close_requested: &LocalEvent<()>) {
        let this = self.this.clone();
        self.followed.add(close_requested.subscribe(move |()| {
            if let Some(screen) = this.upgrade() {
                screen.take_closed();
            }
        }));
    }

    fn show_simulated(&self) {
        self.is_simulated
            .set(self.session.studio().is_none_or(|studio| studio.last_session_simulated()));
    }

    /// Voix entre deux lignes de la playlist, apres la premiere seule ou avant la seconde seule. Faux si une prise est deja en cours.
    pub async fn open_between(&self, previous: Option<Line>, next: Option<Line>, origin: Origin) -> bool {
        if (previous.is_none() && next.is_none()) || self.is_taken() {
            return false;
        }
        self.leave_slot_mode();
        self.is_opening.set(true);
        self.base.set_return(origin);
        let mut place = VoiceTrackPlace::default();
        if let Some(line) = &previous {
            let (entry, wave) = self.playlist_entry(line).await;
            (place.previous, place.previous_wave) = (Some(entry), wave);
        }
        if let Some(line) = &next {
            let (entry, wave) = self.playlist_entry(line).await;
            (place.next, place.next_wave) = (Some(entry), wave);
        }
        self.release();
        let main = &self.session.main;
        place.anchor_entry_id = main.voice_track_anchor_id(previous.as_ref(), next.as_ref());
        place.next_entry_id = next.as_ref().map(|line| line.id);
        let track = self.new_track();
        let (main, next_id) = (main.clone(), place.next_entry_id);
        track.set_committed(Rc::new(move |anchor, plan| {
            main.insert_voice_track(anchor, next_id, plan).map(drop)
        }));
        let opened = self.show_track(track, place).await;
        self.is_opening.set(false);
        if let Err(error) = &opened {
            self.session.main.last_info.set(format!("Voice track impossible : {error}"));
        }
        opened.is_ok()
    }

    /// Voix posee pendant une ligne de la playlist, ou modification de celle qui s'y trouve.
    pub async fn open_over(&self, host: Line, origin: Origin) -> bool {
        if self.is_taken() {
            return false;
        }
        self.leave_slot_mode();
        self.is_opening.set(true);
        self.base.set_return(origin);
        let (entry, host_wave) = self.playlist_entry(&host).await;
        let (existing, existing_wave) = self.placed_voice(host.overlay.get()).await;
        self.release();
        let over = VoiceOverViewModel::new(self.sessions(), self.clock.clone(), self.base.dialogs.clone());
        if existing.is_some() {
            let (main, host) = (self.session.main.clone(), host.clone());
            over.set_remove_handler(Rc::new(move || {
                let (main, host) = (main.clone(), host.clone());
                Box::pin(async move {
                    match main.apply_line_overlay(host.id, None, None).await {
                        Some(refusal) => Err(Error::InvalidOperation(refusal)),
                        None => Ok(format!("Voix retirée de {}.", host.item_quoted())),
                    }
                })
            }));
        }
        let (session, deposit) = (self.session.clone(), Rc::<OverlayDeposit>::default());
        over.set_commit_handler(Rc::new(move |plan| {
            let (session, host, deposit) = (session.clone(), host.clone(), deposit.clone());
            Box::pin(async move { place_over(&session, &host, plan.overlay, &deposit).await })
        }));
        self.show_over(
            over,
            VoiceOverPlace {
                host: entry,
                host_wave,
                existing,
                existing_wave,
            },
        )
        .await;
        self.is_opening.set(false);
        true
    }

    fn log_factory(&self) -> Rc<LogVoiceTrackFactory> {
        let session = &self.session;
        LogVoiceTrackFactory::new(
            session.station_id,
            machine_zone(),
            session.log.clone(),
            session.voice_tracks.clone(),
        )
    }

    /// Voix libre d'une heure planifiee : avant ou apres une ligne, ou pendant elle. L'heure modifiee part a `applied`.
    pub async fn open_log(&self, request: LogVoiceTrackRequest, reply: VoiceTrackReply, origin: Origin) -> bool {
        if self.is_taken() {
            return false;
        }
        self.leave_slot_mode();
        self.is_opening.set(true);
        let opened = if request.placement == LogVoicePlacement::Over {
            self.open_log_over(request, &reply, origin).await;
            Ok(())
        } else {
            self.open_log_track(request, &reply, origin).await
        };
        self.is_opening.set(false);
        if let Err(error) = &opened {
            (reply.failed)(&error.to_string());
        }
        opened.is_ok()
    }

    async fn open_log_track(&self, request: LogVoiceTrackRequest, reply: &VoiceTrackReply, origin: Origin) -> Result<()> {
        let is_before = request.placement == LogVoicePlacement::Before;
        let (entry, wave) = self.log_entry(&request.line).await;
        self.release();
        self.base.set_return(origin);
        let line = request.line.id;
        let place = if is_before {
            VoiceTrackPlace {
                next: Some(entry),
                next_wave: wave,
                anchor_entry_id: line,
                next_entry_id: Some(line),
                ..VoiceTrackPlace::default()
            }
        } else {
            VoiceTrackPlace {
                previous: Some(entry),
                previous_wave: wave,
                anchor_entry_id: line,
                ..VoiceTrackPlace::default()
            }
        };
        let track = self.new_track();
        let (factory, request, applied) = (self.log_factory(), Rc::new(request), reply.applied.clone());
        track.set_commit_handler(Rc::new(move |plan| {
            let (factory, request, applied) = (factory.clone(), request.clone(), applied.clone());
            Box::pin(async move {
                let (hour, message) = factory.commit_free(&request, plan).await?;
                applied(hour, &message);
                Ok(message)
            })
        }));
        self.show_track(track, place).await
    }

    async fn open_log_over(&self, request: LogVoiceTrackRequest, reply: &VoiceTrackReply, origin: Origin) {
        let line = Rc::new(request.line);
        let (entry, host_wave) = self.log_entry(&line).await;
        let (existing, existing_wave) = self.placed_voice(line.overlay.clone()).await;
        self.release();
        self.base.set_return(origin);
        let over = VoiceOverViewModel::new(self.sessions(), self.clock.clone(), self.base.dialogs.clone());
        let factory = self.log_factory();
        if existing.is_some() {
            let (factory, line, applied) = (factory.clone(), line.clone(), reply.applied.clone());
            over.set_remove_handler(Rc::new(move || {
                let (factory, line, applied) = (factory.clone(), line.clone(), applied.clone());
                Box::pin(async move {
                    let (hour, message) = factory.remove_overlay(&line).await?;
                    applied(hour, &message);
                    Ok(message)
                })
            }));
        }
        let (applied, deposit) = (reply.applied.clone(), Rc::<OverlayDeposit>::default());
        over.set_commit_handler(Rc::new(move |plan| {
            let (factory, line, applied, deposit) = (factory.clone(), line.clone(), applied.clone(), deposit.clone());
            Box::pin(async move {
                let (hour, message) = factory.commit_overlay(&line, plan.overlay, &deposit).await?;
                applied(hour, &message);
                Ok(message)
            })
        }));
        let place = VoiceOverPlace {
            host: entry,
            host_wave,
            existing,
            existing_wave,
        };
        self.show_over(over, place).await;
    }

    /// Lache la prise ouverte : jamais appele quand une prise serait perdue.
    fn release(&self) {
        self.followed.clear();
        let (track, over) = (self.track.get(), self.over.get());
        self.track.set(None);
        self.over.set(None);
        self.is_simulated.set(false);
        if let Some(track) = track {
            track.close_if_free();
        }
        if let Some(over) = over {
            over.close_if_free();
        }
    }

    // ---- clavier

    /// Fait le geste apres ceux qui le precedent : F12 frappe pendant que le micro s'ouvre arrete bien la prise.
    fn type_on<V: 'static>(&self, vm: Rc<V>, orders: Rc<TakeOrders>, press: impl FnOnce(&V) + 'static) -> bool {
        self.typed.push(async move {
            orders.settled().await;
            press(&vm);
        });
        true
    }

    fn track_key(&self, track: Rc<VoiceTrackViewModel>, chord: &KeyChord) -> bool {
        let orders = track.orders.clone();
        if let Some(delta) = nudge_ms(chord, VoiceTrackViewModel::NUDGE_STEP_MS) {
            return self.type_on(track, orders, move |track| {
                track.nudge_selected_command.execute(&delta.to_value());
            });
        }
        if is(chord, "F12", KeyModifiers::NONE) {
            return self.type_on(track, orders, |track| {
                press(&track.stop_command);
            });
        }
        let Some(gesture) = gesture(chord) else { return false };
        let command: fn(&VoiceTrackViewModel) -> &Command = match gesture.as_str() {
            "Space" => |track| &track.advance_command,
            "P" => |track| &track.start_preview_command,
            "M" => |track| &track.start_recording_command,
            "Back" => |track| &track.retake_command,
            "Ctrl+S" => |track| &track.commit_command,
            "Escape" => |track| &track.abandon_command,
            digit => {
                let handle = match digit {
                    "1" => VoiceTrackHandle::Voice,
                    "2" => VoiceTrackHandle::Next,
                    _ => return false,
                };
                return self.type_on(track, orders, move |track| {
                    track.select_handle_command.execute(&handle.to_value());
                });
            }
        };
        self.type_on(track, orders, move |track| {
            press(command(track));
        })
    }

    fn over_key(&self, over: Rc<VoiceOverViewModel>, chord: &KeyChord) -> bool {
        let orders = over.orders.clone();
        if let Some(delta) = nudge_ms(chord, VoiceOverViewModel::NUDGE_STEP_MS) {
            return self.type_on(over, orders, move |over| {
                over.nudge_command.execute(&delta.to_value());
            });
        }
        if is(chord, "F12", KeyModifiers::NONE) {
            return self.type_on(over, orders, |over| {
                press(&over.stop_command);
            });
        }
        let Some(gesture) = gesture(chord) else { return false };
        let command: fn(&VoiceOverViewModel) -> &Command = match gesture.as_str() {
            "Space" => |over| &over.advance_command,
            "P" => |over| &over.listen_command,
            "M" => |over| &over.talk_command,
            "Back" => |over| &over.retake_command,
            "Ctrl+I" => |over| &over.import_file_command,
            "Ctrl+S" => |over| &over.commit_command,
            "Escape" => |over| &over.abandon_command,
            _ => return false,
        };
        self.type_on(over, orders, move |over| {
            press(command(over));
        })
    }
}

/// Depose la voix puis la pose sur la ligne. `deposit` : une pose refusee puis revalidee ne depose pas le fichier deux fois.
async fn place_over(
    session: &StationSession,
    host: &PlaylistItemViewModel,
    mut overlay: VoiceOverlayDto,
    deposit: &OverlayDeposit,
) -> Result<String> {
    let local = overlay.file_path.clone();
    if overlay.media_item_id.is_none() {
        let committed = match deposit.known(&local) {
            Some(committed) => committed,
            None => {
                let (store, station, sent) = (session.voice_tracks.clone(), session.station_id, overlay.clone());
                let committed = background(async move { store.commit_overlay(station, &sent).await }).await?;
                deposit.keep(local.clone(), committed.clone());
                committed
            }
        };
        overlay.media_item_id = committed.media_item_id;
        overlay.file_path = committed.file_path;
    }
    let message = format!(
        "Voix posée pendant {} : {}.",
        host.item_quoted(),
        voice_overlay_text::badge(&overlay)
    );
    match session.main.apply_line_overlay(host.id, Some(overlay), Some(local)).await {
        Some(refusal) => Err(Error::InvalidOperation(refusal)),
        None => Ok(message),
    }
}

impl Screen for VoiceTrackScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base.base
    }

    fn is_editor(&self) -> bool {
        true
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn attached(&self, shell: &Rc<ShellViewModel>) {
        let main = shell.main();
        let site = recorder::Recorder::new(&self.this, shell);
        let opener = site.clone();
        main.voice_track_requested.on(&self.this, move |_, (previous, next)| {
            let (opener, previous, next) = (opener.clone(), previous.clone(), next.clone());
            start(async move { opener.open_between(previous, next).await });
        });
        let opener = site.clone();
        main.voice_over_requested.on(&self.this, move |_, host| {
            let (opener, host) = (opener.clone(), host.clone());
            start(async move { opener.open_over(host).await });
        });
        if let Some(programming) = shell.screen::<ProgrammingScreenViewModel>("programmation") {
            programming.set_voice_recorder(Some(site));
        }
    }

    fn needs_close_confirmation(&self) -> bool {
        self.close_question().is_some()
    }

    fn confirm_close(&self) -> Answer<bool> {
        match self.close_question() {
            Some(question) => self.base.dialogs.confirm(question),
            None => answered(true),
        }
    }

    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        if self.base.handle_common_key(chord) {
            return true;
        }
        if self.is_empty() {
            let is_back = is(chord, "Escape", KeyModifiers::NONE);
            if is_back {
                self.base.go_back();
            }
            return is_back;
        }
        if in_text_input {
            return false;
        }
        match (self.track.get(), self.over.get()) {
            (Some(track), _) => self.track_key(track, chord),
            (None, Some(over)) => self.over_key(over, chord),
            (None, None) => false,
        }
    }
}
