use std::{
    fmt,
    rc::{Rc, Weak},
};

use chrono::NaiveDateTime;
use radio_audio::TimeSpan;
use radio_contracts::{MediaCueDto, cue_rules};
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use crate::{
    local_time::plus,
    numbers,
    view_models::{DeckState, DeckVisualState, ItemType, PlaylistItemViewModel, time_text, transport_lock},
};

type DeckAction = Rc<dyn Fn(&Rc<DeckViewModel>)>;
type GainAction = Rc<dyn Fn(&Rc<DeckViewModel>, f64)>;

/// Callbacks d'un deck vers le ViewModel principal (aucune logique d'antenne ici).
#[derive(Clone)]
pub struct DeckActions {
    pub play: DeckAction,
    pub stop: DeckAction,
    pub fade: DeckAction,
    pub pause: Option<DeckAction>,
    pub pfl: Option<DeckAction>,
    pub gain: Option<GainAction>,
}

impl DeckActions {
    pub fn new(
        play: impl Fn(&Rc<DeckViewModel>) + 'static,
        stop: impl Fn(&Rc<DeckViewModel>) + 'static,
        fade: impl Fn(&Rc<DeckViewModel>) + 'static,
    ) -> Self {
        Self {
            play: Rc::new(play),
            stop: Rc::new(stop),
            fade: Rc::new(fade),
            pause: None,
            pfl: None,
            gain: None,
        }
    }
}

impl fmt::Debug for DeckActions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeckActions")
    }
}

/// Un player (deck) tel que vu par l'animateur : element, etat, compteurs, forme d'onde, niveaux, pause, PFL, fader. Les niveaux, l'heure et la forme d'onde
/// sont poses par le ViewModel principal, qui recoit aussi ses commandes. Tout ce que la carte affiche est calcule ici.
#[derive(Debug)]
pub struct DeckViewModel {
    this: Weak<Self>,
    actions: DeckActions,
    pub name: String,
    pub hotkey_hint: String,
    pub item: Observable<Option<Rc<PlaylistItemViewModel>>>,
    pub state: Observable<DeckState>,
    /// Un seul player a l'antenne a la fois : PLAY est refuse tant que l'autre deck joue.
    pub is_blocked: Observable<bool>,
    /// Nom du deck qui tient l'antenne quand celui-ci est bloque.
    pub blocked_by: Observable<String>,
    /// AUTO verrouille le transport : PLAY, PAUSE / REPRENDRE, FADE et STOP du deck sont desactives, avec la phrase du verrou en infobulle ; PFL reste actif.
    pub is_transport_locked: Observable<bool>,
    /// Le compte n'a pas le droit de piloter : la phrase qui le dit. Les boutons de transport du deck se grisent, le son continue.
    pub right_refusal: Observable<Option<String>>,
    pub position: Observable<TimeSpan>,
    /// Heure courante, posee a chaque tic : sert a projeter l'heure de fin de l'element a l'antenne.
    pub now: Observable<Option<NaiveDateTime>>,
    /// Antenne en pause : le badge du deck a l'antenne devient PAUSE.
    pub is_paused: Observable<bool>,
    /// Raccourcis ecrits sur les boutons ; vide : pas de rappel.
    pub play_hint: Observable<String>,
    pub fade_hint: Observable<String>,
    pub stop_hint: Observable<String>,
    /// Allume tant que la pre-ecoute de cet element tourne.
    pub is_pfl_playing: Observable<bool>,
    /// Niveaux en dBFS ; `LEVEL_FLOOR_DB` : silence.
    pub peak_left_db: Observable<f64>,
    pub peak_right_db: Observable<f64>,
    pub rms_left_db: Observable<f64>,
    pub rms_right_db: Observable<f64>,
    /// Forme d'onde : pics du media, marqueurs effectifs.
    pub waveform_peaks: Observable<Option<Rc<[u8]>>>,
    pub waveform_ms_per_column: Observable<i32>,
    pub waveform_duration_ms: Observable<i32>,
    pub cue_in_ms: Observable<i32>,
    pub cue_out_ms: Observable<i32>,
    pub intro_end_ms: Observable<Option<i32>>,
    pub outro_start_ms: Observable<Option<i32>>,
    pub segue_ms: Observable<Option<i32>>,
    /// Points de parole de l'intro (ms depuis le cue-in) ; a defaut, l'intro unique de la ligne.
    intro_points_ms: Observable<Vec<i32>>,
    /// Le fader agit (studio local seulement).
    pub fader_enabled: Observable<bool>,
    pub gain_db: Observable<f64>,
    pub play_command: Command,
    pub stop_command: Command,
    pub fade_command: Command,
    pub pause_command: Command,
    pub pfl_command: Command,
}

bindable!(DeckViewModel {
    name, hotkey_hint, item, state, is_blocked, blocked_by, is_transport_locked, right_refusal, fn transport_tool_tip, fn blocked_text, fn has_blocked_text,
    fn has_item, fn title, fn artist, fn item_label, fn type_label, fn item_type, fn is_on_air, fn is_ready, fn is_error, fn state_kind, fn state_tone,
    fn state_badge_text, fn state_label, fn progress, fn remaining_text, fn duration_text, fn time_text, fn remaining_tone, fn end_time_text, fn info_text,
    fn position_text, fn time_caption, fn start_text, fn has_start_text, fn intro_length_text, fn has_intro_length, fn is_in_intro, fn intro_label,
    fn intro_seconds_text, fn show_intro_chip, fn intro_countdown_text, fn show_segue_chip, fn show_outro_chip, is_paused, fn show_pause, fn pause_label,
    fn play_label, play_hint, fade_hint, stop_hint, fn play_hint_text, is_pfl_playing, peak_left_db, peak_right_db, rms_left_db, rms_right_db, fn waveform_peaks,
    waveform_ms_per_column, waveform_duration_ms, cue_in_ms, cue_out_ms, intro_end_ms, outro_start_ms, segue_ms, fn has_waveform, fn show_progress_bar,
    fn waveform_placeholder, fn view_length_ms, fn playhead_ms, fader_enabled, gain_db, fn show_fader, fn gain_text, play_command, stop_command, fade_command,
    pause_command, pfl_command,
});

impl DeckViewModel {
    pub const LEVEL_FLOOR_DB: f64 = -60.0;
    /// Sous 10 s le temps restant passe en avertissement (ambre), sous 3 s en critique (rouge) : couleur fixe, jamais de clignotement.
    pub const WARNING_THRESHOLD: TimeSpan = TimeSpan::from_secs(10);
    pub const CRITICAL_THRESHOLD: TimeSpan = TimeSpan::from_secs(3);

    pub fn new(name: &str, hotkey_hint: &str, actions: DeckActions) -> Rc<Self> {
        let floor = || Observable::new(Self::LEVEL_FLOOR_DB);
        let command = |this: &Weak<Self>, run: fn(&Self), can: fn(&Self) -> bool| Command::new(this, run).when(this, can);
        let deck = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            actions,
            name: name.to_owned(),
            hotkey_hint: hotkey_hint.to_owned(),
            item: Observable::default(),
            state: Observable::default(),
            is_blocked: Observable::default(),
            blocked_by: Observable::default(),
            is_transport_locked: Observable::default(),
            right_refusal: Observable::default(),
            position: Observable::default(),
            now: Observable::default(),
            is_paused: Observable::default(),
            play_hint: Observable::default(),
            fade_hint: Observable::default(),
            stop_hint: Observable::default(),
            is_pfl_playing: Observable::default(),
            peak_left_db: floor(),
            peak_right_db: floor(),
            rms_left_db: floor(),
            rms_right_db: floor(),
            waveform_peaks: Observable::default(),
            waveform_ms_per_column: Observable::new(20),
            waveform_duration_ms: Observable::default(),
            cue_in_ms: Observable::default(),
            cue_out_ms: Observable::default(),
            intro_end_ms: Observable::default(),
            outro_start_ms: Observable::default(),
            segue_ms: Observable::default(),
            intro_points_ms: Observable::default(),
            fader_enabled: Observable::default(),
            gain_db: Observable::default(),
            play_command: command(this, |deck| deck.run(&deck.actions.play), Self::can_play),
            stop_command: command(this, |deck| deck.run(&deck.actions.stop), Self::can_stop_or_fade),
            fade_command: command(this, |deck| deck.run(&deck.actions.fade), Self::can_stop_or_fade),
            pause_command: command(
                this,
                |deck| deck.actions.pause.iter().for_each(|pause| deck.run(pause)),
                Self::can_pause,
            ),
            pfl_command: command(this, |deck| deck.actions.pfl.iter().for_each(|pfl| deck.run(pfl)), Self::can_pfl),
        });
        deck.gain_db.changed(&deck.this, |deck, gain| {
            if let Some((change, deck)) = deck.actions.gain.as_ref().zip(deck.this.upgrade()) {
                change(&deck, *gain);
            }
        });
        deck
    }

    fn run(&self, action: &DeckAction) {
        if let Some(deck) = self.this.upgrade() {
            action(&deck);
        }
    }

    fn with_item<R: Default>(&self, read: impl FnOnce(&PlaylistItemViewModel) -> R) -> R {
        self.item.with(|item| item.as_deref().map(read)).unwrap_or_default()
    }

    /// Infobulle des boutons de transport : le droit manquant, la phrase du verrou en AUTO, aucune sinon.
    pub fn transport_tool_tip(&self) -> Option<String> {
        self.right_refusal
            .get()
            .or_else(|| self.is_transport_locked.get().then(transport_lock::hint))
    }

    /// Note d'exclusivite, en texte attenue sous le temps du deck pret (ce n'est pas une alarme).
    pub fn blocked_text(&self) -> String {
        if self.is_blocked.get() && self.is_ready() {
            format!("attend la fin du deck {}", self.blocked_by.get())
        } else {
            String::new()
        }
    }

    pub fn has_blocked_text(&self) -> bool {
        !self.blocked_text().is_empty()
    }

    pub fn has_item(&self) -> bool {
        self.item.with(Option::is_some)
    }

    pub fn title(&self) -> String {
        self.item
            .with(|item| item.as_ref().map_or_else(|| "—".to_owned(), |item| item.title.clone()))
    }

    pub fn artist(&self) -> String {
        self.with_item(|item| item.artist.clone())
    }

    /// Nom complet de l'element charge : infobulle du titre, jamais coupe.
    pub fn item_label(&self) -> String {
        self.with_item(PlaylistItemViewModel::item_label)
    }

    pub fn type_label(&self) -> &'static str {
        self.with_item(PlaylistItemViewModel::type_label)
    }

    pub fn item_type(&self) -> Option<ItemType> {
        self.with_item(|item| Some(item.type_))
    }

    pub fn is_on_air(&self) -> bool {
        matches!(self.state.get(), DeckState::Playing | DeckState::Fading)
    }

    pub fn is_ready(&self) -> bool {
        self.state.get() == DeckState::Ready
    }

    pub fn is_error(&self) -> bool {
        self.state.get() == DeckState::Error
    }

    /// Etat de la carte : l'etat moteur croise avec la pause.
    pub fn state_kind(&self) -> DeckVisualState {
        match self.state.get() {
            DeckState::Playing | DeckState::Fading if self.is_paused.get() => DeckVisualState::Paused,
            DeckState::Playing => DeckVisualState::OnAir,
            DeckState::Fading => DeckVisualState::Fading,
            DeckState::Ready => DeckVisualState::Ready,
            DeckState::Loading => DeckVisualState::Loading,
            DeckState::Error => DeckVisualState::Error,
            DeckState::Empty => DeckVisualState::Empty,
        }
    }

    /// Famille de couleur de la carte (cles Brush.Deck.*).
    pub fn state_tone(&self) -> &'static str {
        match self.state_kind() {
            DeckVisualState::OnAir => "OnAir",
            DeckVisualState::Ready => "Ready",
            DeckVisualState::Paused | DeckVisualState::Fading => "Paused",
            DeckVisualState::Error => "Error",
            DeckVisualState::Loading | DeckVisualState::Empty => "Empty",
        }
    }

    /// Badge d'etat, toujours ecrit (la couleur ne porte jamais seule l'information).
    pub fn state_badge_text(&self) -> &'static str {
        match self.state_kind() {
            DeckVisualState::OnAir => "ON AIR",
            DeckVisualState::Paused => "PAUSE",
            DeckVisualState::Fading => "FONDU",
            DeckVisualState::Ready => "PRÊT",
            DeckVisualState::Loading => "CHARGEMENT",
            DeckVisualState::Error => "ERREUR",
            DeckVisualState::Empty => "VIDE",
        }
    }

    pub fn state_label(&self) -> &'static str {
        self.state_badge_text()
    }

    pub fn progress(&self) -> f64 {
        self.with_item(|item| {
            if item.duration <= TimeSpan::ZERO {
                0.0
            } else {
                (self.position.get().ticks() as f64 / item.duration.ticks() as f64).clamp(0.0, 1.0)
            }
        })
    }

    pub fn remaining(&self) -> TimeSpan {
        self.with_item(|item| item.duration - self.position.get())
    }

    /// Temps restant signe : « −3:26 », dixiemes seulement sous 10 s (« −7.9 »).
    pub fn remaining_text(&self) -> String {
        if self.has_item() {
            time_text::remaining(self.remaining())
        } else {
            String::new()
        }
    }

    pub fn duration_text(&self) -> String {
        self.with_item(PlaylistItemViewModel::duration_text)
    }

    /// Ce que le grand compteur affiche : le reste a l'antenne (pause et fondu compris), la duree sinon.
    pub fn time_text(&self) -> String {
        if self.is_on_air() {
            self.remaining_text()
        } else {
            self.duration_text()
        }
    }

    pub fn remaining_tone(&self) -> &'static str {
        match self.remaining() {
            _ if !self.is_on_air() || !self.has_item() => "Normal",
            left if left < Self::CRITICAL_THRESHOLD => "Critical",
            left if left < Self::WARNING_THRESHOLD => "Warning",
            _ => "Normal",
        }
    }

    /// Heure de fin projetee de l'element a l'antenne (« fin 13:47:12 »).
    pub fn end_time_text(&self) -> String {
        let now = self.now.get().filter(|_| self.is_on_air() && self.has_item());
        now.map(|now| format!("fin {}", time_text::time_of_day(plus(now, self.remaining()))))
            .unwrap_or_default()
    }

    /// Sous-ligne du compteur : heure de fin a l'antenne, cause de l'erreur, note d'exclusivite sur le deck pret.
    pub fn info_text(&self) -> String {
        if self.is_on_air() {
            self.end_time_text()
        } else if self.is_error() {
            "fichier introuvable".to_owned()
        } else {
            self.blocked_text()
        }
    }

    pub fn position_text(&self) -> String {
        time_text::duration(self.position.get())
    }

    pub fn time_caption(&self) -> &'static str {
        if self.is_on_air() { "RESTE" } else { "DURÉE" }
    }

    /// Heure de depart prevue de l'element charge, tant qu'il n'est pas a l'antenne.
    pub fn start_text(&self) -> String {
        if self.is_on_air() {
            return String::new();
        }
        self.with_item(|item| item.scheduled_at.get().map(time_text::time_of_day))
            .unwrap_or_default()
    }

    pub fn has_start_text(&self) -> bool {
        !self.start_text().is_empty()
    }

    /// Duree de l'intro de l'element charge (« 0:15 ») : le temps de parole au depart.
    pub fn intro_length_text(&self) -> String {
        self.with_item(PlaylistItemViewModel::intro_text)
    }

    pub fn has_intro_length(&self) -> bool {
        !self.intro_length_text().is_empty()
    }

    pub fn intro_points_ms(&self) -> Vec<i32> {
        self.intro_points_ms.get()
    }

    /// Prochain point d'intro apres la position courante (Intro 1, puis 2, puis 3).
    pub fn next_intro_point(&self) -> Option<TimeSpan> {
        let position = self.position.get();
        self.with_item(|item| {
            self.intro_points_ms.with(|points| {
                if points.is_empty() {
                    return Some(item.intro).filter(|intro| *intro > TimeSpan::ZERO && position < *intro);
                }
                let next = points.iter().find(|p| f64::from(**p) > position.total_milliseconds());
                next.map(|p| TimeSpan::from_millis((*p).into()))
            })
        })
    }

    pub fn intro_point_index(&self) -> usize {
        let position = self.position.get().total_milliseconds();
        self.intro_points_ms.with(|points| {
            if points.is_empty() {
                return 1;
            }
            points.iter().position(|p| f64::from(*p) > position).map_or(0, |at| at + 1)
        })
    }

    pub fn intro_remaining(&self) -> TimeSpan {
        self.next_intro_point().map_or(TimeSpan::ZERO, |next| next - self.position.get())
    }

    pub fn is_in_intro(&self) -> bool {
        self.is_on_air() && !self.is_paused.get() && self.next_intro_point().is_some()
    }

    pub fn intro_label(&self) -> String {
        if self.intro_points_ms.with(|points| points.len() > 1) {
            format!("INTRO {}", self.intro_point_index())
        } else {
            "INTRO".to_owned()
        }
    }

    /// Secondes d'intro restantes, arrondies au superieur ; vide hors intro.
    pub fn intro_seconds_text(&self) -> String {
        if self.is_in_intro() {
            format!("{}", self.intro_remaining().total_seconds().ceil() as i64)
        } else {
            String::new()
        }
    }

    /// La puce INTRO n'existe que pendant l'intro.
    pub fn show_intro_chip(&self) -> bool {
        self.is_in_intro()
    }

    /// « INTRO 0:07 » (ou « INTRO 2 0:03 » avec plusieurs points de parole).
    pub fn intro_countdown_text(&self) -> String {
        if self.is_in_intro() {
            format!("{} {}", self.intro_label(), time_text::countdown(self.intro_remaining()))
        } else {
            String::new()
        }
    }

    /// Debut d'outro en ms fichier : marqueur du serveur, sinon la duree d'outro de la ligne comptee depuis le cue-out.
    fn outro_start_file_ms(&self) -> Option<i32> {
        self.outro_start_ms.get().or_else(|| {
            let outro = self.with_item(|item| item.outro);
            (self.cue_out_ms.get() > 0 && outro > TimeSpan::ZERO).then(|| self.cue_out_ms.get() - outro.total_milliseconds() as i32)
        })
    }

    /// Le point de segue est passe : le suivant peut (ou va) demarrer.
    pub fn show_segue_chip(&self) -> bool {
        self.is_on_air() && self.has_item() && self.segue_ms.get().is_some_and(|at| self.playhead_ms() >= at)
    }

    /// Dans l'outro (avant le segue) : on peut parler par-dessus la fin.
    pub fn show_outro_chip(&self) -> bool {
        self.is_on_air()
            && self.has_item()
            && !self.show_segue_chip()
            && self.outro_start_file_ms().is_some_and(|at| self.playhead_ms() >= at)
    }

    pub fn show_pause(&self) -> bool {
        self.is_on_air() && self.actions.pause.is_some()
    }

    pub fn pause_label(&self) -> &'static str {
        if self.is_paused.get() { "REPRENDRE" } else { "PAUSE" }
    }

    /// PLAY, ou « LIRE QUAND MÊME » (inactif) quand le fichier manque : le bouton dit pourquoi il ne part pas.
    pub fn play_label(&self) -> &'static str {
        if self.is_error() { "LIRE QUAND MÊME" } else { "PLAY" }
    }

    /// Le rappel de PLAY n'apparait que quand la touche ferait la meme chose que le bouton : deck pret et non bloque.
    pub fn play_hint_text(&self) -> String {
        if self.is_ready() && !self.is_blocked.get() {
            self.play_hint.get()
        } else {
            String::new()
        }
    }

    pub fn set_levels(&self, peak_left: f64, peak_right: f64, rms_left: f64, rms_right: f64) {
        let clamp = |db: f64| {
            if db.is_finite() {
                db.clamp(Self::LEVEL_FLOOR_DB, 6.0)
            } else {
                Self::LEVEL_FLOOR_DB
            }
        };
        self.peak_left_db.set(clamp(peak_left));
        self.peak_right_db.set(clamp(peak_right));
        self.rms_left_db.set(clamp(rms_left));
        self.rms_right_db.set(clamp(rms_right));
    }

    pub fn clear_levels(&self) {
        let floor = Self::LEVEL_FLOOR_DB;
        self.set_levels(floor, floor, floor, floor);
    }

    pub fn waveform_peaks(&self) -> Option<Rc<[u8]>> {
        self.waveform_peaks.get()
    }

    pub fn has_waveform(&self) -> bool {
        self.waveform_peaks.with(|peaks| peaks.as_ref().is_some_and(|p| !p.is_empty()))
    }

    /// Element charge mais jamais analyse : barre de progression simple a la place de l'onde.
    pub fn show_progress_bar(&self) -> bool {
        self.has_item() && !self.has_waveform()
    }

    pub fn waveform_placeholder(&self) -> &'static str {
        if self.has_item() {
            "forme d'onde non disponible (élément non analysé)"
        } else {
            "aucun élément chargé"
        }
    }

    pub fn view_length_ms(&self) -> i32 {
        self.cue_out_ms.get().saturating_sub(self.cue_in_ms.get()).max(1000)
    }

    /// Tete de lecture en ms fichier : position d'antenne + cue-in.
    pub fn playhead_ms(&self) -> i32 {
        self.cue_in_ms.get().saturating_add(self.position.get().total_milliseconds() as i32)
    }

    /// Pose la forme d'onde et les marqueurs d'un element (`None` : rien de connu).
    pub fn set_cues(&self, cue: Option<&MediaCueDto>) {
        let Some(cue) = cue else {
            self.waveform_peaks.set(None);
            self.waveform_duration_ms.set(0);
            self.cue_in_ms.set(0);
            self.cue_out_ms
                .set(self.with_item(|item| item.duration.total_milliseconds() as i32));
            self.intro_end_ms.set(None);
            self.outro_start_ms.set(None);
            self.segue_ms.set(None);
            self.intro_points_ms.set(Vec::new());
            return;
        };
        let effective = &cue.effective;
        self.intro_points_ms.set(cue_rules::intro_points_from_cue_in(effective));
        let waveform = cue.waveform.as_ref();
        self.waveform_peaks.set(waveform.map(|w| Rc::from(w.peaks.as_slice())));
        self.waveform_ms_per_column.set(waveform.map_or(20, |w| w.ms_per_column));
        self.waveform_duration_ms.set(waveform.map_or(cue.duration_ms, |w| w.duration_ms));
        self.cue_in_ms.set(effective.cue_in_ms);
        self.cue_out_ms.set(effective.cue_out_ms.unwrap_or(cue.duration_ms));
        self.intro_end_ms.set(effective.intro_end_ms);
        self.outro_start_ms.set(effective.outro_start_ms);
        self.segue_ms.set(effective.segue_ms);
    }

    pub fn show_fader(&self) -> bool {
        self.fader_enabled.get() && self.has_item()
    }

    pub fn gain_text(&self) -> String {
        let gain = self.gain_db.get();
        if gain <= -60.0 {
            return "−∞ dB".to_owned();
        }
        let text = numbers::french_fixed(gain.abs(), 1);
        let sign = match gain {
            _ if text == "0,0" => "",
            ..0.0 => "-",
            _ => "+",
        };
        format!("{sign}{text} dB")
    }

    /// Remise a 0 dB (nouvel element).
    pub fn reset_gain(&self) {
        self.gain_db.set(0.0);
    }

    fn may_act(&self) -> bool {
        !self.is_transport_locked.get() && self.right_refusal.with(Option::is_none)
    }

    fn can_play(&self) -> bool {
        self.is_ready() && !self.is_blocked.get() && self.may_act()
    }

    fn can_stop_or_fade(&self) -> bool {
        self.is_on_air() && self.may_act()
    }

    fn can_pause(&self) -> bool {
        self.is_on_air() && self.actions.pause.is_some() && self.may_act()
    }

    fn can_pfl(&self) -> bool {
        self.actions.pfl.is_some() && self.has_item() && !self.is_on_air()
    }
}
