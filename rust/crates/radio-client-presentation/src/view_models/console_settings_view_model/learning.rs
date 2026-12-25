//! Écoute (numero de fader, identifiant de touche) et apprentissage par l'exemple d'une regle.

use std::{cell::RefCell, rc::Rc, time::Duration};

use futures_util::future::abortable;
use radio_automation::remote::{
    ConsoleActionKind, ConsoleFrame, ConsoleMessage, ConsoleSignature, ConsoleTriggerKind, LearnSession, console_labels as labels,
};
use radio_contracts::DateTime;
use radio_ui::model::{Dispatcher, delay};

use super::{ConsoleRuleViewModel, ConsoleSettingsViewModel};
use crate::services::ConsoleService;

/// Écoute du bruit de fond, sans toucher a la console.
const BASELINE_DURATION: Duration = Duration::from_secs(2);
/// Apres la premiere trame nouvelle, on attend encore un peu : un geste en produit souvent plusieurs.
const SETTLE_DURATION: Duration = Duration::from_millis(700);
const GESTURE_TIMEOUT: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Ce qu'un message de la console apporte a l'ecoute.
struct Heard {
    fader: Option<i32>,
    key_id: Option<i32>,
    status: String,
}

/// `None` : le message ne dit rien (mesureurs, valeurs de fader, relachements).
fn hear(frame: &ConsoleFrame, for_key: bool) -> Option<Heard> {
    let heard = |fader, key_id, status| Some(Heard { fader, key_id, status });
    match ConsoleMessage::parse(&frame.bytes)? {
        ConsoleMessage::FaderState(state) if !for_key => heard(
            Some(state.fader),
            None,
            format!("Fader {} détecté ({})", state.fader, state.short_state_text()),
        ),
        ConsoleMessage::Key(key) if key.pressed => {
            let offset = key.key_offset().unwrap_or_default();
            match (for_key, key.fader()) {
                (true, fader) => {
                    let place = match fader {
                        Some(fader) if key.is_on_key() => format!(" (ON du fader {fader})"),
                        Some(fader) => format!(" (touche {offset} du fader {fader})"),
                        None => String::new(),
                    };
                    let id = i32::from(key.id);
                    heard(fader, Some(id), format!("Touche {} détectée{place}", labels::key_id(id)))
                }
                (false, Some(fader)) => {
                    let name = if key.is_on_key() { "ON".to_owned() } else { offset.to_string() };
                    heard(Some(fader), None, format!("Fader {fader} détecté (touche {name})"))
                }
                (false, None) => None,
            }
        }
        _ => None,
    }
}

fn seconds_left(elapsed: Duration) -> u64 {
    GESTURE_TIMEOUT.saturating_sub(elapsed).as_millis().div_ceil(1000) as u64
}

fn detail(session: &LearnSession) -> String {
    format!(
        "Bruit connu : {} trame(s) · reçues pendant le geste : {} · nouvelles : {}",
        session.noise_count(),
        session.gesture_frames(),
        session.candidates().len()
    )
}

/// Consigne en clair selon l'action : fader, touche CUE / PFL, touche.
fn gesture_hint(rule: &ConsoleRuleViewModel, on: bool) -> String {
    let fader = rule
        .channel()
        .map_or_else(|| "le fader".to_owned(), |channel| format!("le fader {channel}"));
    let (press, release) = ("appuyez sur la touche", "relâchez la touche");
    if rule.kind() == ConsoleTriggerKind::Key {
        return if on { press } else { release }.to_owned();
    }
    match (rule.action_kind(), on) {
        (ConsoleActionKind::DeckAPlay | ConsoleActionKind::DeckBPlay, true) => format!("ouvrez {fader}"),
        (ConsoleActionKind::DeckAPlay | ConsoleActionKind::DeckBPlay, false) => format!("refermez {fader}"),
        (ConsoleActionKind::DeckAPfl | ConsoleActionKind::DeckBPfl, true) => "appuyez sur la touche CUE / PFL de la voie".to_owned(),
        (ConsoleActionKind::DeckAPfl | ConsoleActionKind::DeckBPfl, false) => "éteignez la touche CUE / PFL".to_owned(),
        (ConsoleActionKind::Cartwall, true) => press.to_owned(),
        (ConsoleActionKind::Cartwall, false) => release.to_owned(),
        (_, true) => "ouvrez le fader ou appuyez sur la touche".to_owned(),
        (_, false) => "refermez le fader ou relâchez la touche".to_owned(),
    }
}

impl ConsoleSettingsViewModel {
    /// Etapes de `learn_step` pendant une ecoute ; 1 a 3 sont celles de l'apprentissage.
    pub const LISTEN_FADER_STEP: i32 = 4;
    pub const LISTEN_KEY_STEP: i32 = 5;

    /// La console connectee, si rien n'est deja en cours. `missing` : ce qu'on ecrit sans liaison possible, puis sans connexion.
    fn connected(&self, missing: [&str; 2]) -> Option<Rc<ConsoleService>> {
        let problem = match &self.service {
            None => missing[0],
            Some(service) if !service.is_connected() => missing[1],
            Some(_) if self.is_learning.get() => return None,
            Some(service) => return Some(service.clone()),
        };
        self.set_status(problem, true);
        None
    }

    /// Fait une ecoute, que Annuler interrompt : `None`.
    async fn cancellable<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let (work, handle) = abortable(work);
        self.learning.replace(Some(handle));
        self.is_learning.set(true);
        let result = work.await.ok();
        self.is_learning.set(false);
        self.learn_step.set(0);
        self.learning.take();
        result
    }

    /// Ecoute la console 20 s au plus : le premier message utile remplit la regle (numero de fader, identifiant de touche).
    pub(super) async fn listen(self: Rc<Self>, rule: Rc<ConsoleRuleViewModel>, for_key: bool) {
        let missing = [
            "Écoute indisponible dans cette fenêtre.",
            "Connectez la console d'abord (bouton Connecter).",
        ];
        let Some(service) = self.connected(missing) else { return };
        let result = Rc::new(RefCell::new(None));
        let receiving = result.clone();
        let _frames = service.frame_received.subscribe(move |frame| {
            let mut result = receiving.borrow_mut();
            if result.is_none() {
                *result = hear(frame, for_key);
            }
        });
        let label = rule.label.get();
        let (step, title, instruction) = if for_key {
            (
                Self::LISTEN_KEY_STEP,
                format!("Écoute de la touche pour « {label} »"),
                "Appuyez sur la touche voulue sur la console… (20 s)",
            )
        } else {
            (
                Self::LISTEN_FADER_STEP,
                format!("Écoute du fader pour « {label} »"),
                "Ouvrez ou fermez le fader voulu sur la console, ou appuyez sur sa touche ON… (20 s)",
            )
        };
        self.learn_step.set(step);
        self.learn_title.set(title);
        self.learn_instruction.set(instruction);
        self.learn_detail.set("Rien reçu pour l'instant · 20 s");
        let heard = self.cancellable(async {
            let start = Dispatcher::now();
            loop {
                delay(POLL_INTERVAL).await;
                let elapsed = Dispatcher::now() - start;
                let heard = result.take();
                if heard.is_some() || elapsed >= GESTURE_TIMEOUT {
                    return heard;
                }
                self.learn_detail
                    .set(format!("Rien reçu pour l'instant · {} s", seconds_left(elapsed)));
            }
        });
        match heard.await {
            None => self.set_status("Écoute annulée.", false),
            Some(None) => self.set_status("Rien reçu en 20 s : la console est-elle reliée ?", true),
            Some(Some(heard)) => {
                if let Some(fader) = heard.fader {
                    rule.channel_text.set(fader.to_string());
                }
                if let Some(id) = heard.key_id {
                    rule.set_key_id(id);
                }
                self.set_status(format!("{}. Enregistrez pour conserver la règle.", heard.status), false);
            }
        }
    }

    /// Etapes guidees : 2 s sans toucher (bruit de fond, complete par les trames de la derniere minute), le geste, puis pour une regle suivie le retour au
    /// repos.
    pub(super) async fn learn(self: Rc<Self>, rule: Rc<ConsoleRuleViewModel>) {
        let missing = [
            "Apprentissage indisponible dans cette fenêtre.",
            "Connectez d'abord la console (bouton Connecter) : l'apprentissage écoute ses trames.",
        ];
        let Some(service) = self.connected(missing) else { return };
        let framing = service
            .link()
            .map_or_else(|| self.selected_framing.with(|option| option.framing), |link| link.framing());
        let mut session = LearnSession::new(framing, BASELINE_DURATION.into());
        session.seed_baseline(&service.recent_frames(), LearnSession::MIN_REPEATS);
        session.start(DateTime::utc_now());
        self.learn_step.set(1);
        self.learn_title.set(format!("Apprentissage de « {} »", rule.label.get()));
        self.learn_instruction
            .set("1. Ne touchez à rien pendant 2 secondes : le poste écoute le bruit de fond de la console.");
        self.learn_detail.set(detail(&session));

        let session = Rc::new(RefCell::new(session));
        let (receiving, this) = (session.clone(), Rc::downgrade(&self));
        let _frames = service.frame_received.subscribe(move |frame| {
            receiving.borrow_mut().feed(frame);
            if let Some(vm) = this.upgrade() {
                vm.learn_detail.set(detail(&receiving.borrow()));
            }
        });
        match self.cancellable(self.learn_gestures(&rule, &session)).await {
            None => self.set_status("Apprentissage annulé.", false),
            Some(Ok(learned)) => self.set_status(learned, false),
            Some(Err(problem)) => self.set_status(problem, true),
        }
        session.borrow_mut().finish();
    }

    async fn learn_gestures(&self, rule: &ConsoleRuleViewModel, session: &RefCell<LearnSession>) -> Result<String, String> {
        delay(BASELINE_DURATION).await;
        self.learn_step.set(2);
        self.learn_instruction
            .set(format!("2. Faites le geste maintenant : {}.", gesture_hint(rule, true)));
        let on = self.wait_for_candidates(session).await;
        let label = rule.label.get();
        let Some(first) = on.first().map(ConsoleSignature::hex) else {
            return Err(format!(
                "Aucune trame nouvelle pendant le geste ({} trame(s) reçue(s), toutes déjà connues). Vérifiez que la console est bien reliée à ce poste, \
                 attendez une minute sans la toucher et recommencez.",
                session.borrow().last_step_frames()
            ));
        };
        let extra = if on.len() > 1 {
            format!(
                " ({} trames nouvelles : la première est retenue, changez-la dans la liste si besoin)",
                on.len()
            )
        } else {
            String::new()
        };
        rule.set_learned_on(on);
        if !rule.show_release_test() {
            rule.set_learned_off(Vec::new());
            return Ok(format!(
                "Déclencheur appris pour « {label} » : {first}{extra}. Enregistrez pour le conserver."
            ));
        }
        self.learn_step.set(3);
        self.learn_instruction
            .set(format!("3. Revenez au repos : {}.", gesture_hint(rule, false)));
        let off = self.wait_for_candidates(session).await;
        let rest = off.first().map(ConsoleSignature::hex);
        rule.set_learned_off(off);
        Ok(match rest {
            Some(rest) => {
                format!("Déclencheur appris pour « {label} » : activation {first}, repos {rest}{extra}. Enregistrez pour le conserver.")
            }
            None => format!(
                "Activation apprise pour « {label} » ({first}){extra} ; rien de nouveau au retour au repos : la règle n'agira qu'à l'activation."
            ),
        })
    }

    async fn wait_for_candidates(&self, session: &RefCell<LearnSession>) -> Vec<ConsoleSignature> {
        session.borrow_mut().begin_gesture();
        let start = Dispatcher::now();
        let mut first_seen = None;
        loop {
            delay(POLL_INTERVAL).await;
            let now = Dispatcher::now();
            let mut session = session.borrow_mut();
            if !session.candidates().is_empty() {
                first_seen.get_or_insert(now);
            }
            if first_seen.is_some_and(|first| now - first >= SETTLE_DURATION) || now - start >= GESTURE_TIMEOUT {
                return session.next_step();
            }
            self.learn_detail
                .set(format!("{} · {} s", detail(&session), seconds_left(now - start)));
        }
    }
}
