use std::{
    cell::{Cell, RefCell},
    fmt,
    path::Path,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_audio::TimeSpan;
use radio_automation::air_time;
use radio_client_core::{Result, cue_store::CueAudition};
use radio_contracts::{
    ItemKind, MediaCueDto,
    cue_rules::{self, MAX_FADE_MS, MIN_FADE_MS},
};
use radio_ui::{
    bindable,
    instruments::{CueMarker, MarkerMove, ZoomRequest},
    model::{Command, Observable},
};

mod errors;
mod keys;
mod markers;
mod row;
mod source;

use self::markers::Markers;
pub use self::{
    errors::{markers_of, say},
    keys::{KeyHint, shortcuts},
    markers::{ALL_MARKERS, can_be_none},
    row::MarkerRowViewModel,
    source::CueSource,
};
use super::{AuditionMeterViewModel, cue_time, time_text};
use crate::{
    abstractions::{LocalEvent, blocking},
    numbers,
    services::{Tick, UiClock, station_sync::sync_text},
    shortcuts::shortcut_catalog,
};

const SEGUE_PREVIEW_MS: i32 = 5000;
const ENDING_PREVIEW_MS: i32 = 3000;
const MAX_UNDO: usize = 200;
const DEFAULT_MS_PER_COLUMN: i32 = 20;

/// Segments du fondu de sortie : la valeur ne s'ecrit a cote que si elle n'en est pas un.
pub const FADE_OUT_SEGMENTS: [i32; 5] = [0, 1000, 2000, 3000, 5000];

/// Etat du transport de pre-ecoute : le fichier se telecharge (transport grise), pret, en lecture, ou indisponible avec la raison.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueTransportState {
    Downloading,
    Ready,
    Playing,
    Unavailable,
}

/// Un segment du fondu de sortie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FadeChoice {
    pub ms: i32,
    pub label: String,
}

bindable!(record FadeChoice { ms, label });

impl FadeChoice {
    pub fn all() -> Vec<Rc<Self>> {
        let choice = |ms| {
            let label = if ms == 0 { "aucun".to_owned() } else { format!("{} s", ms / 1000) };
            Rc::new(Self { ms, label })
        };
        FADE_OUT_SEGMENTS.map(choice).into()
    }
}

/// « Intro supprimée », « Outro supprimée », « Enchaînement supprimé ».
pub fn removed_text(marker: CueMarker) -> &'static str {
    match marker {
        CueMarker::IntroEnd => "Intro supprimée",
        CueMarker::OutroStart => "Outro supprimée",
        _ => "Enchaînement supprimé",
    }
}

/// Editeur de cue : marqueurs en millisecondes, forme d'onde, pre-ecoute et son vumetre, zoom, curseur clavier, annulation pas a pas. Les valeurs affichees sont
/// les valeurs effectives ; un marqueur « manuel » surcharge l'automatique et peut y revenir.
pub struct CueEditorViewModel {
    source: CueSource,
    audition: Arc<dyn CueAudition>,
    is_disposed: Cell<bool>,
    /// L'ecran doit fermer l'editeur (Échap, Entrée, Fermer). La pre-ecoute est deja arretee.
    pub close_requested: LocalEvent<()>,
    pub meter: Rc<AuditionMeterViewModel>,

    item: Observable<Option<Rc<MediaCueDto>>>,
    pub title: Observable<String>,
    pub artist: Observable<String>,
    pub file_path: Observable<String>,
    pub duration_ms: Observable<i32>,
    peaks: Observable<Option<Rc<[u8]>>>,
    pub ms_per_column: Observable<i32>,
    pub loudness_text: Observable<String>,
    pub replay_gain_text: Observable<String>,
    pub status: Observable<String>,
    pub is_busy: Observable<bool>,
    /// Volet « Avancé » : table complete des marqueurs, extrait, boucle, mesures.
    pub show_advanced: Observable<bool>,
    /// Forme d'onde au pic du fichier, ou a l'echelle 1:1 ; affichage seulement.
    pub wave_normalized: Observable<bool>,
    pub has_external_change: Observable<bool>,

    is_downloading: Observable<bool>,
    is_file_ready: Observable<bool>,
    markers: Observable<Markers>,
    loaded: RefCell<Markers>,
    undo: Observable<Vec<Markers>>,
    /// Marqueur en cours de glisser : ses deplacements ne font qu'une entree d'annulation.
    dragged: Cell<Option<CueMarker>>,
    /// Messages bruts de `cue_rules`.
    errors: Observable<Vec<String>>,
    /// Vrai apres L : la prochaine pression pose la fin de boucle.
    pub loop_armed: Observable<bool>,
    pub is_dirty: Observable<bool>,
    pub selected_marker: Observable<CueMarker>,
    pub playhead_ms: Observable<i32>,
    pub is_playing: Observable<bool>,
    /// Ou la derniere lecture a demarre : ⏹ y ramene le curseur.
    play_start_ms: Cell<i32>,
    pub view_start_ms: Observable<i32>,
    pub view_length_ms: Observable<i32>,

    /// Une ligne par marqueur.
    pub marker_rows: Vec<Rc<MarkerRowViewModel>>,
    /// Les cinq boutons de la rangee principale, dans l'ordre d'antenne : les memes lignes.
    pub main_markers: Vec<Rc<MarkerRowViewModel>>,

    pub save_command: Command,
    pub save_and_close_command: Command,
    pub close_command: Command,
    pub revert_all_command: Command,
    pub undo_command: Command,
    pub select_marker_command: Command,
    pub set_hook_fade_command: Command,
    pub play_hook_command: Command,
    pub play_loop_command: Command,
    pub play_selected_command: Command,
    pub nudge_command: Command,
    pub set_at_playhead_command: Command,
    pub reset_selected_command: Command,
    pub remove_selected_command: Command,
    pub set_gain_command: Command,
    pub nudge_gain_command: Command,
    pub reset_gain_command: Command,
    pub set_fade_out_command: Command,
    pub play_from_playhead_command: Command,
    pub play_from_selected_command: Command,
    pub play_intro_command: Command,
    pub play_segue_command: Command,
    pub play_end_command: Command,
    pub stop_command: Command,
    pub return_to_start_command: Command,
    pub toggle_play_command: Command,
    pub zoom_in_command: Command,
    pub zoom_out_command: Command,
    pub zoom_all_command: Command,
    pub zoom_selected_command: Command,
    /// Gestes de la souris sur la forme d'onde.
    pub move_marker_to_command: Command,
    pub end_drag_command: Command,
    pub seek_to_command: Command,
    pub scrub_to_command: Command,
    pub zoom_at_command: Command,
    pub scroll_by_command: Command,
    pub center_view_at_command: Command,
}

bindable!(CueEditorViewModel {
    meter, title, artist, file_path, duration_ms, fn peaks, ms_per_column, loudness_text, replay_gain_text, status, is_busy, show_advanced, wave_normalized,
    has_external_change, loop_armed, is_dirty, selected_marker, playhead_ms, is_playing, view_start_ms, view_length_ms, marker_rows, main_markers,
    fn footer_text, fn wave_scale_text, fn wave_tool_tip, fn can_audition, fn is_downloading, fn is_transport_enabled, fn unavailable_reason, fn transport_text,
    fn header_text, fn external_change_text, fn cue_in_ms, fn cue_out_ms, fn intro_end_ms, fn outro_start_ms, fn segue_ms, fn intro2_ms, fn intro3_ms,
    fn hook_in_ms, fn hook_out_ms, fn hook_fade_ms, fn loop_in_ms, fn loop_out_ms, fn anchor_ms, fn fade_out_ms, fn gain_db, fn gain_is_manual, fn hook_text,
    fn loop_text, fn fade_out_text, fn fade_out_short_text, fn gain_text, fn none_unavailable_reason, fn selected_marker_label, fn zoom_text, fn has_errors,
    fn errors_text, fn air_length_text, fn effective_length_text, fn duration_text, fn transport_position_text, fn remaining_text, save_command,
    save_and_close_command, close_command, revert_all_command, undo_command, select_marker_command, set_hook_fade_command, play_hook_command, play_loop_command,
    play_selected_command, nudge_command, set_at_playhead_command, reset_selected_command, remove_selected_command, set_gain_command, nudge_gain_command,
    reset_gain_command, set_fade_out_command, play_from_playhead_command, play_from_selected_command, play_intro_command, play_segue_command, play_end_command,
    stop_command, return_to_start_command, toggle_play_command, zoom_in_command, zoom_out_command, zoom_all_command, zoom_selected_command,
    move_marker_to_command, end_drag_command, seek_to_command, scrub_to_command, zoom_at_command, scroll_by_command, center_view_at_command,
});

impl fmt::Debug for CueEditorViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CueEditorViewModel({:?})", self.header_text())
    }
}

/// Borne basse d'abord : sans danger quand la haute passe dessous.
fn within(value: i32, high: i32) -> i32 {
    value.min(high).max(0)
}

impl CueEditorViewModel {
    /// Pas du curseur au clavier, les memes que les poignees du mix : ← 100 ms, Maj+← ×10, Ctrl+← ÷10.
    pub const CURSOR_STEP_MS: i32 = 100;
    pub const CURSOR_BIG_STEP_MS: i32 = 1000;
    pub const CURSOR_FINE_STEP_MS: i32 = 10;

    pub fn new(source: CueSource, audition: Arc<dyn CueAudition>, clock: &dyn UiClock) -> Rc<Self> {
        let editor = Rc::new_cyclic(|this: &Weak<Self>| {
            let act = |run: fn(&Self)| Command::new(this, run);
            let with_ms = |run: fn(&Self, i32)| Command::with(this, run);
            let marker_rows = ALL_MARKERS.map(|marker| MarkerRowViewModel::new(this.clone(), marker));
            let main = [
                CueMarker::CueIn,
                CueMarker::IntroEnd,
                CueMarker::OutroStart,
                CueMarker::Segue,
                CueMarker::CueOut,
            ];
            Self {
                source,
                audition,
                is_disposed: Cell::default(),
                close_requested: LocalEvent::new(),
                meter: Rc::default(),
                item: Observable::default(),
                title: Observable::default(),
                artist: Observable::default(),
                file_path: Observable::default(),
                duration_ms: Observable::default(),
                peaks: Observable::default(),
                ms_per_column: Observable::new(DEFAULT_MS_PER_COLUMN),
                loudness_text: Observable::default(),
                replay_gain_text: Observable::default(),
                status: Observable::default(),
                is_busy: Observable::default(),
                show_advanced: Observable::default(),
                wave_normalized: Observable::new(true),
                has_external_change: Observable::default(),
                is_downloading: Observable::default(),
                is_file_ready: Observable::default(),
                markers: Observable::default(),
                loaded: RefCell::default(),
                undo: Observable::default(),
                dragged: Cell::default(),
                errors: Observable::default(),
                loop_armed: Observable::default(),
                is_dirty: Observable::default(),
                selected_marker: Observable::new(CueMarker::CueIn),
                playhead_ms: Observable::default(),
                is_playing: Observable::default(),
                play_start_ms: Cell::default(),
                view_start_ms: Observable::default(),
                view_length_ms: Observable::default(),
                main_markers: main.map(|marker| marker_rows[marker as usize].clone()).into(),
                marker_rows: marker_rows.into(),
                save_command: Command::future(this, |vm: Rc<Self>| async move { vm.save().await })
                    .when(this, |vm| vm.is_dirty.get() && !vm.has_errors() && vm.has_item()),
                save_and_close_command: Command::future(this, |vm: Rc<Self>| async move { vm.save_and_close().await })
                    .when(this, |vm| vm.has_item() && !vm.has_errors()),
                close_command: act(Self::close),
                revert_all_command: act(Self::revert_all).when(this, |vm| vm.is_dirty.get()),
                undo_command: act(Self::undo).when(this, |vm| vm.undo_depth() > 0),
                select_marker_command: Command::with(this, Self::select_marker),
                set_hook_fade_command: Command::with(this, |vm: &Self, ms: Option<i32>| vm.edit(|markers| markers.hook_fade = ms)),
                play_hook_command: act(|vm| vm.test_marker(CueMarker::HookIn)),
                play_loop_command: act(|vm| vm.test_marker(CueMarker::LoopIn)),
                play_selected_command: act(|vm| vm.test_marker(vm.selected_marker.get())),
                nudge_command: with_ms(|vm, delta_ms| {
                    let marker = vm.selected_marker.get();
                    let from = vm.marker_value(marker).unwrap_or_else(|| vm.playhead_ms.get());
                    vm.move_marker(marker, from.saturating_add(delta_ms), false);
                }),
                set_at_playhead_command: act(|vm| vm.move_marker(vm.selected_marker.get(), vm.playhead_ms.get(), false)),
                reset_selected_command: act(|vm| vm.reset_marker(vm.selected_marker.get())),
                remove_selected_command: act(|vm| vm.remove_marker(vm.selected_marker.get())),
                set_gain_command: Command::with(this, Self::set_gain),
                nudge_gain_command: Command::with(this, |vm: &Self, delta_db: f64| {
                    vm.set_gain(((vm.gain_db() + delta_db) * 10.0).round_ties_even() / 10.0);
                }),
                reset_gain_command: act(Self::reset_gain),
                set_fade_out_command: Command::with(this, Self::set_fade_out),
                play_from_playhead_command: act(|vm| vm.play(vm.playhead_ms.get(), None)),
                play_from_selected_command: act(Self::play_from_selected),
                play_intro_command: act(Self::play_intro),
                play_segue_command: act(Self::play_segue),
                play_end_command: act(Self::play_end),
                stop_command: act(Self::stop_audition),
                return_to_start_command: act(Self::return_to_start),
                toggle_play_command: act(Self::toggle_play),
                zoom_in_command: act(|vm| vm.zoom(2.0, vm.playhead_ms.get())),
                zoom_out_command: act(|vm| vm.zoom(0.5, vm.playhead_ms.get())),
                zoom_all_command: act(Self::zoom_all),
                zoom_selected_command: act(Self::zoom_selected),
                move_marker_to_command: Command::with(this, |vm: &Self, to: Rc<MarkerMove>| {
                    vm.move_marker(to.marker, to.ms, to.continuing);
                }),
                end_drag_command: act(Self::end_gesture),
                seek_to_command: with_ms(Self::seek),
                scrub_to_command: with_ms(Self::scrub),
                zoom_at_command: Command::with(this, |vm: &Self, zoom: Rc<ZoomRequest>| vm.zoom(zoom.factor, zoom.anchor_ms)),
                scroll_by_command: with_ms(Self::scroll),
                center_view_at_command: with_ms(Self::center_view),
            }
        });
        clock.tick().on(&Rc::downgrade(&editor), Self::on_tick);
        editor
    }

    // ---- textes

    /// Pied : les erreurs de coherence tant qu'il y en a, sinon la derniere information.
    pub fn footer_text(&self) -> String {
        if self.has_errors() { self.errors_text() } else { self.status.get() }
    }

    pub fn wave_scale_text(&self) -> &'static str {
        if self.wave_normalized.get() {
            "vue normalisée : le pic du fichier occupe toute la hauteur"
        } else {
            "échelle 1:1 : la pleine hauteur est le niveau maximal"
        }
    }

    pub fn wave_tool_tip(&self) -> String {
        format!(
            "Clic = curseur (en lecture, la pré-écoute saute là) · glisser = parcourir · glisser un drapeau = déplacer le marqueur · molette = défiler · {} = \
             zoom · bande du haut = vue d'ensemble.\nZones : intro (cyan), extrait (rose), boucle (gris), outro (violet), enchaînement → fin (ambre), rampe = \
             fondu de sortie, sombre = avant le début et après la fin.\nOnde : {} (réglage dans « Avancé »).",
            shortcut_catalog::display_text("Ctrl+molette"),
            self.wave_scale_text()
        )
    }

    fn has_title(&self) -> bool {
        !self.title.with(String::is_empty) || !self.artist.with(String::is_empty)
    }

    /// « Artiste — Titre » ; l'editeur seul sans element.
    pub fn header_text(&self) -> String {
        if self.has_title() {
            time_text::item_label(&self.artist.get(), &self.title.get())
        } else {
            "Éditeur de cue".to_owned()
        }
    }

    pub fn external_change_text(&self) -> &'static str {
        sync_text::MODIFIED_ELSEWHERE
    }

    pub fn hook_text(&self) -> String {
        let (span, fade) = self
            .markers
            .with(|m| (m.span(CueMarker::HookIn, CueMarker::HookOut), m.hook_fade.unwrap_or(0)));
        span.map_or_else(
            || "aucun extrait".to_owned(),
            |(start, end)| {
                let (length, fade) = (seconds(end - start), seconds(fade));
                format!("{} → {} ({length}, fondu {fade})", cue_time::format(start), cue_time::format(end))
            },
        )
    }

    pub fn loop_text(&self) -> String {
        let span = self.markers.with(|m| m.span(CueMarker::LoopIn, CueMarker::LoopOut));
        span.map_or_else(
            || "pas de boucle".to_owned(),
            |(start, end)| format!("{} → {} ({})", cue_time::format(start), cue_time::format(end), seconds(end - start)),
        )
    }

    /// Sans enchainement, le moteur ne joue pas le fondu de sortie : le texte le dit au lieu de promettre un fondu.
    pub fn fade_out_text(&self) -> String {
        match (self.segue_ms(), self.fade_out_ms()) {
            (None, _) => "pas d'enchaînement : le titre va jusqu'à sa fin, sans fondu de sortie".to_owned(),
            (_, Some(fade)) if fade > 0 => format!("fondu de {} après l'enchaînement", seconds(fade)),
            _ => "aucun fondu : arrêt net à l'enchaînement".to_owned(),
        }
    }

    /// Valeur du fondu hors segments (« 2,5 s ») ; vide quand un segment la montre deja.
    pub fn fade_out_short_text(&self) -> String {
        let fade = self.fade_out_ms().unwrap_or(0);
        if FADE_OUT_SEGMENTS.contains(&fade) {
            String::new()
        } else {
            seconds(fade)
        }
    }

    pub fn gain_text(&self) -> String {
        let manual = if self.gain_is_manual() { " (manuel)" } else { "" };
        format!("{}{manual}", numbers::decibels(self.gain_db()))
    }

    pub fn zoom_text(&self) -> String {
        let (duration, length) = (self.duration_ms.get(), self.view_length_ms.get());
        if duration > 0 && length > 0 && length < duration {
            let factor = numbers::french(f64::from(duration) / f64::from(length), 1);
            format!("zoom ×{factor} · {} visibles", cue_time::format_short(length))
        } else {
            "tout le fichier".to_owned()
        }
    }

    /// Duree d'antenne : du debut a l'enchainement (ou a la fin), la mesure du moteur et du generateur.
    pub fn air_length_text(&self) -> String {
        let (cues, cue_out) = self.markers.with(|m| (m.effective(), m.cue_out()));
        cue_time::format(air_time::line_ms(ItemKind::Music, None, &cues, cue_out))
    }

    /// Duree jouee, du debut a la fin.
    pub fn effective_length_text(&self) -> String {
        cue_time::format(self.cue_out_ms().saturating_sub(self.cue_in_ms()))
    }

    pub fn duration_text(&self) -> String {
        cue_time::format(self.duration_ms.get())
    }

    pub fn transport_position_text(&self) -> String {
        cue_time::format(self.playhead_ms.get())
    }

    /// Reste jusqu'a la fin, ecrit comme sur le deck ; jamais negatif.
    pub fn remaining_text(&self) -> String {
        let left = self.cue_out_ms().saturating_sub(self.playhead_ms.get()).max(0);
        time_text::remaining(TimeSpan::from_millis(i64::from(left)))
    }

    // ---- marqueurs effectifs

    pub fn peaks(&self) -> Option<Rc<[u8]>> {
        self.peaks.get()
    }

    pub fn cue_in_ms(&self) -> i32 {
        self.markers.with(Markers::cue_in)
    }

    pub fn cue_out_ms(&self) -> i32 {
        self.markers.with(Markers::cue_out)
    }

    pub fn intro_end_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::IntroEnd)
    }

    pub fn outro_start_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::OutroStart)
    }

    pub fn segue_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::Segue)
    }

    pub fn intro2_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::Intro2)
    }

    pub fn intro3_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::Intro3)
    }

    pub fn hook_in_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::HookIn)
    }

    pub fn hook_out_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::HookOut)
    }

    pub fn hook_fade_ms(&self) -> Option<i32> {
        self.markers.with(|m| m.hook_fade)
    }

    pub fn loop_in_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::LoopIn)
    }

    pub fn loop_out_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::LoopOut)
    }

    pub fn anchor_ms(&self) -> Option<i32> {
        self.marker_value(CueMarker::Anchor)
    }

    pub fn fade_out_ms(&self) -> Option<i32> {
        self.markers.with(|m| m.fade_out)
    }

    pub fn gain_db(&self) -> f64 {
        self.markers.with(|m| m.gain_db)
    }

    pub fn gain_is_manual(&self) -> bool {
        self.markers.with(|m| m.gain_is_manual)
    }

    pub fn marker_value(&self, marker: CueMarker) -> Option<i32> {
        self.markers.with(|m| m.get(marker))
    }

    /// Le marqueur porte une surcharge manuelle.
    pub fn is_manual(&self, marker: CueMarker) -> bool {
        self.markers.with(|m| m.is_manual(marker))
    }

    /// Le marqueur est supprime : absent meme si l'analyse en propose un.
    pub fn is_none(&self, marker: CueMarker) -> bool {
        self.markers.with(|m| m.is_none(marker))
    }

    /// Valeur de l'analyse, quand elle en propose une.
    pub fn auto_value(&self, marker: CueMarker) -> Option<i32> {
        let duration = self.duration_ms.get();
        self.item.with(|item| {
            let auto = &item.as_ref()?.auto;
            match marker {
                CueMarker::CueIn => Some(auto.cue_in_ms),
                CueMarker::CueOut => Some(auto.cue_out_ms.unwrap_or(duration)),
                CueMarker::IntroEnd => auto.intro_end_ms,
                CueMarker::OutroStart => auto.outro_start_ms,
                CueMarker::Segue => auto.segue_ms,
                CueMarker::HookIn => auto.hook_in_ms,
                CueMarker::HookOut => auto.hook_out_ms,
                _ => None,
            }
        })
    }

    /// Pourquoi « Supprimer » n'est pas offert (serveur trop ancien) ; `None` quand il l'est.
    pub fn none_unavailable_reason(&self) -> Option<&'static str> {
        self.source.none_unavailable_reason()
    }

    /// Fin d'intro, outro ou enchainement qui a une valeur, dans un magasin qui sait enregistrer « aucun ».
    pub fn can_remove_marker(&self, marker: CueMarker) -> bool {
        self.has_item() && can_be_none(marker) && self.none_unavailable_reason().is_none() && self.marker_value(marker).is_some()
    }

    fn row(&self, marker: CueMarker) -> &MarkerRowViewModel {
        &self.marker_rows[marker as usize]
    }

    pub fn selected_marker_label(&self) -> &'static str {
        self.row(self.selected_marker.get()).label
    }

    fn refresh_rows(&self) {
        for row in &self.marker_rows {
            row.refresh();
        }
    }

    // ---- transport

    fn has_item(&self) -> bool {
        self.item.with(Option::is_some)
    }

    /// Identifiant de l'element ouvert.
    pub fn media_item_id(&self) -> Option<i64> {
        self.item.with(|item| item.as_ref().map(|item| item.media_item_id))
    }

    /// Bus PFL disponible et fichier lisible sur ce poste.
    pub fn can_audition(&self) -> bool {
        self.is_file_ready.get() && self.audition.is_available()
    }

    pub fn is_downloading(&self) -> bool {
        self.is_downloading.get()
    }

    pub fn transport_state(&self) -> CueTransportState {
        if self.is_downloading.get() {
            CueTransportState::Downloading
        } else if !self.can_audition() {
            CueTransportState::Unavailable
        } else if self.is_playing.get() {
            CueTransportState::Playing
        } else {
            CueTransportState::Ready
        }
    }

    pub fn is_transport_enabled(&self) -> bool {
        matches!(self.transport_state(), CueTransportState::Ready | CueTransportState::Playing)
    }

    /// Pourquoi la pre-ecoute est indisponible ; vide quand elle l'est.
    pub fn unavailable_reason(&self) -> &'static str {
        if self.can_audition() {
            ""
        } else if !self.audition.is_available() {
            "pas de sortie PFL sur ce poste"
        } else if !self.has_item() {
            "aucun élément chargé"
        } else {
            "fichier absent sur ce poste"
        }
    }

    /// Phrase du transport quand il ne peut pas jouer ; vide quand tout va bien.
    pub fn transport_text(&self) -> String {
        match self.transport_state() {
            CueTransportState::Downloading => "Téléchargement du fichier…".to_owned(),
            CueTransportState::Unavailable => format!("Pré-écoute indisponible : {}", self.unavailable_reason()),
            _ => String::new(),
        }
    }

    // ---- chargement, enregistrement

    /// Marqueurs du magasin, et si leur fichier se lit sur ce poste.
    async fn read(&self, id: i64) -> Result<Option<(MediaCueDto, bool)>> {
        let Some(dto) = self.source.get(id).await? else {
            return Ok(None);
        };
        let is_ready = is_readable(&dto).await;
        Ok(Some((dto, is_ready)))
    }

    /// Charge un element. Le magasin peut devoir telecharger le fichier : pendant ce temps le transport est grise et le dit.
    pub async fn load(&self, media_item_id: i64) {
        self.stop_audition();
        self.is_busy.set(true);
        self.is_downloading.set(true);
        match self.read(media_item_id).await {
            Ok(Some((dto, is_ready))) => {
                self.apply(dto, is_ready);
                self.status.set("");
            }
            Ok(None) => {
                self.status.set("Élément introuvable");
            }
            Err(error) => {
                self.status.set(format!("Échec du chargement : {error}"));
            }
        }
        self.is_busy.set(false);
        self.is_downloading.set(false);
    }

    /// La mediatheque a change ailleurs : les marqueurs sont relus. Rien d'enregistre ici : ils remplacent l'affichage, zoom et curseur gardes. Des marqueurs
    /// modifies ici, ou une ecoute en cours : rien n'est ecrase, le bandeau le dit.
    pub async fn on_external_change(&self) {
        let Some(current) = self.item.get().filter(|_| !self.is_busy.get()) else {
            return;
        };
        let Ok(Some((dto, is_ready))) = self.read(current.media_item_id).await else {
            return;
        };
        let is_open = self.item.with(|item| item.as_ref().is_some_and(|item| Rc::ptr_eq(item, &current)));
        let is_same = dto.effective == current.effective
            && dto.manual == current.manual
            && dto.title == current.title
            && dto.artist == current.artist;
        if !is_open || is_same {
            return;
        }
        if self.is_dirty.get() || self.is_playing.get() {
            self.has_external_change.set(true);
        } else {
            self.apply_keeping_view(dto, is_ready);
        }
    }

    /// La version du serveur remplace les marqueurs modifies ici (l'ecran a demande).
    pub async fn reload_from_server(&self) {
        let Some(id) = self.media_item_id() else { return };
        self.stop_audition();
        match self.read(id).await {
            Ok(Some((dto, is_ready))) => self.apply_keeping_view(dto, is_ready),
            Ok(None) => {}
            Err(error) => {
                self.status.set(format!("Échec du chargement : {error}"));
            }
        }
    }

    fn apply_keeping_view(&self, dto: MediaCueDto, is_ready: bool) {
        let (start, length, playhead) = (self.view_start_ms.get(), self.view_length_ms.get(), self.playhead_ms.get());
        let duration = dto.duration_ms;
        self.apply(dto, is_ready);
        self.view_length_ms.set(length.min(duration.max(1000)).max(1000));
        self.scroll_to(start);
        self.playhead_ms.set(within(playhead, duration));
        self.has_external_change.set(false);
    }

    fn apply(&self, dto: MediaCueDto, is_ready: bool) {
        let loudness = dto.loudness_lufs.map(|loudness| {
            let sign = if loudness < 0.0 { time_text::MINUS } else { "" };
            let gain = numbers::decibels(f64::from(dto.effective.gain_db));
            format!("{sign}{} LUFS (gain {gain})", numbers::french_fixed(loudness.abs(), 1))
        });
        self.loudness_text.set(loudness.unwrap_or_else(|| "non analysée".to_owned()));
        let replay_gain = dto.replay_gain_db.map(|gain| format!("ReplayGain {}", numbers::decibels(gain)));
        self.replay_gain_text.set(replay_gain.unwrap_or_default());
        let waveform = dto.waveform.as_ref();
        self.peaks.set(waveform.map(|waveform| Rc::from(waveform.peaks.as_slice())));
        self.ms_per_column
            .set(waveform.map_or(DEFAULT_MS_PER_COLUMN, |waveform| waveform.ms_per_column));
        self.title.set(dto.title.as_str());
        self.artist.set(dto.artist.as_str());
        self.file_path.set(dto.file_path.as_str());
        self.duration_ms.set(dto.duration_ms);
        self.is_file_ready.set(is_ready);
        self.item.set(Some(Rc::new(dto)));
        self.show_item();
    }

    /// Repart des marqueurs de l'element : rien d'annulable, rien a enregistrer, tout le fichier visible.
    fn show_item(&self) {
        let Some(item) = self.item.get() else { return };
        let markers = Markers::of(&item);
        let cue_in = markers.cue_in();
        self.loaded.replace(markers.clone());
        self.markers.set(markers);
        self.zoom_all();
        self.playhead_ms.set(cue_in);
        self.play_start_ms.set(cue_in);
        self.undo.set(Vec::new());
        self.dragged.set(None);
        self.loop_armed.set(false);
        self.is_dirty.set(false);
        self.validate();
    }

    fn validate(&self) {
        let errors = cue_rules::validate(&self.markers.with(Markers::effective), self.duration_ms.get());
        self.errors.set(errors);
        self.refresh_rows();
    }

    pub fn has_errors(&self) -> bool {
        self.errors.with(|errors| !errors.is_empty())
    }

    /// Ce qui est incoherent, dans le vocabulaire du poste.
    pub fn errors_text(&self) -> String {
        self.errors
            .with(|errors| errors.iter().map(|error| say(error)).collect::<Vec<_>>().join(" "))
    }

    async fn save(&self) {
        let Some(item) = self.item.get() else { return };
        self.is_busy.set(true);
        let manual = self.markers.with(|m| m.manual(&item.auto));
        match self.source.save(item.media_item_id, manual).await {
            Ok(dto) => {
                let is_ready = is_readable(&dto).await;
                self.apply(dto, is_ready);
                self.status.set("Marqueurs enregistrés");
            }
            Err(error) => {
                self.status.set(format!("Échec de l'enregistrement : {error}"));
            }
        }
        self.is_busy.set(false);
    }

    /// Entrée : enregistre s'il y a de quoi, puis ferme. Un enregistrement en echec garde l'editeur ouvert.
    async fn save_and_close(&self) {
        if self.is_dirty.get() {
            self.save().await;
            if self.is_dirty.get() {
                return;
            }
        }
        self.close();
    }

    /// Échap, Fermer : arrete la pre-ecoute puis demande la fermeture ; l'ecran confirme s'il reste des modifications.
    pub fn close(&self) {
        self.stop_audition();
        self.close_requested.raise(&());
    }

    /// Revient a l'etat charge ou enregistre.
    fn revert_all(&self) {
        if self.has_item() {
            self.show_item();
            self.status.set("Modifications annulées");
        }
    }

    // ---- annulation pas a pas

    pub fn undo_depth(&self) -> usize {
        self.undo.with(Vec::len)
    }

    /// A appeler avant toute modification. Un glisser continu du meme marqueur n'empile qu'une fois.
    fn push_undo(&self, dragged: Option<CueMarker>) {
        if dragged.is_some() && self.dragged.get() == dragged {
            return;
        }
        self.dragged.set(dragged);
        let before = self.markers.get();
        self.undo.update(|undo| {
            undo.push(before);
            if undo.len() > MAX_UNDO {
                undo.remove(0);
            }
        });
    }

    /// Fin d'un glisser : le prochain deplacement du meme marqueur fera une nouvelle entree.
    pub fn end_gesture(&self) {
        self.dragged.set(None);
    }

    /// Une modification, annulable.
    fn edit(&self, change: impl FnOnce(&mut Markers)) {
        self.push_undo(None);
        self.change(change);
    }

    fn change(&self, change: impl FnOnce(&mut Markers)) {
        self.markers.update(change);
        self.is_dirty.set(true);
        self.validate();
    }

    /// Ctrl+Z : annule la derniere modification (un glisser complet compte pour une).
    pub fn undo(&self) {
        let mut before = None;
        self.undo.update(|undo| before = undo.pop());
        let Some(before) = before else { return };
        self.dragged.set(None);
        let is_dirty = before != *self.loaded.borrow();
        self.markers.set(before);
        self.is_dirty.set(is_dirty);
        self.validate();
        let left = self.undo_depth();
        self.status.set(if left > 0 {
            format!("Annulé ({left} restant{})", if left > 1 { "s" } else { "" })
        } else {
            "Annulé".to_owned()
        });
    }

    // ---- edition des marqueurs

    pub fn select_marker(&self, marker: CueMarker) {
        self.selected_marker.set(marker);
        self.refresh_rows();
    }

    /// La ligne precedente ou suivante, en boucle.
    pub fn select_adjacent_marker(&self, direction: i32) {
        let count = ALL_MARKERS.len() as i32;
        let next = (self.selected_marker.get() as i32 + direction).rem_euclid(count);
        self.select_marker(ALL_MARKERS[next as usize]);
    }

    /// Deplace un marqueur, dans le fichier ; les autres sont pousses si besoin. `continuing` : un pas d'un glisser en cours.
    pub fn move_marker(&self, marker: CueMarker, ms: i32, continuing: bool) {
        self.push_undo(continuing.then_some(marker));
        let ms = within(ms, self.duration_ms.get());
        self.change(|markers| markers.place(marker, ms));
    }

    /// « Revenir à l'automatique » : la valeur de l'analyse, ou rien si elle n'en propose pas.
    pub fn reset_marker(&self, marker: CueMarker) {
        let Some(item) = self.item.get() else { return };
        self.loop_armed.set(false);
        let duration = self.duration_ms.get();
        self.edit(|markers| markers.reset(marker, &item.auto, duration));
    }

    /// « Supprimer » : la fin d'intro, l'outro ou l'enchainement n'existe plus pour ce titre, meme si l'analyse en propose un. Pour un autre marqueur, ou face a
    /// un serveur trop ancien, le geste revient a l'automatique et le statut dit pourquoi.
    pub fn remove_marker(&self, marker: CueMarker) {
        if !self.has_item() {
            return;
        }
        if !can_be_none(marker) {
            self.reset_marker(marker);
            return;
        }
        let label = self.row(marker).label;
        if let Some(reason) = self.none_unavailable_reason() {
            self.reset_marker(marker);
            self.status.set(format!("{label} : retour à l'automatique. {reason}"));
            return;
        }
        if self.marker_value(marker).is_none() {
            self.status.set(format!("{label} : aucun marqueur à supprimer"));
            return;
        }
        self.edit(|markers| markers.remove(marker));
        let consequence = if marker == CueMarker::Segue {
            " : le titre ira jusqu'à sa fin"
        } else {
            ""
        };
        self.status.set(format!("{}{consequence}", removed_text(marker)));
    }

    /// Ecoute d'un marqueur, comme a l'antenne : debut = 5 s a partir de lui ; fin = 5 s jusqu'a lui ; enchainement et outro = 3 s avant, jusqu'a la fin ;
    /// extrait et boucle = le passage entier ; autres = 3 s avant, 2 s apres.
    pub fn test_marker(&self, marker: CueMarker) {
        let Some(at) = self.marker_value(marker) else {
            self.status.set("Marqueur non posé");
            return;
        };
        let (cue_in, cue_out) = (self.cue_in_ms(), self.cue_out_ms());
        let span = match marker {
            CueMarker::HookIn | CueMarker::HookOut => self.markers.with(|m| m.span(CueMarker::HookIn, CueMarker::HookOut)),
            CueMarker::LoopIn | CueMarker::LoopOut => self.markers.with(|m| m.span(CueMarker::LoopIn, CueMarker::LoopOut)),
            _ => None,
        };
        let (start, end) = match marker {
            CueMarker::CueIn => (at, cue_out.min(at + 5000)),
            CueMarker::CueOut => (cue_in.max(at - 5000), at),
            CueMarker::Segue | CueMarker::OutroStart => (cue_in.max(at - 3000), cue_out),
            _ => span.unwrap_or((cue_in.max(at - 3000), cue_out.min(at + 2000))),
        };
        self.play(start, Some(end));
    }

    fn set_gain(&self, db: f64) {
        self.edit(|markers| {
            markers.gain_db = db.clamp(-30.0, 20.0);
            markers.gain_is_manual = true;
        });
    }

    fn reset_gain(&self) {
        let Some(item) = self.item.get() else { return };
        self.edit(|markers| {
            markers.gain_db = f64::from(item.auto.gain_db);
            markers.gain_is_manual = false;
        });
    }

    /// Segment de fondu de sortie ; la valeur deja active ne change rien.
    fn set_fade_out(&self, ms: Option<i32>) {
        if self.fade_out_ms().unwrap_or(0) != ms.unwrap_or(0) {
            self.edit(|markers| markers.fade_out = ms);
        }
    }

    // ---- curseur et pose au clavier

    /// Deplace le curseur ; en lecture, la pre-ecoute repart de la.
    pub fn nudge_cursor(&self, delta_ms: i32) {
        self.seek(self.playhead_ms.get().saturating_add(delta_ms));
    }

    /// Pose un marqueur au curseur et le choisit.
    pub fn set_marker_at_cursor(&self, marker: CueMarker) {
        self.select_marker(marker);
        self.move_marker(marker, self.playhead_ms.get(), false);
        let at = self.marker_value(marker).unwrap_or_else(|| self.playhead_ms.get());
        self.status
            .set(format!("{} au curseur : {}", self.selected_marker_label(), cue_time::format(at)));
    }

    /// N : le prochain point d'intro libre ; ensuite INTRO 3 est deplace.
    pub fn next_intro_at_cursor(&self) {
        self.set_marker_at_cursor(if self.intro_end_ms().is_none() {
            CueMarker::IntroEnd
        } else if self.intro2_ms().is_none() {
            CueMarker::Intro2
        } else {
            CueMarker::Intro3
        });
    }

    /// L : premiere pression = debut de boucle au curseur, seconde = fin de boucle.
    pub fn loop_at_cursor(&self) {
        if self.loop_armed.get() && self.loop_in_ms().is_some() {
            self.set_marker_at_cursor(CueMarker::LoopOut);
            self.loop_armed.set(false);
            self.status.set(format!("Boucle : {}", self.loop_text()));
        } else {
            self.set_marker_at_cursor(CueMarker::LoopIn);
            self.loop_armed.set(true);
            self.status.set("Début de boucle posé · L pose la fin de boucle au curseur");
        }
    }

    /// F : le fondu de sortie, qui part de l'enchainement, s'arrete au curseur ; un curseur avant l'enchainement donne une coupe nette.
    pub fn fade_out_to_cursor(&self) {
        let segue = self.segue_ms().unwrap_or_else(|| self.cue_out_ms());
        let length = (self.playhead_ms.get() - segue).clamp(MIN_FADE_MS, MAX_FADE_MS);
        self.set_fade_out(Some(length));
        self.status.set(if length > 0 {
            format!("Fondu de sortie : {} (de l'enchaînement au curseur)", seconds(length))
        } else {
            "Aucun fondu : arrêt net à l'enchaînement (curseur avant l'enchaînement)".to_owned()
        });
    }

    // ---- pre-ecoute

    /// Ecoute exactement a partir du marqueur choisi, sans avance.
    pub fn play_from_selected(&self) {
        match self.marker_value(self.selected_marker.get()) {
            Some(at) => self.play(at, None),
            None => {
                self.status.set("Marqueur non posé");
            }
        }
    }

    pub fn play_intro(&self) {
        let end = self.intro_end_ms().unwrap_or_else(|| self.cue_out_ms());
        self.play(self.cue_in_ms(), Some(end));
    }

    /// La sortie comme a l'antenne : 3 s avant l'enchainement, jusqu'a la fin.
    pub fn play_segue(&self) {
        let cue_out = self.cue_out_ms();
        let from = self.segue_ms().unwrap_or(cue_out) - ENDING_PREVIEW_MS;
        self.play(self.cue_in_ms().max(from), Some(cue_out));
    }

    /// Les 5 dernieres secondes.
    pub fn play_end(&self) {
        let cue_out = self.cue_out_ms();
        self.play(self.cue_in_ms().max(cue_out - SEGUE_PREVIEW_MS), Some(cue_out));
    }

    /// Arrete la pre-ecoute sans condition, que l'editeur la croie en cours ou non. Le curseur reste ou il est.
    pub fn stop_audition(&self) {
        self.audition.stop();
        self.is_playing.set(false);
    }

    /// L'editeur se ferme : plus d'ecoute, plus de tic. Sans effet la deuxieme fois.
    pub fn dispose(&self) {
        if !self.is_disposed.replace(true) {
            self.stop_audition();
        }
    }

    /// ⏹ : arrete et ramene le curseur la ou la derniere lecture a demarre.
    fn return_to_start(&self) {
        self.stop_audition();
        self.playhead_ms.set(within(self.play_start_ms.get(), self.duration_ms.get()));
        self.ensure_visible();
    }

    /// Espace : lecture depuis le curseur, ou pause.
    pub fn toggle_play(&self) {
        if self.is_playing.get() {
            self.stop_audition();
        } else {
            self.play(self.playhead_ms.get(), None);
        }
    }

    fn play(&self, start_ms: i32, end_ms: Option<i32>) {
        if self.is_downloading.get() {
            self.status.set("Téléchargement du fichier en cours, pré-écoute dans un instant");
            return;
        }
        if !self.can_audition() {
            self.status.set(format!("Pré-écoute indisponible : {}", self.unavailable_reason()));
            return;
        }
        let path = self.file_path.get();
        if let Err(error) = self.audition.play(&path, start_ms, end_ms, self.gain_db() as f32) {
            self.stop_audition();
            self.status.set(format!("Pré-écoute impossible : {error}"));
            return;
        }
        self.playhead_ms.set(start_ms);
        self.play_start_ms.set(start_ms);
        self.is_playing.set(true);
        self.status.set("");
    }

    pub fn seek(&self, ms: i32) {
        self.scrub(ms);
        if self.is_playing.get() {
            self.play(self.playhead_ms.get(), None);
        }
        self.ensure_visible();
    }

    /// Glisser du curseur : la lecture n'est pas relancee a chaque pixel.
    pub fn scrub(&self, ms: i32) {
        self.playhead_ms.set(within(ms, self.duration_ms.get()));
    }

    fn on_tick(&self, tick: &Tick) {
        if self.is_disposed.get() {
            return;
        }
        if self.is_playing.get() && !self.audition.is_playing() {
            self.is_playing.set(false);
        }
        if !self.is_playing.get() {
            if !self.meter.is_silent() {
                self.meter.update((0.0, 0.0), tick.delta);
            }
            return;
        }
        self.meter.update(self.audition.peak(), tick.delta);
        let playhead = self.audition.position_ms();
        self.playhead_ms.set(playhead);
        // La tete depasse 90 % de la fenetre : la fenetre saute pour la remettre a 10 %.
        let (start, length) = (self.view_start_ms.get(), self.view_length_ms.get());
        if f64::from(playhead) > f64::from(start) + f64::from(length) * 0.9 {
            self.scroll_to(playhead - length / 10);
        }
    }

    /// Le curseur sorti de la fenetre visible la recale, sans changer le zoom.
    fn ensure_visible(&self) {
        let (ms, start, length) = (self.playhead_ms.get(), self.view_start_ms.get(), self.view_length_ms.get());
        if length > 0 && !(start..=start.saturating_add(length)).contains(&ms) {
            self.scroll_to(ms - length / 10);
        }
    }

    // ---- zoom

    fn scroll_to(&self, start_ms: i32) {
        let last = self.duration_ms.get().saturating_sub(self.view_length_ms.get());
        self.view_start_ms.set(within(start_ms, last));
    }

    /// Change le zoom en gardant `anchor_ms` a sa place, dans le fichier.
    pub fn zoom(&self, factor: f64, anchor_ms: i32) {
        let (start, length) = (f64::from(self.view_start_ms.get()), f64::from(self.view_length_ms.get()));
        let duration = f64::from(self.duration_ms.get());
        let zoomed = (length / factor).clamp(2000.0, duration.max(2000.0)) as i32;
        let anchor = f64::from(anchor_ms);
        let place = if length == 0.0 {
            0.5
        } else {
            ((anchor - start) / length).clamp(0.0, 1.0)
        };
        self.view_length_ms.set(zoomed);
        let last = (duration - f64::from(zoomed)).max(0.0);
        self.view_start_ms.set((anchor - place * f64::from(zoomed)).clamp(0.0, last) as i32);
    }

    pub fn scroll(&self, delta_ms: i32) {
        self.scroll_to(self.view_start_ms.get().saturating_add(delta_ms));
    }

    /// Bande de survol : centre la fenetre visible sur un instant.
    pub fn center_view(&self, ms: i32) {
        self.scroll_to(ms.saturating_sub(self.view_length_ms.get() / 2));
    }

    pub fn zoom_all(&self) {
        self.view_start_ms.set(0);
        self.view_length_ms.set(self.duration_ms.get().max(1000));
    }

    /// Les 20 s autour du marqueur choisi.
    pub fn zoom_selected(&self) {
        let marker = self.selected_marker.get();
        let center = self.marker_value(marker).unwrap_or_else(|| self.playhead_ms.get());
        self.view_length_ms.set(self.duration_ms.get().clamp(1000, 20_000));
        self.center_view(center);
    }
}

fn seconds(ms: i32) -> String {
    time_text::seconds_ms(i64::from(ms), 1)
}

/// Le fichier de l'element se lit sur ce poste.
async fn is_readable(dto: &MediaCueDto) -> bool {
    let path = dto.file_path.clone();
    !path.is_empty() && blocking(move || Path::new(&path).is_file()).await.unwrap_or(false)
}
