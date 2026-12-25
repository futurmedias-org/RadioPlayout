use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
};

use chrono::{NaiveDateTime, Timelike};
use radio_audio::TimeSpan;
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};

use crate::{
    antenne::{PlaylistAddPickerViewModel, cartwall_screen_view_model::press},
    local_time::since,
    services::{Tick, UiClock, local_now, station_hosting_text},
    shell::{Screen, ScreenViewModel, Severity, shortcut_map::normalize},
    shortcuts::{KeyChord, KeyModifiers},
    view_models::{DeckViewModel, ItemStatus, ItemTiming, ListenVolumeViewModel, MainViewModel, PlaylistItemViewModel, time_text},
};

/// Une alerte d'antenne lue d'un coup d'oeil : texte ecrit, gravite, icone.
#[derive(Debug, Clone, PartialEq)]
pub struct AntenneAlert {
    pub text: String,
    pub severity: Severity,
    pub icon_key: &'static str,
}

bindable!(record AntenneAlert { text, severity, icon_key });

type Line = Rc<PlaylistItemViewModel>;
type Deck = Rc<DeckViewModel>;

/// Ecran Antenne. Toute la logique est dans [`MainViewModel`] ; cet ecran n'ajoute que ce qui se lit d'un coup d'oeil.
///
/// A gauche la playlist ; a droite les alertes, la prochaine heure fixe et les decks. Les places des decks suivent les roles et non les lettres : le grand
/// compteur ne change pas de place quand A et B alternent.
pub struct AntenneScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    now: Cell<NaiveDateTime>,
    last_second: Cell<Option<NaiveDateTime>>,
    /// Le ViewModel d'antenne partage.
    pub air: Rc<MainViewModel>,
    /// Recherche « Ajouter un élément… » ouverte.
    pub add_picker: Observable<Option<Rc<PlaylistAddPickerViewModel>>>,
    /// Volume de la pre-ecoute de la playlist et des decks.
    pub pfl_volume: Option<Rc<ListenVolumeViewModel>>,
    /// Code de la station ouverte, ecrit dans l'etat vide.
    pub station_code: String,

    /// Deck a l'antenne : celui qui joue, sinon celui en fondu.
    pub on_air_deck: Observable<Option<Deck>>,
    /// Deck pret.
    pub next_deck: Observable<Option<Deck>>,
    /// Deck en haut : celui a l'antenne ; quand rien ne joue, il garde sa place, et le deck pret reste dessous.
    pub primary_deck: Observable<Deck>,
    pub secondary_deck: Observable<Deck>,

    // Prochaine heure fixe
    pub has_hard_time: Observable<bool>,
    pub hard_time_title: Observable<String>,
    pub hard_time_at: Observable<String>,
    pub hard_time_countdown: Observable<String>,
    /// « +0:12 » : l'element precedent sera coupe ; « −0:45 » : trou a combler.
    pub hard_time_balance_text: Observable<String>,
    pub hard_time_balance_words: Observable<String>,
    pub hard_time_balance_severity: Observable<Severity>,

    /// « 14 à venir · fin 10:42:05 ».
    pub playlist_summary: Observable<String>,
    pub alerts: ObservableList<Rc<AntenneAlert>>,
    pub has_alerts: Observable<bool>,

    server_admin: RefCell<Option<Rc<dyn Fn()>>>,
    server_admin_changed: Trigger,
    pub open_administration_command: Command,
}

bindable!(AntenneScreenViewModel: ScreenViewModel, IScreenKeyHandler {
    air, add_picker, fn is_add_picker_open, pfl_volume, fn deck_a, fn deck_b, fn transport_lock_hint, on_air_deck, next_deck, fn has_on_air, primary_deck,
    secondary_deck, has_hard_time, hard_time_title, hard_time_at, hard_time_countdown, hard_time_balance_text, hard_time_balance_words,
    hard_time_balance_severity, playlist_summary, station_code, fn show_air_not_hosted, fn air_not_hosted_title, fn air_not_hosted_message,
    fn air_not_hosted_detail, fn air_not_hosted_icon_key, fn air_not_hosted_pill, fn air_not_hosted_severity, fn can_open_server_admin,
    open_administration_command, alerts, has_alerts, ..base
});

impl fmt::Debug for AntenneScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AntenneScreenViewModel({:?})", self.air)
    }
}

impl AntenneScreenViewModel {
    pub fn new(air: Rc<MainViewModel>, clock: &dyn UiClock) -> Rc<Self> {
        Self::with(air, clock, None, "")
    }

    /// `station_code` : code de la station ouverte. `pfl_volume` : volume de la pre-ecoute.
    pub fn with(
        air: Rc<MainViewModel>,
        clock: &dyn UiClock,
        pfl_volume: Option<Rc<ListenVolumeViewModel>>,
        station_code: &str,
    ) -> Rc<Self> {
        let screen = Rc::new_cyclic(|this| Self {
            base: ScreenViewModel::new("antenne", "Antenne", "Icon.radio-tower"),
            this: this.clone(),
            now: Cell::new(local_now()),
            last_second: Cell::default(),
            add_picker: Observable::default(),
            pfl_volume,
            station_code: station_code.to_owned(),
            on_air_deck: Observable::default(),
            next_deck: Observable::default(),
            primary_deck: Observable::new(air.decks[0].clone()),
            secondary_deck: Observable::new(air.decks[1].clone()),
            has_hard_time: Observable::default(),
            hard_time_title: Observable::default(),
            hard_time_at: Observable::default(),
            hard_time_countdown: Observable::default(),
            hard_time_balance_text: Observable::default(),
            hard_time_balance_words: Observable::default(),
            hard_time_balance_severity: Observable::new(Severity::Ok),
            playlist_summary: Observable::default(),
            alerts: ObservableList::new(),
            has_alerts: Observable::default(),
            server_admin: RefCell::default(),
            server_admin_changed: Trigger::default(),
            open_administration_command: Command::new(this, |screen: &Self| {
                let open = screen.server_admin.borrow().clone();
                if let Some(open) = open {
                    open();
                }
            }),
            air,
        });
        screen.follow(clock);
        screen.refresh_decks(None);
        screen.refresh_glance();
        screen
    }

    fn follow(&self, clock: &dyn UiClock) {
        let (this, air) = (&self.this, &self.air);
        air.next.changed(this, |screen, _| screen.refresh_glance());
        air.current.changed(this, |screen, _| screen.refresh_glance());
        air.hour_balance.changed(this, |screen, _| screen.refresh_glance());
        air.queued_count.changed(this, |screen, _| screen.refresh_glance());
        air.playlist_end_text.changed(this, |screen, _| screen.refresh_glance());
        air.add_item_requested
            .on(this, |screen, anchor| screen.open_add_picker(anchor.clone()));
        for deck in &air.decks {
            deck.state
                .changed(this, |screen, _| screen.refresh_decks(Some(screen.primary_deck.get())));
            deck.item
                .changed(this, |screen, _| screen.refresh_decks(Some(screen.primary_deck.get())));
        }
        clock.tick().on(this, Self::on_tick);
    }

    // ---- ajouter un element (Inser)

    pub fn is_add_picker_open(&self) -> bool {
        self.add_picker.with(Option::is_some)
    }

    /// Ouvre la recherche, ancree sur `anchor` ; sans recherche de mediatheque sur ce poste, la phrase le dit.
    pub fn open_add_picker(&self, anchor: Option<Line>) {
        let Some(search) = self.air.media_searcher() else {
            self.air.last_info.set("Médiathèque indisponible sur ce poste : ajout impossible.");
            return;
        };
        let this = self.this.clone();
        let close = move || {
            if let Some(screen) = this.upgrade() {
                screen.close_add_picker();
            }
        };
        self.add_picker
            .set(PlaylistAddPickerViewModel::new(&self.air, anchor, search, close));
    }

    pub fn close_add_picker(&self) {
        self.add_picker.set(None);
    }

    // ---- decks

    pub fn deck_a(&self) -> Deck {
        self.air.decks[0].clone()
    }

    pub fn deck_b(&self) -> Deck {
        self.air.decks[1].clone()
    }

    /// Raison de l'inaction ecrite sous la barre de transport : le droit manquant, ou la phrase du verrou AUTO.
    pub fn transport_lock_hint(&self) -> String {
        self.air.transport_lock_hint()
    }

    pub fn has_on_air(&self) -> bool {
        self.on_air_deck.with(Option::is_some)
    }

    /// `kept` : le deck qui tenait la place principale.
    fn refresh_decks(&self, kept: Option<Deck>) {
        use crate::view_models::DeckState;

        let decks = &self.air.decks;
        let playing = decks.iter().find(|d| d.state.get() == DeckState::Playing);
        let on_air = playing.or_else(|| decks.iter().find(|d| d.is_on_air())).cloned();
        let next = decks.iter().find(|d| d.is_ready()).cloned();
        self.on_air_deck.set(on_air.clone());
        self.next_deck.set(next.clone());
        let primary = on_air
            .or_else(|| kept.filter(|kept| next.as_ref() != Some(kept)))
            .or_else(|| decks.iter().find(|d| next.as_ref() != Some(d)).cloned())
            .unwrap_or_else(|| decks[0].clone());
        if let Some(other) = decks.iter().find(|d| **d != primary) {
            self.secondary_deck.set(other.clone());
        }
        self.primary_deck.set(primary);
    }

    // ---- antenne absente du serveur

    /// L'antenne de la station ne tourne pas sur le serveur : l'ecran montre un etat vide qui le dit ; le reste du poste fonctionne.
    pub fn show_air_not_hosted(&self) -> bool {
        self.air.is_air_not_hosted()
    }

    fn hosting_state(&self) -> Option<String> {
        self.air.air_hosting_state.get()
    }

    pub fn air_not_hosted_title(&self) -> &'static str {
        station_hosting_text::title(self.hosting_state().as_deref())
    }

    pub fn air_not_hosted_message(&self) -> String {
        let station = if self.station_code.is_empty() {
            self.air.station_name.get()
        } else {
            self.station_code.clone()
        };
        station_hosting_text::explain(
            &station,
            self.hosting_state().as_deref(),
            self.air.air_hosting_reason.get().as_deref(),
        )
    }

    pub fn air_not_hosted_detail(&self) -> &'static str {
        station_hosting_text::STILL_AVAILABLE
    }

    pub fn air_not_hosted_icon_key(&self) -> &'static str {
        station_hosting_text::icon_of(self.hosting_state().as_deref())
    }

    /// « ARRÊTÉE », « DÉMARRAGE »…
    pub fn air_not_hosted_pill(&self) -> String {
        station_hosting_text::pill(self.hosting_state().as_deref())
    }

    pub fn air_not_hosted_severity(&self) -> Severity {
        station_hosting_text::severity_of(self.hosting_state().as_deref())
    }

    /// Ouvre la page Stations de l'administration ; pose par la coquille pour un administrateur relie.
    pub fn set_open_server_admin(&self, open: Option<Rc<dyn Fn()>>) {
        self.server_admin.replace(open);
        self.server_admin_changed.raise();
    }

    pub fn can_open_server_admin(&self) -> bool {
        self.server_admin_changed.track();
        self.server_admin.borrow().is_some()
    }

    // ---- ce qui se lit d'un coup d'oeil

    fn on_tick(&self, tick: &Tick) {
        self.now.set(tick.now);
        let second = tick.now.with_nanosecond(0);
        if second != self.last_second.replace(second) {
            self.refresh_glance();
        }
    }

    /// Recalcule a chaque seconde, et aux changements de suivant, de reste, de playlist.
    pub fn refresh_glance(&self) {
        let air = &self.air;
        let lines = air.playlist.to_vec();
        let next = air.next.get();
        for line in &lines {
            line.is_next_up.set(next.as_ref() == Some(line));
        }
        // Puces PRÊT et PART, gestes grises avec leur raison : le temps les fait changer.
        air.refresh_edit_guards();

        let hard = lines.iter().find(|p| p.is_queued() && p.timing.get() == ItemTiming::Hard);
        self.has_hard_time.set(hard.is_some());
        if let Some(hard) = hard {
            self.refresh_hard_time(hard);
        }

        let end = air.playlist_end_text.get();
        self.playlist_summary.set(match air.queued_count.get() {
            0 if air.has_current() => format!("rien à venir · fin {end}"),
            0 => "playlist vide".to_owned(),
            queued => format!("{queued} à venir · fin {end}"),
        });
        self.refresh_alerts(&lines);
    }

    fn refresh_hard_time(&self, hard: &Line) {
        let at = hard.scheduled_at.get().unwrap_or_default();
        self.hard_time_title.set(hard.item_label());
        self.hard_time_at.set(time_text::time_of_day(at));
        self.hard_time_countdown
            .set(time_text::duration(since(at, self.now.get()).max(TimeSpan::ZERO)));
        let (text, words, severity) = match self.air.hour_balance.get() {
            Some(balance) => {
                let words = if balance >= TimeSpan::from_secs(1) {
                    format!("coupure de {}", time_text::duration(balance))
                } else if balance <= -TimeSpan::from_secs(1) {
                    format!("trou de {}", time_text::duration(-balance))
                } else {
                    "pile à l'heure".to_owned()
                };
                let severity = if self.air.is_hour_balance_large() {
                    Severity::Warning
                } else {
                    Severity::Ok
                };
                (time_text::signed(balance), words, severity)
            }
            None => (String::new(), String::new(), Severity::Ok),
        };
        self.hard_time_balance_text.set(text);
        self.hard_time_balance_words.set(words);
        self.hard_time_balance_severity.set(severity);
    }

    fn refresh_alerts(&self, lines: &[Line]) {
        let air = &self.air;
        let mut alerts = Vec::new();
        let mut add = |text: String, severity, icon_key| alerts.push(Rc::new(AntenneAlert { text, severity, icon_key }));
        // Antenne absente du serveur : l'etat vide le dit deja, sans alerte en plus.
        if !air.is_air_not_hosted() || air.is_session_expired.get() {
            for alert in air.active_alerts.to_vec() {
                add(alert, Severity::Error, "Icon.octagon-alert");
            }
            for line in lines.iter().filter(|p| p.status.get() == ItemStatus::Missing).take(2) {
                let at = time_text::time_of_day(line.scheduled_at.get().unwrap_or_default());
                add(
                    format!("Fichier manquant : {} à {at}", line.item_quoted()),
                    Severity::Warning,
                    "Icon.triangle-alert",
                );
            }
            let hour_end = lines.iter().find(|p| p.is_hour_end_alert.get()).and_then(|p| p.hour_end_text.get());
            if let Some(text) = hour_end {
                add(text, Severity::Warning, "Icon.clock");
            }
            if air.is_offset_large() {
                add(
                    format!("Décalage de {} sur l'heure prévue", air.offset_text()),
                    Severity::Warning,
                    "Icon.timer",
                );
            }
            // Session expiree : le bandeau de la coquille le dit ; l'alerte ne reste que la ou il n'existe pas.
            if air.is_session_expired.get() && !air.has_reconnect_handler() {
                add(air.session_expired_text().to_owned(), Severity::Error, "Icon.cloud-off");
            }
        }
        if alerts != self.alerts.to_vec() {
            self.has_alerts.set(!alerts.is_empty());
            self.alerts.replace_all(alerts);
        }
    }
}

impl Screen for AntenneScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn on_deactivated(&self) {
        self.close_add_picker();
    }

    /// Recherche ouverte : la frappe reste au champ, ↑ ↓ choisissent, Entrée insere, Échap ferme. Sous elle, les touches qui agiraient sur la ligne de la
    /// playlist ne font rien ; FADE, STOP, les carts et les modes passent.
    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        let Some(picker) = self.add_picker.get() else {
            return false;
        };
        let has_control = chord.has(KeyModifiers::CONTROL);
        match normalize(&chord.key) {
            "Escape" => press(&picker.cancel_command),
            "Down" if !has_control => picker.media.move_selection(1),
            "Up" if !has_control => picker.media.move_selection(-1),
            "Return" if !has_control => press(&picker.confirm_command),
            "Up" | "Down" | "Return" => {}
            "Space" | "Delete" | "Insert" => return !in_text_input,
            _ => return false,
        }
        true
    }
}
