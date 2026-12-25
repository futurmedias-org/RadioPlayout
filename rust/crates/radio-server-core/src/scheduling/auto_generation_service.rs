//! Generation automatique quotidienne de la programmation (complement ADR-0011 du 2026-09-30).

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{Days, NaiveDate, NaiveTime, TimeDelta, Timelike};
use radio_contracts::{ConflictSeverity, DateTime, GenerationReportDto, IncidentDto, TimeZone, schedule_conflict_text, text};
use radio_server_data::{DbError, LogHourRow, RadioDb, ServerSettingsStore, params};
use radio_server_encoders::UtcNow;

use super::SchedulingService;
use super::dotnet::{hm, invariant_day_hm, short_day_name, whole};
use super::error::SchedulingError;
use super::grid_resolver::local_hour_to_utc;
use super::scheduling_service::GenerationOptions;
use crate::error::{CoreError, db_error_name};
use crate::grid_time::floor_hour;
use crate::support::lock;

/// Transmet un incident aux postes et aux alertes.
pub type RaiseIncident = Arc<dyn Fn(IncidentDto) + Send + Sync>;

/// Reglages de la generation automatique d'une station (reglages serveur, lus a chaque tour : pris en compte sans redemarrage).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoGenerateSettings {
    pub enabled: bool,
    /// Heure locale du passage de la nuit.
    pub at: NaiveTime,
    /// Jours generes d'avance (J+1 a J+N).
    pub days: i32,
    /// Horizon planifie sous lequel un incident est leve.
    pub alert_days: i32,
}

impl Default for AutoGenerateSettings {
    fn default() -> Self {
        AutoGenerateSettings {
            enabled: true,
            at: NaiveTime::MIN + TimeDelta::minutes(3 * 60 + 30),
            days: 14,
            alert_days: 7,
        }
    }
}

impl AutoGenerateSettings {
    pub const MAX_DAYS: i32 = 60;

    /// Un reglage absent ou illisible garde sa valeur par defaut.
    pub async fn read(store: &ServerSettingsStore, station_code: &str) -> Result<Self, DbError> {
        let keys = [
            ServerSettingsStore::auto_generate_enabled_key(station_code),
            ServerSettingsStore::auto_generate_time_key(station_code),
            ServerSettingsStore::auto_generate_days_key(station_code),
            ServerSettingsStore::auto_generate_alert_days_key(station_code),
        ];
        let values = store.get_many(&keys).await?;
        let value = |i: usize| values.get(&keys[i]).map(String::as_str);
        let days = |i: usize, min: i32| value(i).and_then(text::parse_int).filter(|n| (min..=Self::MAX_DAYS).contains(n));
        let default = Self::default();
        Ok(AutoGenerateSettings {
            enabled: value(0).and_then(Self::parse_switch).unwrap_or(default.enabled),
            at: value(1).and_then(Self::parse_time).unwrap_or(default.at),
            days: days(2, 1).unwrap_or(default.days),
            alert_days: days(3, 0).unwrap_or(default.alert_days),
        })
    }

    /// « on » / « off » (et leurs variantes) ; `None` si illisible.
    pub fn parse_switch(text: &str) -> Option<bool> {
        match text.trim().to_lowercase().as_str() {
            "on" | "oui" | "true" | "1" | "yes" | "actif" => Some(true),
            "off" | "non" | "false" | "0" | "no" | "inactif" => Some(false),
            _ => None,
        }
    }

    /// « 03:30 », « 3:30 », « 3h30 » ; `None` si illisible.
    pub fn parse_time(text: &str) -> Option<NaiveTime> {
        let mut text = text.trim().replace(['h', 'H'], ":");
        if text.ends_with(':') {
            text.push_str("00");
        }
        let parts: Vec<&str> = text.split(':').collect();
        let number = |part: &str, digits: std::ops::RangeInclusive<usize>| {
            let valid = digits.contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
            valid.then(|| part.parse().ok())?
        };
        match parts.as_slice() {
            [h, m] => NaiveTime::from_hms_opt(number(h, 1..=2)?, number(m, 2..=2)?, 0),
            [h, m, s] => NaiveTime::from_hms_opt(number(h, 1..=2)?, number(m, 2..=2)?, number(s, 2..=2)?),
            _ => None,
        }
    }

    pub fn describe(&self) -> String {
        if !self.enabled {
            return "désactivée".to_owned();
        }
        let s = |n: i32| if n > 1 { "s" } else { "" };
        format!(
            "chaque nuit à {:02}:{:02} (heure de la station), {} jour{} d'avance, alerte sous {} jour{}",
            self.at.hour(),
            self.at.minute(),
            self.days,
            s(self.days),
            self.alert_days,
            s(self.alert_days)
        )
    }
}

/// Ce que la generation automatique signale aux alertes (ADR-0053), plus precis qu'un incident « programmation ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoGenerationSignal {
    Failed,
    Succeeded,
    HorizonLow,
    HorizonOk,
}

/// Echec, reussite, horizon sous le seuil ou revenu au-dessus, avec un texte pour l'exploitant ; memes moments que les incidents.
pub type OnSignal = Arc<dyn Fn(AutoGenerationSignal, &str) + Send + Sync>;

/// Resultat d'un passage de la generation automatique (journal, tests).
#[derive(Debug, Clone)]
pub struct AutoGenerationRun {
    pub at_utc: DateTime,
    pub reason: String,
    pub from_utc: DateTime,
    pub to_utc: DateTime,
    pub report: Option<GenerationReportDto>,
    pub error: Option<String>,
    /// `None` : base illisible.
    pub horizon_utc: Option<DateTime>,
}

/// Generation automatique quotidienne cote serveur, dans `radio-server run` : chaque nuit a l'heure reglee (03:30 heure de la station par defaut), toutes les listes
/// (ecrans d'abord) de l'heure suivante a la fin de J+N, **sans toucher aux heures existantes** (--keep), sauf les heures principales vides jamais retouchees
/// (complement du 2026-11-04) ; rapport journalise (heures generees, problemes « À CORRIGER ») ; incident au poste si l'horizon planifie (fin de la liste principale
/// sans trou depuis maintenant) est sous le seuil, ou si une generation echoue ; au demarrage, rattrapage immediat si l'horizon est sous N jours. Le verrou de
/// generation l'empeche de croiser une generation manuelle : elle ne l'attend pas, elle reessaie plus tard. L'horloge est injectable (tests).
pub struct AutoGenerationService {
    station_id: i32,
    station_code: String,
    tz: TimeZone,
    db: RadioDb,
    scheduling: SchedulingService,
    settings: ServerSettingsStore,
    now: UtcNow,
    raise_incident: Option<RaiseIncident>,
    signal: Option<OnSignal>,
    state: tokio::sync::Mutex<State>,
    runs: Mutex<Vec<AutoGenerationRun>>,
}

#[derive(Default)]
struct State {
    started: bool,
    /// Jour local dont le passage de la nuit est fait (ou deja passe au demarrage).
    done_for: Option<NaiveDate>,
    /// Nouvel essai a faire, et quand.
    retry_at: Option<DateTime>,
    failures: u32,
    failure_day: Option<NaiveDate>,
    /// Un incident d'horizon par jour au plus.
    horizon_alert_for: Option<NaiveDate>,
}

impl fmt::Debug for AutoGenerationService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutoGenerationService")
            .field("station_code", &self.station_code)
            .finish_non_exhaustive()
    }
}

impl AutoGenerationService {
    /// Delai avant un nouvel essai apres un echec (verrou pris, base injoignable) ; au plus [`MAX_RETRIES`](Self::MAX_RETRIES) par jour.
    pub const RETRY_DELAY: TimeDelta = TimeDelta::minutes(15);
    pub const MAX_RETRIES: u32 = 8;

    pub fn new(station_id: i32, station_code: &str, tz: TimeZone, db: RadioDb, scheduling: SchedulingService) -> Self {
        AutoGenerationService {
            station_id,
            station_code: station_code.to_owned(),
            tz,
            settings: ServerSettingsStore::new(&db),
            db,
            scheduling,
            now: Arc::new(DateTime::utc_now),
            raise_incident: None,
            signal: None,
            state: tokio::sync::Mutex::default(),
            runs: Mutex::default(),
        }
    }

    pub fn with_clock(self, now: UtcNow) -> Self {
        AutoGenerationService { now, ..self }
    }

    pub fn with_incidents(self, raise: RaiseIncident) -> Self {
        AutoGenerationService {
            raise_incident: Some(raise),
            ..self
        }
    }

    pub fn with_signal(self, signal: OnSignal) -> Self {
        AutoGenerationService {
            signal: Some(signal),
            ..self
        }
    }

    /// Passages effectues depuis le demarrage (le plus recent en dernier).
    pub fn runs(&self) -> Vec<AutoGenerationRun> {
        lock(&self.runs).clone()
    }

    fn local(&self, t: DateTime) -> DateTime {
        t.in_zone(self.tz)
    }

    /// Un tour (appele toutes les 30 s par `run`, hors de la boucle de l'antenne) : premier tour = rattrapage si l'horizon est sous N jours ; ensuite, le passage de la
    /// nuit une fois par jour a l'heure reglee, et les nouveaux essais apres un echec. Un tour encore en cours (longue generation) : rien.
    pub async fn tick(&self) -> Result<(), CoreError> {
        let Ok(mut state) = self.state.try_lock() else { return Ok(()) };
        let state = &mut *state;
        let settings = match AutoGenerateSettings::read(&self.settings, &self.station_code).await {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!("Génération automatique : réglages illisibles ({error}), tour suivant");
                return Ok(());
            }
        };
        if !settings.enabled {
            state.started = true;
            return Ok(());
        }
        let now = (self.now)();
        let local = self.local(now);
        let (today, time) = (local.date(), local.naive().time());
        if !state.started {
            state.started = true;
            // Demarrage apres l'heure du passage : celui du jour ne rejoue pas, le rattrapage s'en charge si l'horizon est court.
            if time >= settings.at {
                state.done_for = Some(today);
            }
            let horizon = self.horizon(now, settings.days + 2).await?;
            tracing::info!(
                "Génération automatique {} ; programmation planifiée jusqu'au {} (heure de la station)",
                settings.describe(),
                invariant_day_hm(self.local(horizon))
            );
            if horizon - now < TimeDelta::days(settings.days.into()) {
                self.run_with(state, "rattrapage au démarrage", &settings).await;
            } else {
                self.check_horizon(state, &settings, horizon);
            }
            return Ok(());
        }
        if state.failure_day.is_some_and(|day| day != today) {
            state.failures = 0;
            state.failure_day = None;
        }
        if let Some(at) = state.retry_at {
            if now >= at {
                let reason = format!("nouvel essai ({})", state.failures + 1);
                self.run_with(state, &reason, &settings).await;
            }
        } else if state.done_for != Some(today) && time >= settings.at {
            self.run_with(state, "génération de la nuit", &settings).await;
        }
        Ok(())
    }

    /// Un passage : toutes les listes de l'heure suivante a la fin de J+N (heure locale), sans ecraser aucune heure existante, puis le controle de l'horizon. Un echec
    /// (verrou pris, base injoignable) leve un incident et programme un nouvel essai.
    pub async fn run(&self, reason: &str, settings: &AutoGenerateSettings) -> AutoGenerationRun {
        self.run_with(&mut *self.state.lock().await, reason, settings).await
    }

    async fn run_with(&self, state: &mut State, reason: &str, settings: &AutoGenerateSettings) -> AutoGenerationRun {
        let now = (self.now)();
        let today = self.local(now).date();
        let from_utc = floor_hour(now) + TimeDelta::hours(1);
        let to_utc = local_hour_to_utc(today + Days::new(settings.days as u64 + 1), 0, self.tz);
        let options = GenerationOptions {
            overwrite: false,
            requested_by: Some("génération automatique".into()),
            all_lists: true,
            lock_wait: Some(Duration::ZERO),
            ..GenerationOptions::default()
        };
        let (mut report, mut failure) = (None, None);
        match self.scheduling.generate(self.station_id, from_utc, to_utc, &options).await {
            Ok(done) => {
                state.done_for = Some(today);
                state.failures = 0;
                state.retry_at = None;
                self.log_report(reason, from_utc, to_utc, &done);
                self.notify(AutoGenerationSignal::Succeeded, "");
                report = Some(done);
            }
            Err(error) => failure = Some(self.failed(state, reason, now, today, error)),
        }
        let horizon_utc = match self.horizon((self.now)(), settings.days + 2).await {
            Ok(horizon) => Some(horizon),
            Err(error) => {
                tracing::warn!("Horizon de programmation illisible : {error}");
                None
            }
        };
        let run = AutoGenerationRun {
            at_utc: now,
            reason: reason.to_owned(),
            from_utc,
            to_utc,
            report,
            error: failure,
            horizon_utc,
        };
        lock(&self.runs).push(run.clone());
        if let (None, Some(horizon)) = (&run.error, horizon_utc) {
            self.check_horizon(state, settings, horizon);
        }
        run
    }

    fn log_report(&self, reason: &str, from_utc: DateTime, to_utc: DateTime, report: &GenerationReportDto) {
        tracing::info!(
            "Génération automatique ({reason}) du {} au {} : {}",
            invariant_day_hm(self.local(from_utc)),
            invariant_day_hm(self.local(to_utc)),
            schedule_conflict_text::describe(report)
        );
        for c in report.conflicts.iter().filter(|c| c.severity == ConflictSeverity::Error).take(30) {
            tracing::warn!(
                "À CORRIGER {} — {} : {} → {}",
                invariant_day_hm(self.local(c.hour_start_utc)),
                schedule_conflict_text::label(c.kind, c.severity),
                c.message,
                c.advice
                    .clone()
                    .unwrap_or_else(|| schedule_conflict_text::default_advice(c.kind, Some(c.severity)))
            );
        }
        let errors = report.errors();
        if errors > 30 {
            tracing::warn!("… et {} autre(s) problème(s) à corriger (fenêtre Programmation)", errors - 30);
        }
    }

    /// Note l'echec d'un passage et programme le suivant ; rend son texte.
    fn failed(&self, state: &mut State, reason: &str, now: DateTime, today: NaiveDate, error: SchedulingError) -> String {
        let busy = matches!(error, SchedulingError::GenerationBusy(_));
        let error = match &error {
            SchedulingError::Core(CoreError::Argument(text)) => format!("ArgumentException : {text}"),
            SchedulingError::Core(CoreError::Db(error)) => format!("{} : {error}", db_error_name(error)),
            other => other.to_string(),
        };
        state.failures += 1;
        state.failure_day = Some(today);
        let retry_at = now + Self::RETRY_DELAY;
        state.retry_at = (state.failures < Self::MAX_RETRIES).then_some(retry_at);
        let next = if state.retry_at.is_some() {
            format!("nouvel essai à {}", hm(self.local(retry_at)))
        } else {
            state.done_for = Some(today); // assez d'essais pour aujourd'hui : le passage de demain reprend
            "plus d'essai aujourd'hui".to_owned()
        };
        tracing::warn!("Génération automatique ({reason}) impossible : {error} ; {next}");
        if state.failures == 1 || state.retry_at.is_none() {
            self.raise(format!(
                "Génération automatique de la programmation impossible ({reason}) : {error} ; {next}. Sinon, générez depuis la fenêtre Programmation."
            ));
            let why = if busy { " : une autre génération est en cours" } else { "" };
            let text = format!(
                "La génération automatique de la programmation n'a pas abouti{why} ; {next}. Sinon, générez depuis la fenêtre Programmation."
            );
            self.notify(AutoGenerationSignal::Failed, &text);
        }
        error
    }

    /// Fin de la programmation planifiee sans trou a partir de l'heure suivante (liste principale), voir [`horizon`].
    pub async fn horizon(&self, now_utc: DateTime, look_days: i32) -> Result<DateTime, DbError> {
        horizon(&self.db, self.station_id, now_utc, look_days).await
    }

    /// Incident (une fois par jour) si la programmation planifiee s'arrete dans moins de [`AutoGenerateSettings::alert_days`] jours.
    fn check_horizon(&self, state: &mut State, settings: &AutoGenerateSettings, horizon_utc: DateTime) {
        let now = (self.now)();
        let left = horizon_utc - now;
        if left >= TimeDelta::days(settings.alert_days.into()) {
            self.notify(AutoGenerationSignal::HorizonOk, "");
            return;
        }
        let today = self.local(now).date();
        if state.horizon_alert_for == Some(today) {
            return;
        }
        state.horizon_alert_for = Some(today);
        let local = self.local(horizon_utc);
        let hours = left.as_seconds_f64().max(0.0) / 3600.0;
        let days = text::fixed(hours / 24.0, 1);
        let left = if hours < 24.0 {
            format!("{} h", whole(hours))
        } else {
            format!("{} j", days.strip_suffix(".0").unwrap_or(&days))
        };
        let until = format!(
            "Programmation planifiée jusqu'au {} {} à {} seulement",
            short_day_name(local),
            super::dotnet::dm(local),
            hm(local)
        );
        let threshold = settings.alert_days;
        self.raise(format!(
            "{until} ({left}, seuil {threshold} j) : vérifiez les problèmes « À CORRIGER » de la génération automatique (journal du serveur) ou générez depuis la fenêtre Programmation."
        ));
        let text = format!("{until} ({left} d'avance, seuil {threshold} j). Générez depuis la fenêtre Programmation.");
        self.notify(AutoGenerationSignal::HorizonLow, &text);
    }

    fn notify(&self, signal: AutoGenerationSignal, message: &str) {
        if let Some(on_signal) = &self.signal {
            on_signal(signal, message);
        }
    }

    fn raise(&self, message: String) {
        tracing::warn!("Incident programmation : {message}");
        if let Some(raise) = &self.raise_incident {
            raise(IncidentDto {
                at_utc: (self.now)(),
                kind: "programmation".into(),
                message,
                entry_id: None,
                source: "server".into(),
            });
        }
    }
}

/// Fin de la programmation planifiee sans trou a partir de l'heure suivante (liste principale) : premiere heure manquante, ou fin de la derniere heure si tout est
/// planifie jusqu'a `look_days` jours (au-dela, la derniere heure planifiee). L'heure en cours est deja a l'antenne (chargee ou perdue).
pub async fn horizon(db: &RadioDb, station_id: i32, now_utc: DateTime, look_days: i32) -> Result<DateTime, DbError> {
    let hour = TimeDelta::hours(1);
    let start = floor_hour(now_utc) + hour;
    let limit = start + TimeDelta::days(look_days.max(1).into());
    let mut db = db.context();
    let main = "`StationId` = ? AND `LogListId` = 0";
    let planned = db
        .query::<LogHourRow>()
        .filter(main, params![station_id])
        .filter("`HourStartUtc` >= ? AND `HourStartUtc` < ?", params![start, limit])
        .columns::<DateTime>("`HourStartUtc`")
        .await?;
    let planned: HashSet<DateTime> = planned.into_iter().collect();
    let mut t = start;
    while t < limit && planned.contains(&t) {
        t = t + hour;
    }
    if t < limit {
        return Ok(t);
    }
    let last = db
        .query::<LogHourRow>()
        .filter(main, params![station_id])
        .column::<Option<DateTime>>("MAX(`HourStartUtc`)")
        .await?;
    Ok(last.flatten().filter(|last| *last >= limit).map_or(limit, |last| last + hour))
}
