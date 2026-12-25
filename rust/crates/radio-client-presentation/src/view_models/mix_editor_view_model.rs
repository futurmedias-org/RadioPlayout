use std::{
    cell::{Cell, RefCell},
    fmt,
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_audio::TimeSpan;
use radio_automation::mix_transition::MixTransition;
use radio_client_core::{
    Result,
    cue_store::CueStore,
    mix_auditioner::{MixAudition, MixAuditionRequest},
};
use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto};
use radio_ui::{
    bindable,
    instruments::{MixHandle, MixHandleMove, ZoomRequest},
    model::{Command, Observable},
};

use super::{AuditionMeterViewModel, ItemStatus, PlaylistItemViewModel, cue_time, time_text};
use crate::{
    abstractions::{Answer, LocalEvent, background, blocking},
    services::{ConfirmRequest, DialogService, Tick, UiClock},
};

const PREVIEW_LEAD_MS: i32 = 10_000;
const DEFAULT_WINDOW_MS: i32 = 30_000;
const DEFAULT_FADE_OUT_MS: i32 = 3000;
const DEFAULT_MS_PER_COLUMN: i32 = 20;
const NO_FILE: &str = "Écoute impossible : fichiers absents ici";

/// Envoie les marqueurs revises d'une ligne a l'antenne ; rend le refus.
pub type LineCuesSender = Rc<dyn Fn(i64, CuePointsDto) -> Answer<Option<String>>>;

/// Une des deux lignes de la transition.
#[derive(Clone, PartialEq)]
struct Side {
    entry_id: i64,
    title: String,
    artist: String,
    path: String,
    peaks: Option<Rc<[u8]>>,
    ms_per_column: i32,
    /// La fiche de l'element, quand elle a pu se lire.
    media: Option<MediaCueDto>,
    /// Marqueurs de la ligne.
    cues: CuePointsDto,
    duration_ms: i32,
}

impl Default for Side {
    fn default() -> Self {
        Self {
            entry_id: 0,
            title: String::new(),
            artist: String::new(),
            path: String::new(),
            peaks: None,
            ms_per_column: DEFAULT_MS_PER_COLUMN,
            media: None,
            cues: CuePointsDto::default(),
            duration_ms: 0,
        }
    }
}

impl Side {
    fn named(line: &PlaylistItemViewModel) -> Self {
        Self {
            entry_id: line.id,
            title: line.title.clone(),
            artist: line.artist.clone(),
            ..Self::default()
        }
    }

    /// Marqueurs de ligne s'ils sont connus, sinon marqueurs effectifs du media.
    fn of(line: &PlaylistItemViewModel, media: Option<MediaCueDto>) -> Self {
        let duration_ms = media.as_ref().map_or_else(|| whole_ms(line.duration), |media| media.duration_ms);
        let known = line.cues.borrow().clone();
        let cues = known.or_else(|| media.as_ref().map(|media| media.effective.clone()));
        let waveform = media.as_ref().and_then(|media| media.waveform.as_ref());
        Self {
            path: media
                .as_ref()
                .map_or_else(|| line.file_path.clone(), |media| media.file_path.clone()),
            peaks: waveform.map(|waveform| Rc::from(waveform.peaks.as_slice())),
            ms_per_column: waveform.map_or(DEFAULT_MS_PER_COLUMN, |waveform| waveform.ms_per_column),
            cues: cues.unwrap_or_else(|| fallback(line, duration_ms)),
            media,
            duration_ms,
            ..Self::named(line)
        }
    }
}

fn whole_ms(time: TimeSpan) -> i32 {
    time.total_milliseconds() as i32
}

fn fallback(line: &PlaylistItemViewModel, duration_ms: i32) -> CuePointsDto {
    CuePointsDto {
        cue_out_ms: Some(duration_ms),
        intro_end_ms: (line.intro > TimeSpan::ZERO).then(|| whole_ms(line.intro)),
        segue_ms: Some(duration_ms.saturating_sub(3000).max(0)),
        fade_out_ms: Some(DEFAULT_FADE_OUT_MS),
        ..CuePointsDto::default()
    }
}

fn transition(previous: &CuePointsDto, previous_ms: i32, next: &CuePointsDto, next_ms: i32) -> MixTransition {
    let fade_out = previous.fade_out_ms.unwrap_or(DEFAULT_FADE_OUT_MS);
    MixTransition::from_cues(previous, previous_ms, fade_out, next, next_ms)
}

/// Editeur de mix : la transition entre deux lignes consecutives de la playlist. Deux formes d'onde alignees sur le depart du suivant, cinq poignees, ecoute de la
/// transition seule au casque ; elle s'applique aux deux lignes, ou s'enregistre dans les deux titres. Les positions sont en ms du fichier precedent.
pub struct MixEditorViewModel {
    store: Arc<dyn CueStore>,
    audition: Arc<dyn MixAudition>,
    send: LineCuesSender,
    dialogs: Option<Rc<dyn DialogService>>,
    is_disposed: Cell<bool>,
    pub close_requested: LocalEvent<()>,
    /// Les deux lecteurs additionnes, tels qu'au casque.
    pub meter: Rc<AuditionMeterViewModel>,

    previous: Observable<Side>,
    next: Observable<Side>,
    pub is_busy: Observable<bool>,
    pub is_loaded: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    /// Le precedent est deja a l'antenne : seuls l'enchainement et le fondu de sortie s'appliquent a chaud.
    pub previous_is_on_air: Observable<bool>,
    has_files: Observable<bool>,

    transition: Observable<Option<MixTransition>>,
    original: Observable<Option<MixTransition>>,
    /// Valeurs des deux titres.
    auto: Observable<Option<MixTransition>>,
    pub selected_handle: Observable<MixHandle>,
    pub view_start_ms: Observable<i32>,
    pub view_length_ms: Observable<i32>,
    pub prev_playhead_ms: Observable<Option<i32>>,
    pub next_playhead_ms: Observable<Option<i32>>,
    pub is_playing: Observable<bool>,
    reading_problem: RefCell<Option<String>>,

    pub select_handle_command: Command,
    pub move_handle_to_command: Command,
    pub nudge_command: Command,
    pub segue_at_playhead_command: Command,
    pub reset_command: Command,
    pub revert_command: Command,
    pub play_transition_command: Command,
    pub play_from_segue_command: Command,
    pub stop_command: Command,
    pub toggle_play_command: Command,
    pub apply_command: Command,
    pub apply_and_close_command: Command,
    pub apply_to_media_command: Command,
    pub zoom_in_command: Command,
    pub zoom_out_command: Command,
    pub zoom_transition_command: Command,
    pub zoom_at_command: Command,
    pub scroll_by_command: Command,
}

bindable!(MixEditorViewModel {
    meter, fn previous_title, fn previous_artist, fn next_title, fn next_artist, fn previous_path, fn next_path, fn prev_peaks, fn prev_ms_per_column,
    fn next_peaks, fn next_ms_per_column, is_busy, is_loaded, status, has_error, previous_is_on_air, fn can_audition, fn segue_ms, fn prev_cue_in_ms,
    fn prev_cue_out_ms, fn prev_fade_out_ms, fn prev_fade_end_ms, fn prev_duration_ms, fn next_cue_in_ms, fn next_cue_out_ms, fn next_fade_in_ms,
    fn next_fade_end_ms, fn next_duration_ms, fn segue_text, fn segue_detail_text, fn prev_cue_out_text, fn prev_fade_text, fn next_cue_in_text,
    fn next_fade_text, fn overlap_text, fn describe_text, fn is_dirty, fn has_errors, fn errors_text, fn footer_text, fn footer_is_error, selected_handle,
    fn selected_handle_text, view_start_ms, view_length_ms, prev_playhead_ms, next_playhead_ms, is_playing, select_handle_command, move_handle_to_command,
    nudge_command, segue_at_playhead_command, reset_command, revert_command, play_transition_command, play_from_segue_command, stop_command,
    toggle_play_command, apply_command, apply_and_close_command, apply_to_media_command, zoom_in_command, zoom_out_command, zoom_transition_command,
    zoom_at_command, scroll_by_command,
});

impl fmt::Debug for MixEditorViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MixEditorViewModel({} → {})", self.previous_title(), self.next_title())
    }
}

/// Un message du contrat dans le vocabulaire du poste.
pub fn say(error: &str) -> &str {
    match error {
        "Le départ du suivant doit être entre le cue-in et le cue-out du précédent." => {
            "L'enchaînement doit être entre le début et la fin du précédent."
        }
        "Le cue-out du précédent dépasse le fichier." => "La fin du précédent dépasse la fin de son fichier.",
        "Le cue-in du suivant doit précéder son cue-out." => "Le début du suivant doit précéder sa fin.",
        "Les fondus doivent être entre 0 et 30 s." => "Les fondus doivent durer de 0 à 30 s.",
        _ => error,
    }
}

/// Nom d'une poignee, le meme que sur son bouton.
pub fn handle_name(handle: MixHandle) -> &'static str {
    match handle {
        MixHandle::Segue => "Enchaînement",
        MixHandle::PrevCueOut => "Fin du précédent",
        MixHandle::PrevFadeEnd => "Fondu de sortie",
        MixHandle::NextCueIn => "Début du suivant",
        MixHandle::NextFadeEnd => "Fondu d'entrée",
    }
}

impl MixEditorViewModel {
    /// `dialogs` confirme l'enregistrement dans les titres ; `None` : sans question.
    pub fn new(
        store: Arc<dyn CueStore>,
        audition: Arc<dyn MixAudition>,
        clock: &dyn UiClock,
        send: LineCuesSender,
        dialogs: Option<Rc<dyn DialogService>>,
    ) -> Rc<Self> {
        let editor = Rc::new_cyclic(|this: &Weak<Self>| {
            let act = |run: fn(&Self)| Command::new(this, run);
            Self {
                store,
                audition,
                send,
                dialogs,
                is_disposed: Cell::default(),
                close_requested: LocalEvent::new(),
                meter: Rc::default(),
                previous: Observable::default(),
                next: Observable::default(),
                is_busy: Observable::default(),
                is_loaded: Observable::default(),
                status: Observable::default(),
                has_error: Observable::default(),
                previous_is_on_air: Observable::default(),
                has_files: Observable::default(),
                transition: Observable::default(),
                original: Observable::default(),
                auto: Observable::default(),
                selected_handle: Observable::new(MixHandle::Segue),
                view_start_ms: Observable::default(),
                view_length_ms: Observable::new(2 * DEFAULT_WINDOW_MS),
                prev_playhead_ms: Observable::default(),
                next_playhead_ms: Observable::default(),
                is_playing: Observable::default(),
                reading_problem: RefCell::default(),
                select_handle_command: Command::with(this, |vm: &Self, handle: MixHandle| {
                    vm.selected_handle.set(handle);
                }),
                move_handle_to_command: Command::with(this, |vm: &Self, to: Rc<MixHandleMove>| vm.move_handle(to.handle, to.timeline_ms)),
                nudge_command: Command::with(this, Self::nudge).when(this, |vm| vm.transition.with(Option::is_some)),
                segue_at_playhead_command: act(|vm| {
                    if let Some(at) = vm.prev_playhead_ms.get() {
                        vm.change(|t| t.with_segue(at));
                    }
                }),
                reset_command: act(Self::reset).when(this, |vm| {
                    let auto = vm.auto.get();
                    auto.is_some() && vm.transition.with(|t| t.is_some() && *t != auto)
                }),
                revert_command: act(|vm| {
                    vm.transition.set(vm.original.get());
                })
                .when(this, Self::is_dirty),
                play_transition_command: act(|vm| vm.play(PREVIEW_LEAD_MS))
                    .when(this, |vm| !vm.is_playing.get() && vm.transition.with(Option::is_some)),
                play_from_segue_command: act(|vm| {
                    if vm.is_playing.get() {
                        vm.stop_audition();
                    }
                    vm.play(0);
                }),
                stop_command: act(Self::stop_audition).when(this, |vm| vm.is_playing.get()),
                toggle_play_command: act(|vm| {
                    if vm.is_playing.get() {
                        vm.stop_audition();
                    } else {
                        vm.play(PREVIEW_LEAD_MS);
                    }
                }),
                apply_command: Command::future(this, |vm: Rc<Self>| async move { vm.apply().await })
                    .when(this, |vm| vm.can_close_on_apply() && vm.is_dirty()),
                apply_and_close_command: Command::future(this, |vm: Rc<Self>| async move { vm.apply_and_close().await })
                    .when(this, Self::can_close_on_apply),
                apply_to_media_command: Command::future(this, |vm: Rc<Self>| async move { vm.apply_to_media().await }).when(this, |vm| {
                    vm.can_close_on_apply() && vm.previous.with(|side| side.media.is_some()) && vm.next.with(|side| side.media.is_some())
                }),
                zoom_in_command: act(|vm| vm.zoom(2.0, vm.segue_ms())),
                zoom_out_command: act(|vm| vm.zoom(0.5, vm.segue_ms())),
                zoom_transition_command: act(Self::zoom_transition),
                zoom_at_command: Command::with(this, |vm: &Self, zoom: Rc<ZoomRequest>| vm.zoom(zoom.factor, zoom.anchor_ms)),
                scroll_by_command: Command::with(this, |vm: &Self, ms: i32| {
                    vm.view_start_ms.set(vm.view_start_ms.get().saturating_add(ms));
                }),
            }
        });
        clock.tick().on(&Rc::downgrade(&editor), Self::on_tick);
        editor
    }

    // ---- elements

    pub fn previous_entry_id(&self) -> i64 {
        self.previous.with(|side| side.entry_id)
    }

    pub fn next_entry_id(&self) -> i64 {
        self.next.with(|side| side.entry_id)
    }

    pub fn previous_title(&self) -> String {
        self.previous.with(|side| side.title.clone())
    }

    pub fn previous_artist(&self) -> String {
        self.previous.with(|side| side.artist.clone())
    }

    pub fn previous_path(&self) -> String {
        self.previous.with(|side| side.path.clone())
    }

    pub fn next_title(&self) -> String {
        self.next.with(|side| side.title.clone())
    }

    pub fn next_artist(&self) -> String {
        self.next.with(|side| side.artist.clone())
    }

    pub fn next_path(&self) -> String {
        self.next.with(|side| side.path.clone())
    }

    pub fn prev_peaks(&self) -> Option<Rc<[u8]>> {
        self.previous.with(|side| side.peaks.clone())
    }

    pub fn prev_ms_per_column(&self) -> i32 {
        self.previous.with(|side| side.ms_per_column)
    }

    pub fn next_peaks(&self) -> Option<Rc<[u8]>> {
        self.next.with(|side| side.peaks.clone())
    }

    pub fn next_ms_per_column(&self) -> i32 {
        self.next.with(|side| side.ms_per_column)
    }

    /// Bus de pre-ecoute disponible, et les deux fichiers lisibles sur ce poste.
    pub fn can_audition(&self) -> bool {
        self.has_files.get() && self.audition.is_available()
    }

    // ---- transition

    pub fn transition(&self) -> Option<MixTransition> {
        self.transition.get()
    }

    fn of<T: Default>(&self, read: impl FnOnce(MixTransition) -> T) -> T {
        self.transition.get().map(read).unwrap_or_default()
    }

    pub fn segue_ms(&self) -> i32 {
        self.of(|t| t.prev_segue_ms)
    }

    pub fn prev_cue_in_ms(&self) -> i32 {
        self.of(|t| t.prev_cue_in_ms)
    }

    pub fn prev_cue_out_ms(&self) -> i32 {
        self.of(|t| t.prev_cue_out_ms)
    }

    pub fn prev_fade_out_ms(&self) -> i32 {
        self.of(|t| t.prev_fade_out_ms)
    }

    /// Fin du fondu de sortie sur l'axe.
    pub fn prev_fade_end_ms(&self) -> i32 {
        self.of(|t| t.prev_segue_ms + t.prev_fade_out_ms)
    }

    pub fn prev_duration_ms(&self) -> i32 {
        self.of(|t| t.prev_duration_ms)
    }

    pub fn next_cue_in_ms(&self) -> i32 {
        self.of(|t| t.next_cue_in_ms)
    }

    pub fn next_cue_out_ms(&self) -> Option<i32> {
        self.of(|t| t.next_cue_out_ms)
    }

    pub fn next_fade_in_ms(&self) -> i32 {
        self.of(|t| t.next_fade_in_ms)
    }

    /// Fin du fondu d'entree sur l'axe : le suivant demarre a l'enchainement.
    pub fn next_fade_end_ms(&self) -> i32 {
        self.of(|t| t.prev_segue_ms + t.next_fade_in_ms)
    }

    pub fn next_duration_ms(&self) -> i32 {
        self.of(|t| t.next_duration_ms)
    }

    pub fn segue_text(&self) -> String {
        cue_time::format(self.segue_ms())
    }

    /// Ce qui reste du precedent apres le depart du suivant.
    pub fn segue_detail_text(&self) -> String {
        self.of(|t| format!("le précédent joue encore {}", seconds((t.prev_cue_out_ms - t.prev_segue_ms).max(0))))
    }

    pub fn prev_cue_out_text(&self) -> String {
        cue_time::format(self.prev_cue_out_ms())
    }

    pub fn prev_fade_text(&self) -> String {
        fade_text(self.prev_fade_out_ms())
    }

    pub fn next_cue_in_text(&self) -> String {
        cue_time::format(self.next_cue_in_ms())
    }

    pub fn next_fade_text(&self) -> String {
        fade_text(self.next_fade_in_ms())
    }

    /// Le resume : « Chevauchement 2,8 s » ou « Enchaînement sec ».
    pub fn overlap_text(&self) -> String {
        self.of(|t| match t.overlap_ms() {
            overlap if overlap > 0 => format!("Chevauchement {}", seconds(overlap)),
            _ => "Enchaînement sec".to_owned(),
        })
    }

    /// Les fondus, sans repeter le resume.
    pub fn describe_text(&self) -> String {
        self.of(|t| {
            let fade = |ms: i32, with: &str, without: &str| {
                if ms > 0 {
                    format!("{with} {}", seconds(ms))
                } else {
                    without.to_owned()
                }
            };
            format!(
                "{} · {}",
                fade(t.prev_fade_out_ms, "fondu de sortie", "sans fondu de sortie"),
                fade(t.next_fade_in_ms, "fondu d'entrée", "entrée sèche")
            )
        })
    }

    pub fn is_dirty(&self) -> bool {
        let original = self.original.get();
        original.is_some() && self.transition.with(|t| t.is_some() && *t != original)
    }

    fn errors(&self) -> Vec<&'static str> {
        self.of(|t| t.validate())
    }

    pub fn has_errors(&self) -> bool {
        !self.errors().is_empty()
    }

    pub fn errors_text(&self) -> String {
        self.errors().into_iter().map(say).collect::<Vec<_>>().join(" ")
    }

    /// Les erreurs de la transition tant qu'il y en a, sinon la derniere information.
    pub fn footer_text(&self) -> String {
        if self.has_errors() { self.errors_text() } else { self.status.get() }
    }

    pub fn footer_is_error(&self) -> bool {
        self.has_errors() || self.has_error.get()
    }

    pub fn selected_handle_text(&self) -> &'static str {
        handle_name(self.selected_handle.get())
    }

    /// Valeur ecrite sur le bouton d'une poignee.
    pub fn handle_value_text(&self, handle: MixHandle) -> String {
        match handle {
            MixHandle::Segue => self.segue_text(),
            MixHandle::PrevCueOut => self.prev_cue_out_text(),
            MixHandle::PrevFadeEnd => self.prev_fade_text(),
            MixHandle::NextCueIn => self.next_cue_in_text(),
            MixHandle::NextFadeEnd => self.next_fade_text(),
        }
    }

    // ---- chargement

    /// Charge la transition entre deux lignes.
    pub async fn open(&self, previous: &PlaylistItemViewModel, next: &PlaylistItemViewModel) {
        self.is_busy.set(true);
        self.previous.set(Side::named(previous));
        self.next.set(Side::named(next));
        self.previous_is_on_air.set(previous.status.get() == ItemStatus::Playing);
        let previous = Side::of(previous, self.read(previous).await);
        let next = Side::of(next, self.read(next).await);
        let paths = [previous.path.clone(), next.path.clone()];
        let has_files = blocking(move || paths.iter().all(|path| Path::new(path).is_file())).await;
        self.has_files.set(has_files.unwrap_or(false));
        let original = transition(&previous.cues, previous.duration_ms, &next.cues, next.duration_ms);
        let auto = titles_transition(&previous, &next).unwrap_or(original);
        self.previous.set(previous);
        self.next.set(next);
        self.original.set(Some(original));
        self.auto.set(Some(auto));
        self.transition.set(Some(original));
        self.zoom_transition();
        self.is_loaded.set(true);
        match self.reading_problem.take() {
            Some(problem) => self.set_status(problem, true),
            None => self.set_status(if self.can_audition() { "" } else { NO_FILE }, false),
        }
        self.is_busy.set(false);
    }

    async fn read(&self, line: &PlaylistItemViewModel) -> Option<MediaCueDto> {
        let (store, id) = (self.store.clone(), line.media_item_id.unwrap_or(line.id));
        match background(async move { store.get(id).await }).await {
            Ok(media) => media,
            Err(error) => {
                self.reading_problem.replace(Some(format!("Marqueurs indisponibles : {error}")));
                None
            }
        }
    }

    // ---- edition

    fn change(&self, change: impl FnOnce(MixTransition) -> MixTransition) {
        if let Some(t) = self.transition.get() {
            self.transition.set(Some(change(t)));
        }
    }

    /// Position actuelle de la poignee sur l'axe.
    pub fn handle_timeline_ms(&self, handle: MixHandle) -> i32 {
        match handle {
            MixHandle::Segue | MixHandle::NextCueIn => self.segue_ms(),
            MixHandle::PrevCueOut => self.prev_cue_out_ms(),
            MixHandle::PrevFadeEnd => self.prev_fade_end_ms(),
            MixHandle::NextFadeEnd => self.next_fade_end_ms(),
        }
    }

    /// Deplace une poignee sur l'axe et la choisit. Tirer l'onde du suivant vers la gauche le fait debuter plus tard dans son fichier.
    pub fn move_handle(&self, handle: MixHandle, timeline_ms: i32) {
        if self.transition.with(Option::is_none) {
            return;
        }
        self.change(|t| {
            let after_segue = timeline_ms.saturating_sub(t.prev_segue_ms);
            match handle {
                MixHandle::Segue => t.with_segue(timeline_ms),
                MixHandle::PrevCueOut => t.with_prev_cue_out(timeline_ms),
                MixHandle::PrevFadeEnd => t.with_prev_fade_end(timeline_ms),
                MixHandle::NextCueIn => t.with_next_cue_in(t.next_cue_in_ms.saturating_sub(after_segue)),
                MixHandle::NextFadeEnd => t.with_next_fade_end(t.next_cue_in_ms.saturating_add(after_segue)),
            }
        });
        self.selected_handle.set(handle);
    }

    /// Cale la poignee choisie de ±10, ±100 ou ±1000 ms.
    fn nudge(&self, delta_ms: i32) {
        self.change(|t| match self.selected_handle.get() {
            MixHandle::Segue => t.shift(delta_ms),
            MixHandle::PrevCueOut => t.with_prev_cue_out(t.prev_cue_out_ms + delta_ms),
            MixHandle::PrevFadeEnd => t.with_prev_fade_out(t.prev_fade_out_ms + delta_ms),
            MixHandle::NextCueIn => t.with_next_cue_in(t.next_cue_in_ms + delta_ms),
            MixHandle::NextFadeEnd => t.with_next_fade_in(t.next_fade_in_ms + delta_ms),
        });
    }

    /// Retour aux valeurs des deux titres.
    fn reset(&self) {
        if let Some(auto) = self.auto.get() {
            self.transition.set(Some(auto));
            self.set_status("Valeurs enregistrées dans les deux titres", false);
        }
    }

    // ---- ecoute

    /// Part `lead_ms` avant l'enchainement ; le suivant demarre a sa place, comme a l'antenne.
    fn play(&self, lead_ms: i32) {
        let Some(t) = self.transition.get() else { return };
        if !self.can_audition() {
            self.set_status(NO_FILE, true);
            return;
        }
        let request = MixAuditionRequest {
            previous_path: self.previous_path(),
            previous_start_ms: t.preview_start_ms(lead_ms),
            previous_cue_out_ms: t.prev_cue_out_ms,
            previous_segue_ms: t.prev_segue_ms,
            previous_fade_out_ms: t.prev_fade_out_ms,
            previous_gain_db: self.previous.with(|side| side.cues.gain_db),
            next_path: self.next_path(),
            next_cue_in_ms: t.next_cue_in_ms,
            next_cue_out_ms: t.next_cue_out_ms,
            next_fade_in_ms: t.next_fade_in_ms,
            next_gain_db: self.next.with(|side| side.cues.gain_db),
            ..MixAuditionRequest::default()
        };
        if let Err(error) = self.audition.play_transition(&request) {
            self.stop_audition();
            self.set_status(format!("Écoute impossible : {error}"), true);
            return;
        }
        self.is_playing.set(true);
        self.set_status("", false);
    }

    /// Arrete l'ecoute sans condition, que l'editeur la croie en cours ou non : toutes les fermetures passent par ici.
    pub fn stop_audition(&self) {
        self.audition.stop();
        self.is_playing.set(false);
        self.prev_playhead_ms.set(None);
        self.next_playhead_ms.set(None);
    }

    fn on_tick(&self, tick: &Tick) {
        if self.is_disposed.get() {
            return;
        }
        // Fin constatee : l'auditionneur est arrete lui aussi, l'ecran ne dit jamais « arrêté » pendant que quelque chose sonne encore.
        if self.is_playing.get() && !self.audition.is_playing() {
            self.stop_audition();
        }
        if !self.is_playing.get() {
            if !self.meter.is_silent() {
                self.meter.update((0.0, 0.0), tick.delta);
            }
            return;
        }
        self.meter.update(self.audition.peak(), tick.delta);
        let previous = self.audition.previous_position_ms();
        let next = self
            .audition
            .next_position_ms()
            .zip(self.transition.get())
            .map(|(at, t)| t.prev_segue_ms + (at - t.next_cue_in_ms));
        self.prev_playhead_ms.set(previous);
        self.next_playhead_ms.set(next);
        let length = self.view_length_ms.get();
        if let Some(head) = next.or(previous)
            && head > self.view_start_ms.get().saturating_add(length)
        {
            self.view_start_ms.set(head - length / 4);
        }
    }

    // ---- application

    fn can_close_on_apply(&self) -> bool {
        self.transition.with(Option::is_some) && !self.has_errors() && !self.is_busy.get()
    }

    /// Envoie la transition aux deux lignes. Rend le refus.
    async fn send_lines(&self, t: MixTransition) -> Option<String> {
        let (previous, next) = (self.previous.get(), self.next.get());
        let refusal = (self.send)(previous.entry_id, t.apply_to_previous(&previous.cues)).await;
        match refusal {
            Some(refusal) => Some(refusal),
            None => (self.send)(next.entry_id, t.apply_to_next(&next.cues)).await,
        }
    }

    /// La transition appliquee devient la reference.
    fn keep(&self, t: MixTransition) {
        self.previous.update(|side| side.cues = t.apply_to_previous(&side.cues));
        self.next.update(|side| side.cues = t.apply_to_next(&side.cues));
        self.original.set(Some(t));
    }

    async fn apply(&self) {
        let Some(t) = self.transition.get() else { return };
        self.is_busy.set(true);
        match self.send_lines(t).await {
            Some(refusal) => self.set_status(format!("Refusé : {refusal}"), true),
            None => {
                self.keep(t);
                let done = if self.previous_is_on_air.get() {
                    "Transition appliquée à chaud (enchaînement et fondu du précédent)"
                } else {
                    "Transition appliquée aux deux lignes de la playlist"
                };
                self.set_status(done, false);
            }
        }
        self.is_busy.set(false);
    }

    /// Entrée : applique s'il y a de quoi, puis ferme ; reste ouvert si l'application est refusee.
    async fn apply_and_close(&self) {
        if self.is_dirty() {
            self.apply().await;
            if self.is_dirty() {
                return;
            }
        }
        self.stop_audition();
        self.close_requested.raise(&());
    }

    /// Ecrit aussi les marqueurs manuels des deux titres, donc toutes leurs prochaines diffusions ; confirme d'abord.
    async fn apply_to_media(&self) {
        let Some(t) = self.transition.get() else { return };
        if let Some(dialogs) = &self.dialogs {
            let question = format!(
                "Enregistrer cette transition dans {} et {} ?",
                time_text::item_quoted(&self.previous_artist(), &self.previous_title()),
                time_text::item_quoted(&self.next_artist(), &self.next_title())
            );
            let detail = "Les marqueurs des deux titres changent pour toutes leurs prochaines diffusions (heures générées ensuite comprises), pas seulement \
                          pour ces deux lignes de la playlist.";
            if !dialogs
                .confirm(ConfirmRequest::normal(question, detail, "Enregistrer dans les deux titres"))
                .await
            {
                return;
            }
        }
        self.is_busy.set(true);
        if let Err(error) = self.save_titles(t).await {
            self.set_status(format!("Échec : {error}"), true);
        } else {
            let refusal = self.send_lines(t).await;
            self.keep(t);
            self.auto.set(titles_transition(&self.previous.get(), &self.next.get()));
            match refusal {
                None => self.set_status("Marqueurs enregistrés dans les deux titres et appliqués aux deux lignes", false),
                Some(refusal) => self.set_status(format!("Titres enregistrés ; lignes de la playlist : {refusal}"), true),
            }
        }
        self.is_busy.set(false);
    }

    /// Precedent : fin, enchainement, fondu de sortie ; suivant : debut, fondu d'entree.
    async fn save_titles(&self, t: MixTransition) -> Result<()> {
        let saved = self
            .save_title(&self.previous, |manual| {
                manual.cue_out_ms = Some(t.prev_cue_out_ms);
                manual.segue_ms = Some(t.prev_segue_ms);
                manual.fade_out_ms = Some(t.prev_fade_out_ms);
            })
            .await;
        saved?;
        self.save_title(&self.next, |manual| {
            manual.cue_in_ms = Some(t.next_cue_in_ms);
            manual.fade_in_ms = (t.next_fade_in_ms > 0).then_some(t.next_fade_in_ms);
        })
        .await
    }

    async fn save_title(&self, side: &Observable<Side>, change: impl FnOnce(&mut ManualCuesDto)) -> Result<()> {
        let Some((id, mut manual)) = side.with(|side| side.media.as_ref().map(|media| (media.media_item_id, media.manual.clone()))) else {
            return Ok(());
        };
        change(&mut manual);
        let store = self.store.clone();
        let saved = background(async move { store.save(id, &manual).await }).await?;
        side.update(|side| side.media = Some(saved));
        Ok(())
    }

    // ---- zoom

    pub fn zoom(&self, factor: f64, anchor_ms: i32) {
        let (start, length) = (f64::from(self.view_start_ms.get()), f64::from(self.view_length_ms.get()));
        let zoomed = (length / factor).clamp(4000.0, 600_000.0) as i32;
        let anchor = f64::from(anchor_ms);
        let place = if length == 0.0 {
            0.5
        } else {
            ((anchor - start) / length).clamp(0.0, 1.0)
        };
        self.view_length_ms.set(zoomed);
        self.view_start_ms.set((anchor - place * f64::from(zoomed)) as i32);
    }

    /// 30 s de chaque cote du depart du suivant.
    fn zoom_transition(&self) {
        self.view_length_ms.set(2 * DEFAULT_WINDOW_MS);
        self.view_start_ms.set(self.segue_ms() - DEFAULT_WINDOW_MS);
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text.into());
        self.has_error.set(is_error);
    }

    /// Ecoute arretee sans condition, plus aucun tic. Sans effet la deuxieme fois.
    pub fn dispose(&self) {
        if !self.is_disposed.replace(true) {
            self.stop_audition();
        }
    }
}

/// La transition que donnent les deux titres.
fn titles_transition(previous: &Side, next: &Side) -> Option<MixTransition> {
    let (own, other) = (previous.media.as_ref()?, next.media.as_ref()?);
    Some(transition(&own.effective, previous.duration_ms, &other.effective, next.duration_ms))
}

fn seconds(ms: i32) -> String {
    time_text::seconds_ms(i64::from(ms), 1)
}

fn fade_text(ms: i32) -> String {
    if ms > 0 { seconds(ms) } else { "aucun".to_owned() }
}
