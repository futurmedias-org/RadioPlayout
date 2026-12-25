use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

use radio_audio::stopwatch;
use radio_contracts::{DateTime, ProcessingState, text};

use super::latency_calibrator::{self, CalibrationOutcome, LatencyCalibrationOptions, LatencyCalibrationResult, LatencyCalibrationSignal};
use super::latency_estimator::{self, LatencyEstimate};
use super::processor_link::{ProcessorLink, TickClock, system_clock};
use super::signal_router::SignalRouter;
use super::stereo_tool_process::{StereoToolInstance, StereoToolLaunch, StereoToolProcess};
use crate::support::{Event, Worker, lock};

/// Reglages du superviseur de Stereo Tool (valeurs par defaut = production).
#[derive(Debug, Clone, PartialEq)]
pub struct StereoToolEngineOptions {
    pub tick_ms: u64,
    /// Plus aucune sortie depuis ce delai alors que l'entree arrive : Stereo Tool est bloque (secours brut, relance).
    pub stall_ms: i32,
    /// Delai laisse au premier son apres un demarrage.
    pub startup_grace_ms: i32,
    pub initial_backoff_ms: i32,
    pub max_backoff_ms: i32,
    /// Binaire absent : nouvelle verification a ce rythme.
    pub missing_retry_ms: i32,
    /// Mesure sur la musique (secours sans calibration, verification diagnostique) : fenetre et retard maximal cherche.
    pub measure_window_ms: i32,
    pub max_latency_ms: i32,
    pub measure_every_ms: i32,
    /// Verification diagnostique de la latence sur la musique ; 0 = jamais. Elle ne change jamais la latence en cours.
    pub recheck_every_ms: i32,
    /// Sans calibration ni mesure nette apres ce delai, la derniere latence calibree du meme preset est reprise.
    pub hint_after_ms: i32,
    /// Apres ce delai sans panne, le recul des relances repart de `initial_backoff_ms`.
    pub stable_reset_ms: i32,
    /// Un echec qui se repete ne releve un nouvel incident qu'apres ce delai.
    pub repeat_incident_ms: i32,
    /// Signal de calibration donne a chaque demarrage (`None` = reglages par defaut).
    pub calibration: Option<LatencyCalibrationOptions>,
    /// Calibration echouee deux fois : confiance minimale (correlation d'enveloppe) d'une mesure sur la musique, confirmee deux fois.
    pub fallback_min_confidence: f64,
    /// Verifications successives qui contredisent la latence calibree de la meme facon (a ± 2 trames), a l'echantillon, avec une confiance d'au
    /// moins `recalibrate_min_confidence` (enveloppe et forme d'onde) et un ecart plus court qu'un temps musical : recalibration.
    pub recalibrate_after_mismatches: i32,
    pub recalibrate_min_confidence: f64,
    /// Plus court temps musical plausible (240 BPM) : un ecart au moins aussi long est un multiple d'une periode de temps plausible, donc une
    /// ambiguite de la musique, jamais une raison de recalibrer.
    pub min_beat_ms: i32,
    /// Controle de conservation des echantillons : minimum des trames en vol (donnees − recues) par fenetre ; une derive au-dela de
    /// `drift_limit_ms` sur deux fenetres de suite veut dire que Stereo Tool ajoute (silence) ou perd des trames : recalibration.
    pub drift_window_ms: i32,
    pub drift_limit_ms: i32,
    /// Intervalle minimal entre deux recalibrations decidees par la verification ou la derive (une entree saturee recalibre toujours).
    pub recalibrate_min_interval_ms: i32,
}

impl Default for StereoToolEngineOptions {
    fn default() -> Self {
        StereoToolEngineOptions {
            tick_ms: 50,
            stall_ms: 500,
            startup_grace_ms: 10_000,
            initial_backoff_ms: 1000,
            max_backoff_ms: 30_000,
            missing_retry_ms: 10_000,
            measure_window_ms: 3000,
            max_latency_ms: 1000,
            measure_every_ms: 2000,
            recheck_every_ms: 60_000,
            hint_after_ms: 15_000,
            stable_reset_ms: 30_000,
            repeat_incident_ms: 300_000,
            calibration: None,
            fallback_min_confidence: 0.9,
            recalibrate_after_mismatches: 5,
            recalibrate_min_confidence: 0.9,
            min_beat_ms: 250,
            drift_window_ms: 10_000,
            drift_limit_ms: 250,
            recalibrate_min_interval_ms: 600_000,
        }
    }
}

/// Etat du superviseur, pour l'API, la ligne d'etat du journal et le fichier d'etat lu par la ligne de commande.
#[derive(Debug, Clone, PartialEq)]
pub struct StereoToolEngineStatus {
    pub state: ProcessingState,
    pub detail: String,
    pub state_since_utc: DateTime,
    pub configured: bool,
    pub bypass_requested: bool,
    pub running: bool,
    pub process_id: Option<u32>,
    pub binary_found: bool,
    pub latency_frames: Option<i32>,
    pub latency_ms: Option<f64>,
    pub latency_note: Option<String>,
    pub output_delay_ms: f64,
    pub margin_ms: Option<f64>,
    pub gain: f64,
    pub restarts: i32,
    pub last_error: Option<String>,
    pub last_stderr: Option<String>,
    pub command: Option<String>,
    /// Latence calibree par le balayage de demarrage (faux : mesuree sur la musique ou reprise, ou pas encore connue).
    pub latency_calibrated: bool,
    /// Verifications sur la musique depuis le demarrage de l'instance, et celles qui contredisaient la latence (diagnostic).
    pub latency_rechecks: i32,
    pub latency_mismatches: i32,
    /// Recalibrations (redemarrages sans couture) depuis le lancement du serveur.
    pub recalibrations: i32,
    /// Derniere derive mesuree du nombre de trames en vol (positive : Stereo Tool a rendu plus de trames qu'il n'en a recu).
    pub sample_drift_frames: Option<i64>,
}

/// Incident a lever (message francais, `recovered` = retour a la normale).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StereoToolIncident {
    pub message: String,
    pub recovered: bool,
}

/// Latence calibree pour la signature de lancement donnee : a garder pour la reprendre si une calibration echoue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StereoToolLatencyMeasured {
    pub latency_frames: i32,
    pub signature: String,
}

/// Fabrique des instances (tests : faux processeur dans le meme processus).
pub type StereoToolFactory = Arc<dyn Fn(&StereoToolLaunch) -> Arc<dyn StereoToolInstance> + Send + Sync>;

/// Superviseur de stereo_tool_cmd integre au serveur (ADR-0041) : demarre le processus avec le preset et la licence du moment, le rattache au
/// routeur, calibre sa latence (complement du 2026-10-03 : un balayage donne au processus avant le son de l'antenne, retrouve dans sa sortie,
/// qui n'atteint jamais les encodeurs), demande le traite une fois aligne, le relache sur un bypass, et surveille : processus arrete, bloque
/// (plus de sortie depuis 500 ms alors que l'entree arrive), muet au demarrage, sortie illisible, binaire absent. Toute panne : le routeur est
/// deja passe sur le brut (garde d'avance, fondu court), un incident est leve, le processus est tue puis relance avec un recul (1, 2, 4… 30 s).
/// Un nouveau preset, une nouvelle licence, un autre port, une correspondance des index rompue : fondu vers le brut, arret, relance,
/// calibration, retour au traite. La latence d'une instance ne change JAMAIS en cours de route (la mesure sur la musique n'est plus qu'un
/// diagnostic). Jamais sur le thread audio, jamais bloquant pour le routeur.
///
/// Le superviseur a son propre thread : l'arret d'une instance (jusqu'a quelques secondes) n'occupe pas un fil async. Les abonnes sont appeles
/// sur ce thread.
pub struct StereoToolEngine {
    core: Arc<Core>,
    thread: Mutex<Option<Worker>>,
}

struct Core {
    router: Arc<SignalRouter>,
    options: StereoToolEngineOptions,
    clock: TickClock,
    factory: StereoToolFactory,
    stopping: Mutex<bool>,
    wake: Condvar,
    desired: Mutex<Option<StereoToolLaunch>>,
    bypass: AtomicBool,
    output_delay_ms: AtomicI32,
    latency_hint: AtomicI64,
    incident: Event<StereoToolIncident>,
    latency_measured: Event<StereoToolLatencyMeasured>,
    state_changed: Event<StereoToolEngineStatus>,
    published: Mutex<Published>,
    supervisor: Mutex<Supervisor>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LatencyKind {
    None,
    Calibrated,
    Music,
    Hint,
}

/// Etat publie : ce que lit l'API, sans attendre le pas en cours du superviseur.
struct Published {
    running: Option<Arc<dyn StereoToolInstance>>,
    state: ProcessingState,
    detail: String,
    state_since: DateTime,
    binary_found: bool,
    restarts: i32,
    last_error: Option<String>,
    latency_kind: LatencyKind,
    latency_note: Option<String>,
    rechecks: i32,
    recheck_mismatches: i32,
    recalibrations: i32,
    drift_frames: Option<i64>,
}

/// Calcul lance hors du superviseur (calibration ou mesure sur la musique).
struct Analysis<T>(JoinHandle<T>);

impl<T: Send + 'static> Analysis<T> {
    fn run(body: impl FnOnce() -> T + Send + 'static) -> io::Result<Self> {
        Ok(Analysis(Builder::new().name("st-analyse".to_owned()).spawn(body)?))
    }

    fn is_completed(&self) -> bool {
        self.0.is_finished()
    }
}

/// Resultat d'un calcul termine, `None` tant qu'il n'y en a pas ; `Some(None)` pour un calcul interrompu.
fn finished<T: Send + 'static>(slot: &mut Option<Analysis<T>>) -> Option<Option<T>> {
    slot.as_ref().filter(|a| a.is_completed())?;
    slot.take().map(|a| a.0.join().ok())
}

/// Etat du thread superviseur. 0 dans un horodatage : « pas encore ».
struct Supervisor {
    running: Option<Arc<dyn StereoToolInstance>>,
    running_signature: Option<String>,
    next_start_ticks: i64,
    backoff_ms: i32,
    missing_reported: bool,
    failure_active: bool,
    last_failure_incident_ticks: i64,
    planned: bool,
    stop_requested_ticks: i64,
    // Redemarrage voulu autre qu'un changement de reglage : recalibration ou nouvel essai de calibration.
    restart_reason: Option<String>,
    restart_fast: bool,
    calibration_attempt: i32,
    retry_calibration: bool,
    last_auto_recalibration_ticks: i64,
    last_forced_recalibration_ticks: i64,
    signal: Option<Arc<LatencyCalibrationSignal>>,
    current: InstanceState,
}

/// Ce qui repart de zero a chaque instance.
#[derive(Default)]
struct InstanceState {
    aligned: bool,
    calibration: Option<Analysis<LatencyCalibrationResult>>,
    calibration_stage: i32,
    fallback: bool,
    // Mesures sur la musique (secours, verification)
    measure: Option<Analysis<Option<LatencyEstimate>>>,
    first_measure_ticks: i64,
    next_measure_ticks: i64,
    fallback_candidate: Option<i32>,
    latency_incident: bool,
    recheck_streak: i32,
    recheck_streak_value: Option<i32>,
    healthy_since_ticks: i64,
    garbage_seen: i64,
    feed_dropped_seen: i64,
    output_dropped_seen: i64,
    margin_bad_since_ticks: i64,
    // Conservation des echantillons
    drift_window_start_ticks: i64,
    drift_window_min: Option<i64>,
    drift_baseline: Option<i64>,
    drift_strikes: i32,
    drift_incident: bool,
    margin_incident: bool,
}

fn ms(ticks: i64) -> f64 {
    ticks as f64 * 1000.0 / stopwatch::FREQUENCY as f64
}

fn ticks(ms: i32) -> i64 {
    (f64::from(ms) * stopwatch::FREQUENCY as f64 / 1000.0) as i64
}

fn frames_ms(frames: i64, sample_rate: u32) -> f64 {
    frames as f64 * 1000.0 / f64::from(sample_rate)
}

fn frames_of(ms: i32, sample_rate: u32) -> i64 {
    i64::from(ms) * i64::from(sample_rate) / 1000
}

impl StereoToolEngine {
    pub fn new(router: Arc<SignalRouter>, options: StereoToolEngineOptions) -> Self {
        let channels = router.format().channels;
        let factory: StereoToolFactory = Arc::new(move |launch| Arc::new(StereoToolProcess::new(launch.clone(), channels)));
        Self::build(router, options, system_clock(), factory)
    }

    /// Horloge (ticks de `stopwatch`) et fabrique des instances choisies : tests en temps simule.
    #[cfg(any(test, feature = "testing"))]
    pub fn with_clock_and_factory(
        router: Arc<SignalRouter>,
        options: StereoToolEngineOptions,
        clock: TickClock,
        factory: StereoToolFactory,
    ) -> Self {
        Self::build(router, options, clock, factory)
    }

    fn build(router: Arc<SignalRouter>, options: StereoToolEngineOptions, clock: TickClock, factory: StereoToolFactory) -> Self {
        let backoff_ms = options.initial_backoff_ms;
        StereoToolEngine {
            core: Arc::new(Core {
                router,
                options,
                clock,
                factory,
                stopping: Mutex::new(false),
                wake: Condvar::new(),
                desired: Mutex::new(None),
                bypass: AtomicBool::new(false),
                output_delay_ms: AtomicI32::new(2000),
                latency_hint: AtomicI64::new(-1),
                incident: Event::new(),
                latency_measured: Event::new(),
                state_changed: Event::new(),
                published: Mutex::new(Published {
                    running: None,
                    state: ProcessingState::Off,
                    detail: "Traitement intégré désactivé : les sorties prennent le son du bus tel quel.".to_owned(),
                    state_since: DateTime::utc_now(),
                    binary_found: true,
                    restarts: 0,
                    last_error: None,
                    latency_kind: LatencyKind::None,
                    latency_note: None,
                    rechecks: 0,
                    recheck_mismatches: 0,
                    recalibrations: 0,
                    drift_frames: None,
                }),
                supervisor: Mutex::new(Supervisor {
                    running: None,
                    running_signature: None,
                    next_start_ticks: 0,
                    backoff_ms,
                    missing_reported: false,
                    failure_active: false,
                    last_failure_incident_ticks: 0,
                    planned: true,
                    stop_requested_ticks: 0,
                    restart_reason: None,
                    restart_fast: false,
                    calibration_attempt: 1,
                    retry_calibration: false,
                    last_auto_recalibration_ticks: 0,
                    last_forced_recalibration_ticks: 0,
                    signal: None,
                    current: InstanceState::default(),
                }),
            }),
            thread: Mutex::new(None),
        }
    }

    pub fn on_incident(&self, handler: impl Fn(&StereoToolIncident) + Send + Sync + 'static) {
        self.core.incident.subscribe(handler);
    }

    pub fn on_latency_measured(&self, handler: impl Fn(&StereoToolLatencyMeasured) + Send + Sync + 'static) {
        self.core.latency_measured.subscribe(handler);
    }

    pub fn on_state_changed(&self, handler: impl Fn(&StereoToolEngineStatus) + Send + Sync + 'static) {
        self.core.state_changed.subscribe(handler);
    }

    pub fn router(&self) -> &Arc<SignalRouter> {
        &self.core.router
    }

    /// Lancement voulu (`None` = traitement integre desactive). Un lancement de signature differente redemarre Stereo Tool sans couture. Le
    /// retard commun est pose tout de suite, pas au prochain pas du superviseur : l'hote configure avant le premier bloc du routeur (ADR-0051,
    /// complement du 2026-11-05).
    pub fn configure(&self, launch: Option<StereoToolLaunch>) {
        let configured = launch.is_some();
        *lock(&self.core.desired) = launch;
        self.core.post_output_delay(configured);
    }

    pub fn desired(&self) -> Option<StereoToolLaunch> {
        lock(&self.core.desired).clone()
    }

    /// Bypass operateur : brut aligne a l'antenne, Stereo Tool continue de tourner (retour immediat au traite).
    pub fn bypass(&self) -> bool {
        self.core.bypass()
    }

    pub fn set_bypass(&self, value: bool) {
        self.core.bypass.store(value, Ordering::Release);
    }

    /// Retard commun du traite et du brut quand le traitement est actif (ms) : latence de Stereo Tool + gigue + garde. 2000 par defaut.
    pub fn output_delay_ms(&self) -> i32 {
        self.core.output_delay_ms()
    }

    pub fn set_output_delay_ms(&self, value: i32) {
        self.core.output_delay_ms.store(value.clamp(100, 5000), Ordering::Release);
    }

    /// Derniere latence calibree connue (trames) pour ce preset : reprise si la calibration echoue et que la musique ne se mesure pas.
    pub fn latency_hint_frames(&self) -> Option<i32> {
        self.core.latency_hint_frames()
    }

    pub fn set_latency_hint_frames(&self, value: Option<i32>) {
        self.core.latency_hint.store(value.map_or(-1, i64::from), Ordering::Release);
    }

    pub fn status(&self) -> StereoToolEngineStatus {
        self.core.status()
    }

    pub fn start(&self) {
        let mut thread = lock(&self.thread);
        if thread.is_none() {
            let core = Arc::clone(&self.core);
            *thread = Some(Worker::spawn("st-superviseur", move || core.run()).expect("thread du superviseur"));
        }
    }

    /// Un pas du superviseur (tests deterministes ; la boucle l'appelle toutes les `tick_ms` ms).
    #[cfg(any(test, feature = "testing"))]
    pub fn tick(&self) {
        self.core.tick(&mut lock(&self.core.supervisor));
    }

    /// Calcul en cours hors du superviseur (calibration ou mesure sur la musique) : les tests en temps simule l'attendent.
    #[cfg(any(test, feature = "testing"))]
    pub fn analysis_pending(&self) -> bool {
        let supervisor = lock(&self.core.supervisor);
        let current = &supervisor.current;
        match (&current.calibration, &current.measure) {
            (Some(calibration), _) => !calibration.is_completed(),
            (None, Some(measure)) => !measure.is_completed(),
            (None, None) => false,
        }
    }

    /// Libelle d'etat ecrit (bande d'etat, journal, ligne de commande).
    pub fn label(state: ProcessingState) -> &'static str {
        match state {
            ProcessingState::Processed => "TRAITÉ",
            ProcessingState::Bypass => "BYPASS",
            ProcessingState::Failsafe => "SECOURS BRUT",
            ProcessingState::Starting => "DÉMARRAGE",
            ProcessingState::Off | ProcessingState::Unknown(_) => "DÉSACTIVÉ",
        }
    }

    /// Arrete le superviseur et l'instance en cours. Bloque jusqu'a quelques secondes : hors d'un fil async (`spawn_blocking`).
    pub fn dispose(&self) {
        *lock(&self.core.stopping) = true;
        self.core.wake.notify_all();
        if let Some(mut thread) = lock(&self.thread).take() {
            while !thread.join(Duration::from_secs(60)) {
                // Lache depuis un abonne, donc depuis le superviseur lui-meme : il s'arretera a la fin de son pas.
                if thread.is_current() {
                    return;
                }
            }
        }
        self.core.router.set_want_processed(false);
        self.core.stop_instance(&mut lock(&self.core.supervisor));
    }
}

impl Drop for StereoToolEngine {
    fn drop(&mut self) {
        self.dispose();
    }
}

impl Core {
    fn run(&self) {
        loop {
            if *lock(&self.stopping) {
                return;
            }
            // Un abonne qui panique ne doit pas arreter la surveillance.
            let tick = catch_unwind(AssertUnwindSafe(|| self.tick(&mut lock(&self.supervisor))));
            if let Err(panic) = tick {
                let error = panic
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| panic.downcast_ref::<&str>().copied())
                    .unwrap_or("panique");
                tracing::warn!("Superviseur Stereo Tool : {error}");
            }
            let stopping = lock(&self.stopping);
            drop(
                self.wake
                    .wait_timeout_while(stopping, Duration::from_millis(self.options.tick_ms), |stopping| !*stopping),
            );
        }
    }

    fn now(&self) -> i64 {
        (self.clock)()
    }

    fn bypass(&self) -> bool {
        self.bypass.load(Ordering::Acquire)
    }

    fn output_delay_ms(&self) -> i32 {
        self.output_delay_ms.load(Ordering::Acquire)
    }

    fn latency_hint_frames(&self) -> Option<i32> {
        i32::try_from(self.latency_hint.load(Ordering::Acquire)).ok().filter(|v| *v >= 0)
    }

    fn post_output_delay(&self, configured: bool) {
        let frames = if configured {
            frames_of(self.output_delay_ms(), self.router.format().sample_rate)
        } else {
            0
        };
        self.router.set_output_delay_frames(frames);
    }

    fn status(&self) -> StereoToolEngineStatus {
        let snap = self.router.snapshot();
        let sample_rate = self.router.format().sample_rate;
        let configured = lock(&self.desired).is_some();
        let published = lock(&self.published);
        let instance = published.running.as_ref();
        let latency = instance.and_then(|p| p.link().latency_frames());
        StereoToolEngineStatus {
            state: published.state,
            detail: published.detail.clone(),
            state_since_utc: published.state_since,
            configured,
            bypass_requested: self.bypass(),
            running: instance.is_some_and(|p| !p.has_exited()),
            process_id: instance.and_then(|p| p.process_id()),
            binary_found: published.binary_found,
            latency_frames: latency,
            latency_ms: latency.map(|l| frames_ms(l.into(), sample_rate)),
            latency_note: latency.and_then(|_| published.latency_note.clone()),
            output_delay_ms: snap.output_delay_ms,
            margin_ms: snap.min_lookahead_ms.or(snap.lookahead_ms),
            gain: snap.gain,
            restarts: published.restarts,
            last_error: published.last_error.clone(),
            last_stderr: instance.and_then(|p| p.last_stderr()),
            command: instance.map(|p| p.launch().describe()),
            latency_calibrated: latency.is_some() && published.latency_kind == LatencyKind::Calibrated,
            latency_rechecks: published.rechecks,
            latency_mismatches: published.recheck_mismatches,
            recalibrations: published.recalibrations,
            sample_drift_frames: published.drift_frames,
        }
    }

    fn tick(&self, s: &mut Supervisor) {
        let desired = lock(&self.desired).clone();
        let sr = self.router.format().sample_rate;
        self.post_output_delay(desired.is_some());
        let now = self.now();

        let Some(desired) = desired else {
            self.router.set_want_processed(false);
            self.stop_instance(s);
            s.failure_active = false;
            s.missing_reported = false;
            s.planned = true;
            s.restart_reason = None;
            s.retry_calibration = false;
            self.set_state(ProcessingState::Off, self.off_detail());
            return;
        };

        // Redemarrage voulu (preset, licence, port, recalibration, nouvel essai de calibration) : fondu vers le brut, puis arret et relance.
        let signature_changed = s.running.is_some() && s.running_signature.as_deref() != Some(&desired.signature());
        if s.running.is_some() && (signature_changed || s.restart_reason.is_some()) {
            let reason = s.restart_reason.clone().unwrap_or_default();
            if s.restart_fast && !signature_changed {
                self.router.set_fast_release(true);
            }
            self.router.set_want_processed(false);
            if s.stop_requested_ticks == 0 {
                s.stop_requested_ticks = now;
            }
            self.set_state(
                ProcessingState::Starting,
                if signature_changed {
                    "Nouveau réglage de Stereo Tool (preset, licence ou port) : son brut aligné pendant le redémarrage.".to_owned()
                } else {
                    format!("{reason} : son brut aligné pendant le redémarrage de Stereo Tool.")
                },
            );
            if self.router.gain() > 0.0001 && ms(now - s.stop_requested_ticks) < 2000.0 {
                return;
            }
            tracing::info!(
                "Stereo Tool : {}, redemarrage sans couture",
                if signature_changed { "nouveau reglage" } else { &reason }
            );
            if signature_changed {
                s.retry_calibration = false;
            }
            self.stop_instance(s);
            s.planned = true;
            s.restart_reason = None;
            s.restart_fast = false;
            s.next_start_ticks = now;
        }

        match s.running.clone() {
            None => self.start_instance(s, &desired, now, sr),
            Some(instance) => self.supervise(s, instance.as_ref(), now, sr),
        }
    }

    fn start_instance(&self, s: &mut Supervisor, desired: &StereoToolLaunch, now: i64, sr: u32) {
        if now < s.next_start_ticks {
            if !s.planned {
                let error = lock(&self.published).last_error.clone();
                let error = error.as_deref().unwrap_or("Stereo Tool arrêté");
                let wait = (ms(s.next_start_ticks - now) / 1000.0).ceil();
                self.set_state(
                    ProcessingState::Failsafe,
                    format!("{error}. Son brut sur les sorties traitées, redémarrage dans {wait:.0} s."),
                );
            }
            return;
        }
        let executable = &desired.executable;
        if !Path::new(executable).is_file() {
            {
                let mut published = lock(&self.published);
                published.binary_found = false;
                published.last_error = Some(format!("Stereo Tool introuvable : {executable}"));
            }
            if !s.missing_reported {
                s.missing_reported = true;
                s.failure_active = true;
                s.last_failure_incident_ticks = now;
                self.raise_incident(
                    format!("Stereo Tool introuvable ({executable}) : les sorties traitées passent le son brut."),
                    false,
                );
            }
            s.next_start_ticks = now + ticks(self.options.missing_retry_ms);
            s.planned = false;
            self.set_state(
                ProcessingState::Failsafe,
                format!("Stereo Tool introuvable ({executable}) : son brut sur les sorties traitées."),
            );
            return;
        }
        lock(&self.published).binary_found = true;
        s.missing_reported = false;
        let instance = (self.factory)(desired);
        if let Err(error) = instance.start() {
            instance.stop();
            self.fail(s, format!("Stereo Tool ne démarre pas ({error})"));
            return;
        }
        s.running = Some(Arc::clone(&instance));
        s.running_signature = Some(desired.signature());
        s.stop_requested_ticks = 0;
        // L'incident de marge vit d'une instance a l'autre tant que le traite n'est pas revenu.
        s.current = InstanceState {
            healthy_since_ticks: now,
            margin_incident: s.current.margin_incident,
            ..InstanceState::default()
        };
        {
            let mut published = lock(&self.published);
            published.running = Some(Arc::clone(&instance));
            published.latency_kind = LatencyKind::None;
            published.latency_note = None;
            published.rechecks = 0;
            published.recheck_mismatches = 0;
            published.drift_frames = None;
        }
        s.calibration_attempt = if s.retry_calibration { 2 } else { 1 };
        s.retry_calibration = false;
        // Le signal de calibration remplace les premieres trames donnees au processus ; pose avant le rattachement.
        let signal = latency_calibrator::signal(sr, self.options.calibration.as_ref());
        instance.link().set_calibration(Arc::clone(&signal));
        s.signal = Some(signal);
        self.router.attach(Some(Arc::clone(instance.link())));
        let what = if s.calibration_attempt == 2 {
            "nouvel essai de calibration de sa latence"
        } else {
            "calibration de sa latence (signal de mesure, jamais diffusé)"
        };
        if s.planned {
            self.set_state(
                ProcessingState::Starting,
                format!("Démarrage de Stereo Tool : {what}, son brut en attendant."),
            );
        } else {
            self.set_state(
                ProcessingState::Failsafe,
                format!("Stereo Tool relancé : {what}, son brut en attendant."),
            );
        }
    }

    fn supervise(&self, s: &mut Supervisor, instance: &dyn StereoToolInstance, now: i64, sr: u32) {
        let o = &self.options;
        let link = instance.link();
        // --- sante du processus ---
        if instance.has_exited() {
            let tail = instance
                .last_stderr()
                .filter(|l| !l.is_empty())
                .map(|l| format!(" : {}", shortened(&l)));
            let code = instance.exit_code().map_or_else(|| "?".to_owned(), |c| c.to_string());
            self.fail(s, format!("Stereo Tool s'est arrêté (code {code}){}", tail.unwrap_or_default()));
            return;
        }
        if link.frames_received() == 0 {
            if ms(now - instance.started_ticks()) > f64::from(o.startup_grace_ms) {
                self.fail(
                    s,
                    format!("Stereo Tool ne rend aucun son {} s après son démarrage", o.startup_grace_ms / 1000),
                );
                return;
            }
        } else {
            let since_output = ms(now - link.last_output_ticks());
            let fed_after = ms(link.last_offer_ticks() - link.last_output_ticks());
            if since_output > f64::from(o.stall_ms) && fed_after > f64::from(o.stall_ms) {
                self.fail(s, format!("Stereo Tool ne répond plus (aucune sortie depuis {since_output:.0} ms)"));
                return;
            }
        }
        if link.garbage_samples() - s.current.garbage_seen > 4800 {
            self.fail(s, "Sortie de Stereo Tool illisible (échantillons invalides)".to_owned());
            return;
        }
        s.current.garbage_seen = link.garbage_samples();
        let feed = link.feed_dropped() - s.current.feed_dropped_seen;
        let output = link.output_dropped() - s.current.output_dropped_seen;
        if feed > 0 || output > 0 {
            // Des trames n'ont pas pu lui etre donnees, ou sa sortie a deborde : la correspondance des index est perdue. Jamais de realignement
            // en direct : fondu court vers le brut, puis redemarrage et calibration d'une instance neuve.
            s.current.feed_dropped_seen += feed;
            s.current.output_dropped_seen += output;
            tracing::warn!(
                "Stereo Tool : {feed} trame(s) d'entree et {output} trame(s) de sortie perdues, correspondance des index rompue"
            );
            // Rien rendu encore, ou deja recalibre pour la meme raison il y a moins d'une minute : il ne suit pas, c'est une panne (relance
            // avec recul, incident), pas une boucle de recalibrations.
            let last = s.last_forced_recalibration_ticks;
            if link.frames_received() == 0 || (last != 0 && ms(now - last) < 60_000.0) {
                self.fail(s, "Stereo Tool ne lit pas son entrée assez vite (trames perdues)".to_owned());
                return;
            }
            s.last_forced_recalibration_ticks = now;
            let reason = "Correspondance des échantillons rompue (entrée ou sortie de Stereo Tool saturée), recalibration";
            self.request_recalibration(s, reason.to_owned(), true, true, now);
            return;
        }
        if ms(now - s.current.healthy_since_ticks) > f64::from(o.stable_reset_ms) {
            s.backoff_ms = o.initial_backoff_ms;
        }

        // --- alignement : calibration (jamais changee ensuite), diagnostic ---
        self.align(s, now, link, sr);
        if s.restart_reason.is_some() {
            return;
        }
        self.publish_supervised(s, now, link, sr);
    }

    /// Demande le traite s'il est aligne et voulu, et publie l'etat qui en decoule.
    fn publish_supervised(&self, s: &mut Supervisor, now: i64, link: &ProcessorLink, sr: u32) {
        let waiting_state = |planned: bool| {
            if planned {
                ProcessingState::Starting
            } else {
                ProcessingState::Failsafe
            }
        };
        let bypass = self.bypass();
        let want = s.current.aligned && !bypass;
        if want {
            self.router.set_fast_release(false);
        }
        self.router.set_want_processed(want);
        let snap = self.router.snapshot();
        if bypass {
            self.set_state(
                ProcessingState::Bypass,
                if s.current.aligned {
                    "Bypass demandé : son brut aligné à l'antenne, Stereo Tool continue de tourner (retour immédiat)."
                } else {
                    "Bypass demandé : son brut à l'antenne ; Stereo Tool démarre en arrière-plan."
                }
                .to_owned(),
            );
            s.planned = false;
            return;
        }
        if want && snap.gain >= 0.999 {
            if s.failure_active {
                s.failure_active = false;
                self.raise_incident(
                    "Traitement Stereo Tool rétabli : les sorties traitées repassent par Stereo Tool.".to_owned(),
                    true,
                );
            }
            s.planned = false;
            s.current.margin_bad_since_ticks = 0;
            s.current.margin_incident = false;
            let latency_ms = frames_ms(link.latency_frames().unwrap_or(0).into(), sr);
            let margin = snap.min_lookahead_ms.or(snap.lookahead_ms).map(|m| format!(", marge {m:.0} ms"));
            let kind = match lock(&self.published).latency_kind {
                LatencyKind::Calibrated => "latence calibrée",
                LatencyKind::Hint => "latence reprise de la dernière calibration",
                LatencyKind::Music | LatencyKind::None => "latence non calibrée, mesurée sur la musique,",
            };
            self.set_state(
                ProcessingState::Processed,
                format!("Traité par Stereo Tool ({kind} {latency_ms:.0} ms{}).", margin.unwrap_or_default()),
            );
            return;
        }
        if want && snap.gain > 0.0 {
            return; // fondu en cours
        }
        if want && self.router.served_input_index() < link.live_input_index() {
            // Calibree, mais la sortie retardee sert encore des index dont l'entree de Stereo Tool etait la calibration : le traite de
            // l'antenne arrive dans (calibration − retard de sortie). Attente normale, pas une marge insuffisante.
            s.current.margin_bad_since_ticks = 0;
            self.set_state(
                waiting_state(s.planned),
                "Latence de Stereo Tool calibrée : le traité prend la main dès que le son de l'antenne traité atteint la sortie retardée."
                    .to_owned(),
            );
            return;
        }
        if want {
            // Aligne et voulu, mais le routeur refuse : la sortie arrive trop tard (marge sous la garde) ou vient de manquer.
            if s.current.margin_bad_since_ticks == 0 {
                s.current.margin_bad_since_ticks = now;
            }
            if ms(now - s.current.margin_bad_since_ticks) > 3000.0 {
                let delay = self.output_delay_ms();
                if !s.current.margin_incident {
                    s.current.margin_incident = true;
                    s.failure_active = true;
                    self.raise_incident(
                        format!(
                            "La sortie de Stereo Tool arrive trop tard pour le retard de {delay} ms : son brut. Augmentez le retard (radio-server stereotool enable --delay)."
                        ),
                        false,
                    );
                }
                self.set_state(
                    ProcessingState::Failsafe,
                    format!("La sortie de Stereo Tool arrive trop tard (retard de sortie {delay} ms insuffisant) : son brut."),
                );
            }
            return;
        }
        let waiting = if !s.current.fallback {
            "Stereo Tool tourne : calibration de sa latence (signal de mesure, jamais diffusé), son brut en attendant."
        } else if s.current.latency_incident {
            "Latence de Stereo Tool non calibrée et pas encore mesurable sur la musique (antenne silencieuse ?) : son brut en attendant."
        } else {
            "Latence de Stereo Tool non calibrée : mesure sur la musique en cours, son brut en attendant."
        };
        self.set_state(waiting_state(s.planned), waiting.to_owned());
    }

    /// Le niveau regle vaut aussi traitement desactive : les sorties « traité » ne remontent pas d'un coup quand on coupe Stereo Tool
    /// (complement ADR-0041 du 2026-11-05).
    fn off_detail(&self) -> String {
        let db = self.router.processed_gain_db();
        if db < 0.0 {
            // Format « 0.# », a la francaise.
            let reduction = text::fixed(-db, 1);
            let reduction = reduction
                .strip_suffix(".0")
                .map_or_else(|| reduction.replace('.', ","), str::to_owned);
            format!("Traitement intégré désactivé : les sorties « traité » prennent le son du bus, réduit de {reduction} dB.")
        } else {
            "Traitement intégré désactivé : les sorties prennent le son du bus tel quel.".to_owned()
        }
    }

    // ------------------------------------------------------------------ alignement

    fn align(&self, s: &mut Supervisor, now: i64, link: &Arc<ProcessorLink>, sr: u32) {
        if !s.current.aligned {
            if s.current.fallback {
                self.measure_without_calibration(s, now, link, sr);
            } else {
                self.calibrate(s, now, link, sr);
            }
            return;
        }
        self.recheck(s, now, link, sr);
        if s.restart_reason.is_none() {
            self.check_sample_conservation(s, now, link, sr);
        }
    }

    /// Pose la latence de l'instance : definitive.
    fn aligned(&self, s: &mut Supervisor, now: i64, link: &ProcessorLink, frames: i32, kind: LatencyKind, note: String) {
        link.set_latency_frames(Some(frames));
        s.current.aligned = true;
        s.current.next_measure_ticks = now + ticks(self.options.recheck_every_ms);
        let mut published = lock(&self.published);
        published.latency_kind = kind;
        published.latency_note = Some(note);
    }

    /// Cherche le balayage dans les premieres trames de sortie : un essai a la fin du signal + 1 s, le dernier quand la plage de recherche est
    /// couverte.
    fn calibrate(&self, s: &mut Supervisor, now: i64, link: &Arc<ProcessorLink>, sr: u32) {
        let Some(signal) = s.signal.clone() else { return };
        if let Some(done) = finished(&mut s.current.calibration) {
            let r = done.unwrap_or_else(|| LatencyCalibrationResult {
                outcome: CalibrationOutcome::NotFound,
                latency_frames: 0,
                peak_ratio: 0.0,
                note: "calcul interrompu".to_owned(),
            });
            match r.outcome {
                CalibrationOutcome::Found => {
                    let frames = r.latency_frames;
                    self.aligned(
                        s,
                        now,
                        link,
                        frames,
                        LatencyKind::Calibrated,
                        format!("calibrée au démarrage : {}", r.note),
                    );
                    tracing::info!(
                        "Stereo Tool : latence calibree {:.1} ms ({frames} trames ; {})",
                        r.latency_ms(sr),
                        r.note
                    );
                    if let Some(signature) = s.running_signature.clone().filter(|_| frames >= 0) {
                        self.latency_measured.raise(&StereoToolLatencyMeasured {
                            latency_frames: frames,
                            signature,
                        });
                    }
                    return;
                }
                CalibrationOutcome::NeedMore if s.current.calibration_stage < 2 => {}
                CalibrationOutcome::NeedMore | CalibrationOutcome::NotFound => {
                    self.calibration_failed(s, now, &r.note);
                    return;
                }
            }
        }
        if s.current.calibration.is_some() {
            return;
        }
        let recorded = link.calibration_recorded();
        let is_final = recorded >= signal.capture_frames();
        let stage = if is_final {
            2
        } else if recorded >= signal.first_attempt_frames() {
            1
        } else {
            0
        };
        if stage <= s.current.calibration_stage {
            return;
        }
        let output = link.calibration_output(if is_final { signal.capture_frames() } else { recorded });
        match Analysis::run(move || latency_calibrator::locate(&signal, &output, is_final)) {
            Ok(analysis) => {
                s.current.calibration_stage = stage;
                s.current.calibration = Some(analysis);
            }
            // Repris au pas suivant.
            Err(error) => tracing::warn!("Superviseur Stereo Tool : {error}"),
        }
    }

    fn calibration_failed(&self, s: &mut Supervisor, now: i64, note: &str) {
        if s.calibration_attempt < 2 {
            tracing::warn!("Stereo Tool : signal de calibration introuvable dans sa sortie ({note}) ; nouvel essai avec un processus neuf");
            s.retry_calibration = true;
            s.restart_reason = Some("Signal de calibration introuvable dans la sortie de Stereo Tool, nouvel essai".to_owned());
            s.restart_fast = false;
            return;
        }
        s.current.fallback = true;
        s.current.first_measure_ticks = 0;
        s.current.next_measure_ticks = now;
        tracing::warn!(
            "Stereo Tool : signal de calibration introuvable apres deux essais ({note}) ; latence non calibree, mesure sur la musique (confiance {:.2} exigee)",
            self.options.fallback_min_confidence
        );
        self.raise_incident(
            "Latence de Stereo Tool non calibrée : le signal de calibration reste introuvable dans sa sortie (deux essais). Mesure sur la musique, moins sûre ; son brut tant qu'elle n'est pas nette.".to_owned(),
            false,
        );
    }

    /// Calibration echouee deux fois : mesure sur la musique, acceptee seulement nette (confiance haute) et confirmee par une seconde mesure.
    fn measure_without_calibration(&self, s: &mut Supervisor, now: i64, link: &Arc<ProcessorLink>, sr: u32) {
        let o = &self.options;
        if let Some(done) = finished(&mut s.current.measure) {
            let waited = (s.current.first_measure_ticks != 0).then(|| ms(now - s.current.first_measure_ticks));
            let hint = self
                .latency_hint_frames()
                .filter(|_| waited.is_some_and(|w| w > f64::from(o.hint_after_ms)));
            if let Some(est) = done.flatten().filter(|e| e.confidence >= o.fallback_min_confidence) {
                let frames = est.latency_frames;
                if s.current.fallback_candidate.is_some_and(|previous| (previous - frames).abs() <= 2) {
                    let note = format!("non calibrée, mesurée sur la musique : {}", est.note);
                    self.aligned(s, now, link, frames, LatencyKind::Music, note);
                    tracing::warn!(
                        "Stereo Tool : latence NON calibree, mesuree sur la musique {:.1} ms ({frames} trames, {})",
                        est.latency_ms(sr),
                        est.note
                    );
                    return;
                }
                s.current.fallback_candidate = Some(frames);
            } else if let Some(hint) = hint {
                let note =
                    "reprise de la dernière calibration de ce preset (calibration de ce démarrage impossible, musique non mesurable)";
                self.aligned(s, now, link, hint, LatencyKind::Hint, note.to_owned());
                tracing::warn!(
                    "Stereo Tool : latence non calibree ni mesurable, reprise de la derniere calibration connue ({hint} trames)"
                );
                return;
            } else if waited.is_some_and(|w| w > f64::from(2 * o.hint_after_ms)) && !s.current.latency_incident {
                s.current.latency_incident = true;
                s.failure_active = true;
                self.raise_incident(
                    "Latence de Stereo Tool ni calibrée ni mesurable (antenne silencieuse ?) : son brut sur les sorties traitées en attendant."
                        .to_owned(),
                    false,
                );
            }
        }
        self.start_music_measure(s, now, link, sr, o.measure_every_ms);
    }

    /// Verification periodique sur la musique, DIAGNOSTIC seulement : la latence en cours ne change jamais. Une contradiction nette, repetee,
    /// identique et plus courte qu'un temps musical demande une recalibration propre (redemarrage sans couture), jamais un realignement en
    /// direct.
    fn recheck(&self, s: &mut Supervisor, now: i64, link: &Arc<ProcessorLink>, sr: u32) {
        if self.options.recheck_every_ms <= 0 {
            return;
        }
        if let Some(done) = finished(&mut s.current.measure) {
            lock(&self.published).rechecks += 1;
            if let (Some(est), Some(current)) = (done.flatten(), link.latency_frames()) {
                self.compare(s, now, &est, current, sr);
                if s.restart_reason.is_some() {
                    return;
                }
            }
        }
        self.start_music_measure(s, now, link, sr, self.options.recheck_every_ms);
    }

    fn compare(&self, s: &mut Supervisor, now: i64, est: &LatencyEstimate, current: i32, sr: u32) {
        let o = &self.options;
        let frames = est.latency_frames;
        let d = frames - current;
        if d.abs() <= 2 {
            s.current.recheck_streak = 0;
            s.current.recheck_streak_value = None;
            tracing::debug!(
                "Stereo Tool : verification sur la musique concordante ({frames} trames, {})",
                est.note
            );
            return;
        }
        let beat_like = i64::from(d.abs()) >= frames_of(o.min_beat_ms, sr);
        let strong = est.sample_accurate
            && est.confidence >= o.recalibrate_min_confidence
            && est.waveform_correlation >= o.recalibrate_min_confidence;
        if strong && !beat_like {
            if s.current.recheck_streak_value.is_some_and(|v| (v - frames).abs() <= 2) {
                s.current.recheck_streak += 1;
            } else {
                s.current.recheck_streak = 1;
                s.current.recheck_streak_value = Some(frames);
            }
        } else {
            s.current.recheck_streak = 0;
            s.current.recheck_streak_value = None;
        }
        let why = if beat_like {
            "multiple d'un temps musical plausible : ambiguite de la musique".to_owned()
        } else if strong {
            format!("nette, {} de suite", s.current.recheck_streak)
        } else {
            "peu sure".to_owned()
        };
        let kind = {
            let mut published = lock(&self.published);
            published.recheck_mismatches += 1;
            if published.latency_kind == LatencyKind::Calibrated {
                "calibrees"
            } else {
                "en cours"
            }
        };
        tracing::info!(
            "Stereo Tool : verification sur la musique (diagnostic) : {frames} trames contre {current} {kind} (ecart {d} trames, {:.1} ms, {why}) ; latence inchangee [{}]",
            frames_ms(d.into(), sr),
            est.note
        );
        if s.current.recheck_streak >= o.recalibrate_after_mismatches {
            s.current.recheck_streak = 0;
            s.current.recheck_streak_value = None;
            let reason = format!(
                "Latence de Stereo Tool contredite {} fois de suite par la musique ({frames} trames au lieu de {current}), recalibration",
                o.recalibrate_after_mismatches
            );
            self.request_recalibration(s, reason, false, false, now);
        }
    }

    fn start_music_measure(&self, s: &mut Supervisor, now: i64, link: &Arc<ProcessorLink>, sr: u32, every_ms: i32) {
        if s.current.measure.is_some() || now < s.current.next_measure_ticks {
            return;
        }
        let window = frames_of(self.options.measure_window_ms, sr) as usize;
        let max_lag = frames_of(self.options.max_latency_ms, sr) as usize;
        // L'entree de la fenetre doit etre le son de l'antenne reellement donne (apres la calibration).
        if link.frames_received() < (link.calibration_frames() + window + max_lag + sr as usize / 2) as i64 {
            return;
        }
        if s.current.first_measure_ticks == 0 {
            s.current.first_measure_ticks = now;
        }
        s.current.next_measure_ticks = now + ticks(every_ms);
        let (router, link) = (Arc::clone(&self.router), Arc::clone(link));
        let measure = Analysis::run(move || {
            let window = router.capture(&link, window, max_lag, Duration::from_secs(1))?;
            latency_estimator::estimate(&window)
        });
        match measure {
            Ok(analysis) => s.current.measure = Some(analysis),
            // Reprise au rythme prevu.
            Err(error) => tracing::warn!("Superviseur Stereo Tool : {error}"),
        }
    }

    /// Conservation des echantillons : Stereo Tool en tube sans -l doit rendre exactement autant de trames qu'il en recoit. Le minimum des
    /// trames en vol (donnees − recues) par fenetre est stable dans ce cas ; s'il derive, des trames ont ete ajoutees (silence de remplissage)
    /// ou perdues, la latence calibree ne vaut plus : recalibration propre.
    fn check_sample_conservation(&self, s: &mut Supervisor, now: i64, link: &ProcessorLink, sr: u32) {
        let o = &self.options;
        if o.drift_window_ms <= 0 {
            return;
        }
        let current = &mut s.current;
        let in_flight = link.frames_fed() - link.frames_received();
        if current.drift_window_start_ticks == 0 {
            current.drift_window_start_ticks = now;
        }
        let min = current.drift_window_min.map_or(in_flight, |min| min.min(in_flight));
        current.drift_window_min = Some(min);
        if ms(now - current.drift_window_start_ticks) < f64::from(o.drift_window_ms) {
            return;
        }
        current.drift_window_min = None;
        current.drift_window_start_ticks = now;
        let Some(baseline) = current.drift_baseline else {
            current.drift_baseline = Some(min);
            lock(&self.published).drift_frames = Some(0);
            return;
        };
        let drift = baseline - min;
        lock(&self.published).drift_frames = Some(drift);
        if drift.abs() <= frames_of(o.drift_limit_ms, sr) {
            current.drift_strikes = 0;
            return;
        }
        current.drift_strikes += 1;
        if current.drift_strikes < 2 {
            return;
        }
        current.drift_strikes = 0;
        let sense = if drift > 0 {
            "rend plus de trames qu'il n'en reçoit (silence ajouté ?)"
        } else {
            "rend moins de trames qu'il n'en reçoit (trames perdues)"
        };
        tracing::warn!(
            "Stereo Tool : {sense} : derive de {drift} trames ({:.0} ms) depuis la calibration",
            frames_ms(drift, sr)
        );
        let gap = frames_ms(drift.abs(), sr);
        if !current.drift_incident {
            current.drift_incident = true;
            self.raise_incident(
                format!(
                    "Stereo Tool {sense} : écart de {gap:.0} ms depuis la calibration. Recalibration ; vérifier que -l (faible latence) n'est pas passé."
                ),
                false,
            );
        }
        let reason = format!("Stereo Tool ne conserve pas le nombre d'échantillons (écart de {gap:.0} ms), recalibration");
        self.request_recalibration(s, reason, false, false, now);
    }

    /// Recalibration propre : fondu vers le brut, arret, instance neuve, calibration, retour au traite. Jamais de realignement en direct.
    fn request_recalibration(&self, s: &mut Supervisor, reason: String, fast: bool, force: bool, now: i64) {
        if s.restart_reason.is_some() {
            return;
        }
        if !force {
            let last = s.last_auto_recalibration_ticks;
            if last != 0 && ms(now - last) < f64::from(self.options.recalibrate_min_interval_ms) {
                tracing::warn!(
                    "Stereo Tool : {reason} differee (derniere recalibration automatique il y a {:.0} min)",
                    ms(now - last) / 60_000.0
                );
                return;
            }
            s.last_auto_recalibration_ticks = now;
        }
        lock(&self.published).recalibrations += 1;
        tracing::warn!("Stereo Tool : {reason} (redemarrage sans couture, son brut aligne en attendant)");
        s.restart_reason = Some(reason);
        s.restart_fast = fast;
        if fast {
            self.router.set_fast_release(true);
        }
        self.router.set_want_processed(false);
    }

    // ------------------------------------------------------------------ pannes

    fn fail(&self, s: &mut Supervisor, reason: String) {
        let now = self.now();
        {
            let mut published = lock(&self.published);
            published.last_error = Some(reason.clone());
            published.restarts += 1;
        }
        s.restart_reason = None;
        s.retry_calibration = false;
        // Secours : fondu court vers le brut sur ce qui reste de sortie traitee en avance, puis seulement le processus est lache.
        self.router.set_fast_release(true);
        self.router.set_want_processed(false);
        let fade = Instant::now();
        while self.router.gain() > 0.0001 && fade.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(5));
        }
        self.stop_instance(s);
        let delay = s.backoff_ms;
        s.backoff_ms = self.options.max_backoff_ms.min(delay.saturating_mul(2));
        s.next_start_ticks = now + ticks(delay);
        tracing::warn!(
            "Stereo Tool : {reason} ; secours brut, relance dans {} s",
            f64::from(delay) / 1000.0
        );
        let seconds = (delay / 1000).max(1);
        if !s.failure_active || ms(now - s.last_failure_incident_ticks) > f64::from(self.options.repeat_incident_ms) {
            s.failure_active = true;
            s.last_failure_incident_ticks = now;
            self.raise_incident(
                format!("{reason} : son brut sur les sorties traitées, redémarrage dans {seconds} s."),
                false,
            );
        }
        s.planned = false;
        self.set_state(
            ProcessingState::Failsafe,
            format!("{reason}. Son brut sur les sorties traitées, redémarrage dans {seconds} s."),
        );
    }

    fn stop_instance(&self, s: &mut Supervisor) {
        let Some(instance) = s.running.take() else { return };
        lock(&self.published).running = None;
        s.running_signature = None;
        self.router.attach(None);
        s.current.measure = None;
        s.current.calibration = None;
        // Le routeur lache le lien au bloc suivant ; on attend un peu pour qu'il ne nourrisse plus un processus arrete.
        let limit = Instant::now() + Duration::from_millis(200);
        while self.router.current().is_some_and(|link| Arc::ptr_eq(&link, instance.link())) && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(5));
        }
        instance.stop();
    }

    fn raise_incident(&self, message: String, recovered: bool) {
        self.incident.raise(&StereoToolIncident { message, recovered });
    }

    fn set_state(&self, state: ProcessingState, detail: String) {
        {
            let mut published = lock(&self.published);
            let same_state = state == published.state;
            if same_state && detail == published.detail {
                return;
            }
            // La marge et la latence bougent a chaque mesure (plusieurs fois par seconde) : le journal ne garde que les changements d'etat
            // ou de texte (chiffres ignores), sinon il ecrivait la meme ligne cinq fois par seconde (staging, 03/10).
            let worth_logging = !same_state || !without_digits(&detail).eq(without_digits(&published.detail));
            if !same_state {
                published.state_since = DateTime::utc_now();
            }
            if worth_logging {
                tracing::info!("Traitement : {} — {detail}", StereoToolEngine::label(state));
            }
            published.state = state;
            published.detail = detail;
        }
        self.state_changed.raise(&self.status());
    }
}

fn shortened(line: &str) -> String {
    match text::truncate(line, 160) {
        kept if kept.len() < line.len() => format!("{kept}…"),
        kept => kept.to_owned(),
    }
}

fn without_digits(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars().filter(|c| !c.is_ascii_digit())
}
