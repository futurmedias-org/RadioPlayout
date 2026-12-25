use std::{
    cell::RefCell,
    fmt,
    rc::{Rc, Weak},
};

use chrono::{Datelike, NaiveDate};
use radio_contracts::{AircheckDayDto, AircheckHourDto, DateTime, aircheck_conventions as conventions};
use radio_ui::{
    bindable,
    model::{Observable, ObservableList},
};

use super::plural;
use crate::{
    local_time::to_local,
    view_models::{MediaImportQueue, time_text},
};

/// Une case de la grille des 24 heures, son etat ecrit justement (regle T10) : en cours, incomplete, absente (heure passee sans enregistrement : serveur
/// arrete ou pige purgee), a venir (heure future de la journee), cochee pour le telechargement.
pub struct AircheckHourViewModel {
    day: Weak<AircheckDayViewModel>,
    pub date: NaiveDate,
    /// Numero de la pige sur le serveur : 0 a 23, ou [`conventions::REPEATED_HOUR`] pour l'heure repetee au passage a l'heure d'hiver.
    pub hour: i32,
    /// Heure de l'horloge : 02h pour l'heure repetee.
    pub clock_hour: i32,
    pub label: String,
    file_name: RefCell<String>,
    pub size_bytes: Observable<i64>,
    pub exists: Observable<bool>,
    pub is_recording: Observable<bool>,
    pub is_complete: Observable<bool>,
    /// Heure future de la journee : rien d'enregistre, et c'est normal.
    pub is_upcoming: Observable<bool>,
    pub started_utc: Observable<Option<DateTime>>,
    pub is_selected: Observable<bool>,
    /// Heure chargee dans le lecteur : la case l'ecrit (« ÉCOUTE »).
    pub is_listening: Observable<bool>,
}

bindable!(AircheckHourViewModel {
    hour,
    label,
    fn file_name,
    size_bytes,
    exists,
    is_recording,
    is_complete,
    is_upcoming,
    is_selected,
    is_listening,
    fn is_missing,
    fn is_incomplete,
    fn can_download,
    fn size_text,
    fn state_text,
    fn hint,
    fn automation_name,
});

impl fmt::Debug for AircheckHourViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AircheckHourViewModel({} {} {})", self.date, self.label, self.state_text())
    }
}

impl AircheckHourViewModel {
    fn new(day: &Weak<AircheckDayViewModel>, date: NaiveDate, hour: i32, clock_hour: i32) -> Rc<Self> {
        Rc::new(Self {
            day: day.clone(),
            date,
            hour,
            clock_hour,
            label: format!("{clock_hour:02}h{}", if hour == clock_hour { "" } else { " bis" }),
            file_name: RefCell::default(),
            size_bytes: Observable::default(),
            exists: Observable::default(),
            is_recording: Observable::default(),
            is_complete: Observable::default(),
            is_upcoming: Observable::default(),
            started_utc: Observable::default(),
            is_selected: Observable::default(),
            is_listening: Observable::default(),
        })
    }

    /// Sa journee, tant qu'elle est affichee ou tenue.
    pub fn day(&self) -> Option<Rc<AircheckDayViewModel>> {
        self.day.upgrade()
    }

    /// Nom du fichier telecharge (« DEMO_2026-09-23_21h.mp3 ») ; celui du serveur, sinon la convention.
    pub fn file_name(&self) -> String {
        self.file_name.borrow().clone()
    }

    pub fn is_repeated(&self) -> bool {
        self.hour != self.clock_hour
    }

    /// Heure passee sans enregistrement.
    pub fn is_missing(&self) -> bool {
        !self.exists.get() && !self.is_upcoming.get()
    }

    pub fn is_incomplete(&self) -> bool {
        self.exists.get() && !self.is_recording.get() && !self.is_complete.get()
    }

    /// Le fichier existe et n'est plus en cours d'ecriture ; une heure incomplete se telecharge.
    pub fn can_download(&self) -> bool {
        self.exists.get() && !self.is_recording.get()
    }

    pub fn size_text(&self) -> String {
        if self.exists.get() {
            MediaImportQueue::size_label(self.size_bytes.get())
        } else if self.is_upcoming.get() {
            String::new()
        } else {
            "—".to_owned()
        }
    }

    pub fn state_text(&self) -> &'static str {
        if self.is_recording.get() {
            "EN COURS"
        } else if self.is_incomplete() {
            "INCOMPLÈTE"
        } else if self.exists.get() {
            ""
        } else if self.is_upcoming.get() {
            "à venir"
        } else {
            "absente"
        }
    }

    pub fn hint(&self) -> String {
        let next = (self.clock_hour + 1) % 24;
        let day = self.date.format("%d/%m/%Y");
        let repeated = if self.is_repeated() {
            " (heure répétée, passage à l'heure d'hiver)"
        } else {
            ""
        };
        let when = format!("Pige du {day} de {:02}h à {next:02}h{repeated}", self.clock_hour);
        let size = self.size_text();
        if self.is_recording.get() {
            return format!("{when} · enregistrement en cours ({size}) : disponible à la prochaine heure ronde");
        }
        if !self.exists.get() {
            return if self.is_upcoming.get() {
                format!("{when} · à venir : pas encore enregistrée, téléchargeable après {next:02}h")
            } else {
                format!("{when} · absente : aucun enregistrement (serveur arrêté à cette heure, ou pige déjà supprimée par la rétention)")
            };
        }
        let start = self
            .started_utc
            .get()
            .map(|started| format!(" · enregistrée à partir de {}", time_text::hour_minute(to_local(started))))
            .unwrap_or_default();
        if self.is_complete.get() {
            format!("{when} · {size}{start}")
        } else {
            format!("{when} · {size} · incomplète : le serveur a démarré ou s'est arrêté en cours d'heure{start}")
        }
    }

    pub fn automation_name(&self) -> String {
        let hour = format!("{:02} heures{}", self.clock_hour, if self.is_repeated() { " bis" } else { "" });
        if self.is_recording.get() {
            format!("Pige de {hour}, enregistrement en cours")
        } else if self.exists.get() {
            format!("Pige de {hour}, {}", self.size_text())
        } else if self.is_upcoming.get() {
            format!("Pige de {hour}, à venir")
        } else {
            format!("Pige de {hour}, absente")
        }
    }

    fn apply(&self, dto: Option<&AircheckHourDto>, station_code: &str, is_upcoming: bool) {
        self.exists.set(dto.is_some());
        self.is_upcoming.set(dto.is_none() && is_upcoming);
        self.size_bytes.set(dto.map_or(0, |dto| dto.size_bytes));
        self.is_recording.set(dto.is_some_and(|dto| dto.is_recording));
        self.is_complete.set(dto.is_some_and(|dto| dto.is_complete));
        self.started_utc.set(dto.and_then(|dto| dto.started_utc));
        self.file_name.replace(
            dto.map(|dto| dto.file_name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| conventions::file_name(station_code, self.date, self.hour, conventions::DEFAULT_EXTENSION)),
        );
        if !self.can_download() {
            self.is_selected.set(false);
        }
    }
}

/// Une journee de piges : 24 cases (00 a 23), plus celle de l'heure repetee quand le serveur l'a, nombre d'heures et poids.
pub struct AircheckDayViewModel {
    this: Weak<Self>,
    pub date: NaiveDate,
    /// « mer. 24/09/2026 ».
    pub label: String,
    /// « Mercredi 24 septembre 2026 ».
    pub title: String,
    pub hours: ObservableList<Rc<AircheckHourViewModel>>,
    pub count_text: Observable<String>,
    /// « 11 heures enregistrées · 576,6 Mo · 13 à venir » ; les absentes sont comptees quand il y en a.
    pub summary: Observable<String>,
    pub total_bytes: Observable<i64>,
    pub file_count: Observable<usize>,
    pub has_recording: Observable<bool>,
    pub is_today: Observable<bool>,
}

bindable!(AircheckDayViewModel {
    label,
    title,
    hours,
    count_text,
    summary,
    total_bytes,
    file_count,
    has_recording,
    is_today
});

impl fmt::Debug for AircheckDayViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AircheckDayViewModel({}, {})", self.date, self.count_text.get())
    }
}

impl AircheckDayViewModel {
    pub fn new(date: NaiveDate) -> Rc<Self> {
        let day = Rc::new_cyclic(|this| Self {
            this: this.clone(),
            date,
            label: format!("{}/{:04}", time_text::day(date), date.year()),
            title: Self::title_of(date),
            hours: ObservableList::default(),
            count_text: Observable::default(),
            summary: Observable::default(),
            total_bytes: Observable::default(),
            file_count: Observable::default(),
            has_recording: Observable::default(),
            is_today: Observable::default(),
        });
        day.hours
            .extend((0..24).map(|hour| AircheckHourViewModel::new(&day.this, date, hour, hour)));
        day
    }

    /// Ajoute, juste apres la premiere, la case de l'heure repetee que le serveur vient d'annoncer. `None` : rien de nouveau.
    pub(super) fn add_repeated(&self, dto: &AircheckDayDto) -> Option<Rc<AircheckHourViewModel>> {
        let clock_hour = repeated_hour(dto)?;
        if self.hours.with(|hours| hours.iter().any(|hour| hour.is_repeated())) {
            return None;
        }
        let hour = AircheckHourViewModel::new(&self.this, self.date, conventions::REPEATED_HOUR, clock_hour);
        self.hours.insert(clock_hour as usize + 1, hour.clone());
        Some(hour)
    }

    pub(crate) fn title_of(date: NaiveDate) -> String {
        let mut title = time_text::long_day(date);
        // Les noms des jours commencent par une lettre sans accent.
        title[..1].make_ascii_uppercase();
        title
    }

    pub fn downloadable(&self) -> impl Iterator<Item = Rc<AircheckHourViewModel>> {
        self.hours.to_vec().into_iter().filter(|hour| hour.can_download())
    }

    /// `upcoming_from` : premiere heure « à venir » de la journee (24 : aucune, journee passee).
    pub(super) fn apply(&self, dto: &AircheckDayDto, today: NaiveDate, station_code: &str, upcoming_from: i32) {
        let hours = self.hours.to_vec();
        for hour in &hours {
            let known = dto.hours.iter().find(|known| known.hour == hour.hour);
            hour.apply(known, station_code, hour.clock_hour >= upcoming_from);
        }
        let (count, bytes) = (dto.hours.len(), dto.total_bytes());
        self.file_count.set(count);
        self.total_bytes.set(bytes);
        self.has_recording.set(dto.hours.iter().any(|hour| hour.is_recording));
        self.is_today.set(self.date == today);
        let prefix = if self.date == today {
            "aujourd'hui · "
        } else if Some(self.date) == today.pred_opt() {
            "hier · "
        } else {
            ""
        };
        let (s, size) = (plural(count), MediaImportQueue::size_label(bytes));
        self.count_text.set(format!("{prefix}{count} heure{s} · {size}"));
        let missing = hours.iter().filter(|hour| hour.is_missing()).count();
        let upcoming = hours.iter().filter(|hour| hour.is_upcoming.get()).count();
        let mut summary = format!("{count} heure{s} enregistrée{s} · {size}");
        if missing > 0 {
            summary += &format!(" · {missing} absente{}", plural(missing));
        }
        if upcoming > 0 {
            summary += &format!(" · {upcoming} à venir");
        }
        self.summary.set(summary);
    }
}

/// L'heure de l'horloge qui a deux piges ce jour-la, d'apres le nom que le serveur donne a la seconde.
pub(super) fn repeated_hour(dto: &AircheckDayDto) -> Option<i32> {
    let repeated = dto.hours.iter().find(|hour| hour.hour == conventions::REPEATED_HOUR)?;
    conventions::repeated_hour_of(&repeated.file_name)
}
