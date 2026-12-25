use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    rc::Rc,
};

use chrono::{NaiveDateTime, Timelike};
use radio_audio::TimeSpan;
use radio_contracts::{CuePointsDto, DateTime, TimeZone, VoiceOverlayDto, screen_group_text};
use radio_ui::{bindable, model::Observable};

use crate::{
    local_time::in_zone,
    view_models::{ItemStatus, ItemTiming, ItemType, labels, time_text, voice_overlay_text},
};

/// Une ligne de playlist.
#[derive(Debug)]
pub struct PlaylistItemViewModel {
    pub id: i64,
    /// Identifiant du media en base (`None` en demonstration : l'identifiant de ligne en tient lieu).
    pub media_item_id: Option<i64>,
    /// Chemin du fichier tel que connu du serveur (vide en demonstration).
    pub file_path: String,
    pub type_: ItemType,
    pub artist: String,
    pub title: String,
    pub duration: TimeSpan,
    pub intro: TimeSpan,
    pub outro: TimeSpan,
    pub category: String,
    /// Temps d'antenne jusqu'au depart du suivant : relie a un serveur, la mesure du moteur et du generateur (segue, sinon cue-out, 0 pour une commande) ;
    /// en demonstration, la duree moins le point de mix de la simulation.
    pub air_length: Observable<TimeSpan>,
    /// Heure de depart imposee (heure fixe, ancre comprise, ou heure souple), heure locale ; `None` : enchainee ou inconnue.
    pub fixed_at: Cell<Option<NaiveDateTime>>,
    /// Marqueurs de la ligne tels que le serveur les joue (`None` en demonstration : ceux du media font foi).
    pub cues: RefCell<Option<CuePointsDto>>,
    /// Heure de log d'origine quand la ligne vient du log principal ; `None` sinon (ecran, insertion, demonstration).
    pub log_hour_utc: Cell<Option<DateTime>>,
    pub timing: Observable<ItemTiming>,
    /// La ligne est le suivant (deck pret). Posee par l'ecran d'antenne.
    pub is_next_up: Observable<bool>,
    /// Puce d'etat d'antenne de la ligne a venir : « PART » (engagee ou depart dans moins de 20 s : elle ne se retire ni ne se deplace plus), « PRÊT »
    /// (chargee sur un deck), « SUIVANT » (le suivant, pas encore charge).
    pub air_state_label: Observable<Option<&'static str>>,
    pub air_state_tip: Observable<Option<String>>,
    pub status: Observable<ItemStatus>,
    /// Heure de passage projetee (backtiming) ; recalculee par le ViewModel principal. `None` : inconnue.
    pub scheduled_at: Observable<Option<NaiveDateTime>>,
    /// Heure reelle de depart pour les elements deja joues.
    pub played_at: Observable<Option<NaiveDateTime>>,
    /// Reste a jouer (uniquement pour l'element en cours).
    pub remaining: Observable<TimeSpan>,
    /// Intro restante de l'element a l'antenne ; zero hors intro.
    pub intro_remaining: Observable<TimeSpan>,
    /// « INTRO », ou « INTRO 2 » quand plusieurs points de parole existent : le libelle du deck a l'antenne.
    pub intro_label: Observable<String>,
    /// Heure de fin projetee (colonne « Fin ») : depart plus temps d'antenne ; a l'antenne, maintenant plus le reste. `None` pour une ligne passee.
    pub end_at: Observable<Option<NaiveDateTime>>,
    /// Ligne de synthese non jouable sous la derniere ligne de l'heure : « Fin de l'heure 01:59:54 · top 02:00:00 ».
    pub hour_end_text: Observable<Option<String>>,
    /// La fin de l'heure sort de la fenetre du top : ecrite en ambre.
    pub is_hour_end_alert: Observable<bool>,
    /// Nom de l'ecran (liste separee) auquel la ligne appartient, « Écran pub H15 ».
    pub screen: Observable<Option<String>>,
    /// En-tete du groupe, pose sur la premiere ligne d'un ecran : « ÉCRAN PUB H15 · 1:35 ».
    pub screen_header_text: Observable<Option<String>>,
    /// En-tete d'heure de log, pose sur la premiere ligne de chaque heure presente : « 22H · 14 À VENIR », « 22H » quand plus rien n'est a venir.
    pub hour_header_text: Observable<Option<String>>,
    /// L'en-tete propose de retirer l'heure : il lui reste des lignes a venir.
    pub can_remove_hour: Observable<bool>,
    /// Le LOG de l'heure a ete modifie depuis son chargement : puce « LOG MODIFIÉ » et bouton « RECHARGER… ».
    pub hour_log_changed: Observable<bool>,
    /// Voix posee pendant la ligne : « 🎙 voix 0:12 à 1:30 · −12 dB » sous le titre.
    pub overlay: Observable<Option<VoiceOverlayDto>>,
}

bindable!(PlaylistItemViewModel {
    id, type_, fn type_label, artist, title, category, fn item_label, fn item_quoted, fn duration_text, fn intro_text, fn outro_text, timing,
    fn timing_label, fn is_hard_time, fn is_soft_time, is_next_up, fn air_state_label, air_state_tip, fn has_air_state_label, fn is_leaving, fn is_ready_state,
    status, fn is_playing, fn is_played, fn is_missing, fn time_is_real, fn time_text, fn remaining_text, intro_label, fn has_intro_countdown,
    fn intro_countdown_text, fn show_on_air_badge, fn end_text, hour_end_text, is_hour_end_alert, fn has_hour_end, screen, fn is_in_screen,
    screen_header_text, fn has_screen_header, hour_header_text, fn has_hour_header, can_remove_hour, hour_log_changed, fn has_overlay, fn overlay_text,
    fn overlay_detail, fn can_host_voice,
});

/// Ce qui ne change pas sur une ligne.
#[derive(Debug, Clone)]
pub struct PlaylistItemFacts {
    pub id: i64,
    pub media_item_id: Option<i64>,
    pub file_path: String,
    pub type_: ItemType,
    pub artist: String,
    pub title: String,
    pub duration: TimeSpan,
    pub intro: TimeSpan,
    pub outro: TimeSpan,
    pub category: String,
}

impl PlaylistItemViewModel {
    /// Point de mix de la demonstration (sans serveur) : sa simulation enchaine 3 s avant la fin.
    pub const DEMO_MIX: TimeSpan = TimeSpan::from_secs(3);

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: i64,
        type_: ItemType,
        artist: &str,
        title: &str,
        duration: TimeSpan,
        intro: TimeSpan,
        outro: TimeSpan,
        category: &str,
    ) -> Rc<Self> {
        Self::of(PlaylistItemFacts {
            id,
            media_item_id: None,
            file_path: String::new(),
            type_,
            artist: artist.to_owned(),
            title: title.to_owned(),
            duration,
            intro,
            outro,
            category: category.to_owned(),
        })
    }

    pub fn of(facts: PlaylistItemFacts) -> Rc<Self> {
        let duration = facts.duration;
        let air_length = if duration > Self::DEMO_MIX {
            duration - Self::DEMO_MIX
        } else {
            duration
        };
        Rc::new(Self {
            id: facts.id,
            media_item_id: facts.media_item_id,
            file_path: facts.file_path,
            type_: facts.type_,
            artist: facts.artist,
            title: facts.title,
            duration,
            intro: facts.intro,
            outro: facts.outro,
            category: facts.category,
            air_length: Observable::new(air_length),
            fixed_at: Cell::default(),
            cues: RefCell::default(),
            log_hour_utc: Cell::default(),
            timing: Observable::default(),
            is_next_up: Observable::default(),
            air_state_label: Observable::default(),
            air_state_tip: Observable::default(),
            status: Observable::default(),
            scheduled_at: Observable::default(),
            played_at: Observable::default(),
            remaining: Observable::default(),
            intro_remaining: Observable::default(),
            intro_label: Observable::new("INTRO".to_owned()),
            end_at: Observable::default(),
            hour_end_text: Observable::default(),
            is_hour_end_alert: Observable::default(),
            screen: Observable::default(),
            screen_header_text: Observable::default(),
            hour_header_text: Observable::default(),
            can_remove_hour: Observable::default(),
            hour_log_changed: Observable::default(),
            overlay: Observable::default(),
        })
    }

    /// La meme ligne sous un autre identifiant (recyclage).
    pub fn facts(&self) -> PlaylistItemFacts {
        PlaylistItemFacts {
            id: self.id,
            media_item_id: self.media_item_id,
            file_path: self.file_path.clone(),
            type_: self.type_,
            artist: self.artist.clone(),
            title: self.title.clone(),
            duration: self.duration,
            intro: self.intro,
            outro: self.outro,
            category: self.category.clone(),
        }
    }

    pub fn type_label(&self) -> &'static str {
        labels::item_type(self.type_)
    }

    /// Nom de l'element, partout le meme (regle T7) : « Artiste — Titre », le titre seul sans artiste.
    pub fn item_label(&self) -> String {
        time_text::item_label(&self.artist, &self.title)
    }

    pub fn item_quoted(&self) -> String {
        time_text::item_quoted(&self.artist, &self.title)
    }

    pub fn duration_text(&self) -> String {
        time_text::duration(self.duration)
    }

    pub fn intro_text(&self) -> String {
        if self.intro > TimeSpan::ZERO {
            time_text::duration(self.intro)
        } else {
            String::new()
        }
    }

    pub fn outro_text(&self) -> String {
        if self.outro > TimeSpan::ZERO {
            time_text::duration(self.outro)
        } else {
            String::new()
        }
    }

    /// Heure fixe (H) : la ligne part a son heure, ce qui precede est coupe.
    pub fn is_hard_time(&self) -> bool {
        self.timing.get() == ItemTiming::Hard
    }

    /// Heure souple (S) : la ligne attend son heure, jamais avant.
    pub fn is_soft_time(&self) -> bool {
        self.timing.get() == ItemTiming::Soft
    }

    pub fn timing_label(&self) -> &'static str {
        labels::timing(self.timing.get())
    }

    pub fn air_state_label(&self) -> Option<&'static str> {
        self.air_state_label.get()
    }

    pub fn has_air_state_label(&self) -> bool {
        self.air_state_label.get().is_some()
    }

    /// La puce dit « PART » : ton d'alerte.
    pub fn is_leaving(&self) -> bool {
        self.air_state_label.get() == Some("PART")
    }

    /// La puce dit « PRÊT » ou « SUIVANT » : ton du suivant.
    pub fn is_ready_state(&self) -> bool {
        self.has_air_state_label() && !self.is_leaving()
    }

    pub fn has_intro_countdown(&self) -> bool {
        self.is_playing() && self.intro_remaining.get() > TimeSpan::ZERO
    }

    /// « INTRO 0:07 » : le meme decompte que la puce du deck, a la seconde superieure.
    pub fn intro_countdown_text(&self) -> String {
        if self.has_intro_countdown() {
            format!("{} {}", self.intro_label.get(), time_text::countdown(self.intro_remaining.get()))
        } else {
            String::new()
        }
    }

    /// Colonne d'etat de la playlist : ON AIR sur la ligne a l'antenne, sauf pendant l'intro ou le decompte prend sa place.
    pub fn show_on_air_badge(&self) -> bool {
        self.is_playing() && !self.has_intro_countdown()
    }

    pub fn is_queued(&self) -> bool {
        self.status.get() == ItemStatus::Queued
    }

    pub fn is_playing(&self) -> bool {
        self.status.get() == ItemStatus::Playing
    }

    pub fn is_played(&self) -> bool {
        self.status.get() == ItemStatus::Played
    }

    pub fn is_missing(&self) -> bool {
        self.status.get() == ItemStatus::Missing
    }

    pub fn time_is_real(&self) -> bool {
        self.played_at.get().is_some()
    }

    pub fn time_text(&self) -> String {
        time_text::time_of_day(self.played_at.get().or(self.scheduled_at.get()).unwrap_or_default())
    }

    /// Reste de la ligne a l'antenne, au format du deck ; vide ailleurs.
    pub fn remaining_text(&self) -> String {
        if self.is_playing() {
            time_text::remaining(self.remaining.get())
        } else {
            String::new()
        }
    }

    pub fn end_text(&self) -> String {
        self.end_at.get().map(time_text::time_of_day).unwrap_or_default()
    }

    pub fn has_hour_end(&self) -> bool {
        self.hour_end_text.with(Option::is_some)
    }

    pub fn is_in_screen(&self) -> bool {
        self.screen.with(|s| s.as_ref().is_some_and(|s| !s.is_empty()))
    }

    pub fn has_screen_header(&self) -> bool {
        self.screen_header_text.with(Option::is_some)
    }

    pub fn has_hour_header(&self) -> bool {
        self.hour_header_text.with(Option::is_some)
    }

    pub fn has_overlay(&self) -> bool {
        self.overlay.with(Option::is_some)
    }

    pub fn overlay_text(&self) -> String {
        self.overlay.with(|o| o.as_ref().map(voice_overlay_text::badge)).unwrap_or_default()
    }

    pub fn overlay_detail(&self) -> String {
        let air_ms = self.air_length.get().total_milliseconds() as i32;
        self.overlay
            .with(|o| o.as_ref().map(|o| voice_overlay_text::detail(o, air_ms)))
            .unwrap_or_default()
    }

    /// La ligne peut porter une voix posee : un fichier audio (pas une commande, un flux, un voice track ni une ligne d'ecran).
    pub fn can_host_voice(&self) -> bool {
        !self.is_in_screen() && !matches!(self.type_, ItemType::Command | ItemType::Stream | ItemType::Voicetrack)
    }

    /// En-tetes des groupes d'ecran : chaque suite de lignes consecutives du meme ecran recoit un en-tete sur sa premiere ligne, avec son temps d'antenne.
    pub fn apply_screen_headers(items: &[Rc<Self>]) {
        let name = |item: &Rc<Self>| item.screen.get().filter(|s| !s.is_empty());
        for (i, item) in items.iter().enumerate() {
            let screen = name(item);
            let is_first = screen.is_some() && (i == 0 || items[i - 1].screen.get() != screen);
            let header = screen.filter(|_| is_first).map(|screen| {
                let group = items[i..]
                    .iter()
                    .take_while(|line| line.screen.with(|s| s.as_ref() == Some(&screen)));
                let ms = group.map(|line| line.air_length.get().total_milliseconds() as i64).sum();
                screen_group_text::header(&screen, ms)
            });
            item.screen_header_text.set(header);
        }
    }

    /// Libelle d'une heure de log dans le fuseau de la station : « 22h ».
    pub fn hour_label(hour_utc: DateTime, zone: TimeZone) -> String {
        format!("{:02}h", in_zone(hour_utc, zone).hour())
    }

    /// En-tetes d'heure : la premiere ligne de chaque heure de log recoit l'en-tete, avec le nombre de lignes encore a venir, meme si une insertion a la main
    /// coupe l'heure en deux. Vrai quand une heure a gagne ou perdu sa possibilite d'etre retiree ou rechargee.
    pub fn apply_hour_headers(items: &[Rc<Self>], zone: TimeZone, log_changed: &HashSet<DateTime>) -> bool {
        let mut upcoming: HashMap<DateTime, usize> = HashMap::new();
        for hour in items.iter().filter(|i| i.is_queued()).filter_map(|i| i.log_hour_utc.get()) {
            *upcoming.entry(hour).or_default() += 1;
        }
        let mut seen = HashSet::new();
        let mut changed = false;
        for item in items {
            let first = item.log_hour_utc.get().filter(|hour| seen.insert(*hour));
            let left = first.and_then(|hour| upcoming.get(&hour)).copied().unwrap_or(0);
            let header = first.map(|hour| {
                let hour = Self::hour_label(hour, zone).to_uppercase();
                if left > 0 { format!("{hour} · {left} À VENIR") } else { hour }
            });
            item.hour_header_text.set(header);
            changed |= item.can_remove_hour.set(left > 0);
            changed |= item.hour_log_changed.set(first.is_some_and(|hour| log_changed.contains(&hour)));
        }
        changed
    }
}
