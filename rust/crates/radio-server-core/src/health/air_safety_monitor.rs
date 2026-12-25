//! Porte de `Health/AirSafetyMonitor.cs`.

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, PlayoutMode};
use radio_contracts::DateTime;
use tokio::runtime::Handle;
use tracing::Instrument;

use crate::error::Result;
use crate::support::{lock, minutes_seconds};

/// Ce que la securite d'antenne peut faire ; implemente sur le service d'antenne, bouchonne dans les tests.
#[async_trait]
pub trait AirSafetyActions: Send + Sync {
    /// Le serveur tient l'antenne (sinon un silence est l'affaire du studio qui la tient).
    fn holds_air(&self) -> bool;
    fn mode(&self) -> PlayoutMode;
    fn has_pending_entries(&self) -> bool;
    fn is_playing(&self) -> bool;
    fn play_next(&self);
    fn resume(&self);
    /// Insere des elements de secours (categorie de secours, sinon les moins recemment diffuses). Rend le nombre insere.
    async fn emergency_fill(&self, count: usize) -> Result<usize>;
    fn incident(&self, kind: &str, message: String);
    /// Declencheur Silence du moteur d'actions (liaisons configurees par l'exploitant).
    async fn trigger_silence_actions(&self);
}

#[derive(Debug, Clone, Copy)]
pub struct AirSafetyOptions {
    /// Apres le silence declare, delai avant la premiere action automatique (laisse le temps aux actions configurees).
    pub grace_before_action: TimeSpan,
    /// Entre deux paliers d'escalade.
    pub escalation: TimeSpan,
    pub emergency_items: usize,
    /// Playlist vide et rien a tirer : les essais s'espacent en doublant depuis `escalation`, jusqu'a ce plafond.
    pub empty_retry_max: TimeSpan,
    /// Playlist vide et rien a tirer : le premier echec est un incident, puis un rappel a cette periode.
    pub empty_reminder: TimeSpan,
}

impl Default for AirSafetyOptions {
    fn default() -> Self {
        AirSafetyOptions {
            grace_before_action: TimeSpan::from_secs(5),
            escalation: TimeSpan::from_secs(15),
            emergency_items: 5,
            empty_retry_max: TimeSpan::from_secs(120),
            empty_reminder: TimeSpan::from_secs(3600),
        }
    }
}

/// Securite d'antenne : quand le silence est declare et que le serveur tient l'antenne en AUTO, escalade bornee : 1) declencheur Silence du moteur d'actions
/// (l'exploitant a pu configurer quoi faire) ; 2) apres la grace, si toujours silencieux : element suivant (ou reprise si rien n'est en cours) ; 3) au palier suivant,
/// si la playlist est vide : remplissage de secours puis element suivant ; 4) puis on recommence a chaque palier. Chaque etape est un incident. Le retour du son arrete
/// l'escalade et dit la duree du trou. En ASSIST / LIVE ou quand un studio tient l'antenne : incident seulement.
///
/// Station sans rien a diffuser (playlist vide, aucun element de secours) : essais espaces et incident unique avec un rappel, au lieu d'un passage complet du catalogue
/// et d'une ligne d'incident toutes les 15 s ; une ligne qui arrive dans la playlist est servie au tour suivant (1 s).
pub struct AirSafetyMonitor {
    actions: Arc<dyn AirSafetyActions>,
    options: AirSafetyOptions,
    interventions: AtomicI32,
    silence: Mutex<Option<Silence>>,
    runtime: Handle,
}

/// Le silence en cours.
struct Silence {
    next_step_utc: DateTime,
    step: i32,
    empty_fails: i32,
    last_empty_incident_utc: Option<DateTime>,
}

impl AirSafetyMonitor {
    /// A creer dans un runtime tokio.
    pub fn new(actions: Arc<dyn AirSafetyActions>, options: AirSafetyOptions) -> Self {
        AirSafetyMonitor {
            actions,
            options,
            interventions: AtomicI32::new(0),
            silence: Mutex::new(None),
            runtime: Handle::current(),
        }
    }

    pub fn interventions(&self) -> i32 {
        self.interventions.load(Ordering::Relaxed)
    }

    pub fn is_escalating(&self) -> bool {
        lock(&self.silence).is_some()
    }

    /// A brancher sur le debut de silence du detecteur : rend la main tout de suite, de n'importe quel thread.
    pub fn on_silence_started(&self, since_utc: DateTime) {
        *lock(&self.silence) = Some(Silence {
            next_step_utc: DateTime::utc_now().plus(self.options.grace_before_action),
            step: 0,
            empty_fails: 0,
            last_empty_incident_utc: None,
        });
        let since = since_utc.naive().format("%H:%M:%S");
        let studio = match self.actions.holds_air() {
            true => "",
            false => " (antenne tenue par un studio : pas d'action automatique)",
        };
        self.actions
            .incident("silence", format!("Silence à l'antenne depuis {since} UTC{studio}"));
        let actions = Arc::clone(&self.actions);
        self.runtime
            .spawn(async move { actions.trigger_silence_actions().await }.in_current_span());
    }

    /// A brancher sur le retour du son.
    pub fn on_silence_ended(&self, duration: TimeSpan) {
        let steps = lock(&self.silence).take().map_or(0, |s| s.step);
        let steps = match steps {
            0 => String::new(),
            steps => format!(" ({steps} intervention(s) automatique(s))"),
        };
        let duration = minutes_seconds(duration);
        self.actions
            .incident("silence-fin", format!("Retour du son après {duration} de silence{steps}"));
    }

    /// A appeler regulierement (1 s), une fois a la fois : execute le palier d'escalade du en cas de silence persistant.
    pub async fn tick(&self, now_utc: DateTime) {
        // Station vide qui attend son prochain essai : une ligne arrivee dans la playlist n'attend pas.
        let empty = lock(&self.silence).as_ref().is_some_and(|s| s.empty_fails > 0);
        let content_arrived = empty && self.actions.has_pending_entries();
        let step = {
            let mut silence = lock(&self.silence);
            let Some(silence) = silence.as_mut() else { return };
            if now_utc < silence.next_step_utc && !content_arrived {
                return;
            }
            silence.step += 1;
            silence.next_step_utc = now_utc.plus(self.options.escalation);
            if content_arrived {
                silence.fed();
            }
            silence.step
        };
        let mode = self.actions.mode();
        if !self.actions.holds_air() || mode != PlayoutMode::Auto {
            if step == 1 {
                let message = match self.actions.holds_air() {
                    true => format!("Silence persistant en mode {mode} : aucune action automatique (l'animateur a la main)"),
                    false => "Silence persistant : l'antenne est tenue par un studio".to_owned(),
                };
                self.actions.incident("silence", message);
            }
            return;
        }
        self.interventions.fetch_add(1, Ordering::Relaxed);
        if !self.actions.has_pending_entries() {
            match self.actions.emergency_fill(self.options.emergency_items).await {
                Ok(0) => return self.nothing_to_draw(now_utc),
                Ok(n) => {
                    let silent = lock(&self.silence).as_mut().map(Silence::fed).is_some();
                    self.actions
                        .incident("silence-secours", format!("Playlist vide : {n} élément(s) de secours insérés"));
                    if !silent {
                        return; // le son est revenu pendant le tirage : en C#, l'element a l'antenne etait saute
                    }
                }
                Err(error) => {
                    self.actions.incident("silence-action", format!("Palier {step} en échec : {error}"));
                    return;
                }
            }
        }
        let done = if self.actions.is_playing() {
            self.actions.play_next();
            "passage à l'élément suivant"
        } else {
            self.actions.resume();
            "reprise de l'antenne à l'heure courante"
        };
        self.actions.incident("silence-action", format!("Palier {step} : {done}"));
    }

    /// Rien a tirer : prochain essai plus tard (double a chaque echec, borne), incident au premier echec puis en rappel seulement.
    fn nothing_to_draw(&self, now_utc: DateTime) {
        let fails = {
            let mut silence = lock(&self.silence);
            let Some(silence) = silence.as_mut() else { return }; // le son est revenu pendant l'essai
            silence.empty_fails = silence.empty_fails.saturating_add(1);
            let doubled = self.options.escalation.ticks().saturating_mul(1 << silence.empty_fails.min(16));
            let wait = TimeSpan::from_ticks(doubled).min(self.options.empty_retry_max);
            silence.next_step_utc = now_utc.plus(wait);
            let reminded = silence.last_empty_incident_utc;
            if reminded.is_some_and(|last| now_utc.since(last) < self.options.empty_reminder) {
                return;
            }
            silence.last_empty_incident_utc = Some(now_utc);
            silence.empty_fails
        };
        let still = match fails {
            1 => String::new(),
            fails => format!(" (toujours rien après {fails} essais)"),
        };
        self.actions.incident(
            "silence-secours",
            format!("Playlist vide et aucun élément de secours disponible{still}"),
        );
    }
}

impl Silence {
    fn fed(&mut self) {
        self.empty_fails = 0;
        self.last_empty_incident_utc = None;
    }
}
