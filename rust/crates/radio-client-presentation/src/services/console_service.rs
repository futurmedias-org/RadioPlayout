use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    fmt,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use chrono::TimeDelta;
use radio_automation::{
    Clock, SystemClock,
    remote::{
        ConsoleActionKind, ConsoleEdge, ConsoleFrame, ConsoleFraming, ConsoleLink, ConsoleLinkState, ConsoleLinkStatus, ConsoleMapping,
        ConsoleMatcher, ConsoleMessage, ConsoleMeters, ConsoleReleaseAction, ConsoleRule, ConsoleRuleMode, DhdRm2200dOptions,
        console_labels,
    },
};
use radio_contracts::{DateTime, text::eq_ignore_case};
use radio_ui::{
    bindable,
    model::{Command, Observable, ToValue, Trigger},
    value::Value,
};

use crate::{
    abstractions::{Answer, Inbox, LocalEvent, Worker, start},
    local_time::to_local,
    numbers,
    services::Refusal,
    view_models::{DeckViewModel, MainViewModel, PlayoutMode, time_text},
};

/// Ce que la console de studio peut declencher sur le poste. Chaque methode rend `None`, ou la phrase de refus.
pub trait ConsoleActions {
    fn play_deck(&self, deck: &str) -> Option<String>;
    fn stop_deck(&self, deck: &str) -> Option<String>;
    fn fade_deck(&self, deck: &str) -> Option<String>;
    /// `None` : bascule ; vrai : allumer si eteint ; faux : eteindre si allume.
    fn pfl_deck(&self, deck: &str, on: Option<bool>) -> Option<String>;
    /// Un appui sur la case : joue, ou arrete si elle joue.
    fn click_cart(&self, one_based: i32) -> Option<String>;
    fn start_cart(&self, one_based: i32) -> Option<String>;
    fn stop_cart(&self, one_based: i32) -> Option<String>;
    fn play_next(&self) -> Option<String>;
    fn fade(&self) -> Option<String>;
    fn stop(&self) -> Option<String>;
    fn set_mode(&self, mode: PlayoutMode) -> Option<String>;
    /// Declencheur REST envoye au serveur relie.
    fn server_trigger(&self, key: &str) -> Refusal;

    /// L'antenne est en AUTO : les actions de transport de la console sont ignorees et journalisees.
    fn is_transport_locked(&self) -> bool {
        false
    }
}

/// Une trame decodee pour le moniteur en clair ; sans message, elle est vide.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsoleEvent {
    pub frame: ConsoleFrame,
    pub message: Option<ConsoleMessage>,
}

impl ConsoleEvent {
    pub fn description(&self) -> String {
        self.message
            .as_ref()
            .map_or_else(|| "(trame vide)".to_owned(), ConsoleMessage::describe)
    }

    fn time(&self) -> impl fmt::Display {
        to_local(self.frame.utc).format("%H:%M:%S%.3f")
    }

    /// « 16:34:16.770 Fader 2 : à l'antenne (ON, ouvert) ».
    pub fn text(&self) -> String {
        format!("{} {}", self.time(), self.description())
    }

    /// Avec les octets : le texte copie pour le decodage.
    pub fn detailed_text(&self) -> String {
        format!("{} {} — {}", self.time(), self.frame.hex(), self.description())
    }
}

const RECENT_CAPACITY: usize = 500;

/// Dernieres trames recues, partagees avec le fil du pilote.
#[derive(Default)]
struct Received {
    frames: VecDeque<ConsoleFrame>,
    events: VecDeque<ConsoleEvent>,
    fader_values: HashMap<i32, u16>,
    meter_frames: i64,
    repeated_fader_values: i64,
    last_meters: Option<ConsoleMeters>,
    last_meters_raised: Option<DateTime>,
}

struct Decoder {
    received: Mutex<Received>,
    matcher: ConsoleMatcher,
    clock: Arc<dyn Clock>,
}

/// Une trame decodee sur le fil du pilote, prete pour celui de l'interface.
struct Decoded {
    frame: ConsoleFrame,
    event: Option<ConsoleEvent>,
    meters: Option<ConsoleMeters>,
    edges: Vec<ConsoleEdge>,
}

enum Message {
    Status(ConsoleLinkStatus),
    Frame(Box<Decoded>),
}

impl Decoder {
    fn received(&self) -> MutexGuard<'_, Received> {
        self.received.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn decode(&self, frame: &ConsoleFrame) -> Decoded {
        let message = ConsoleMessage::parse(&frame.bytes);
        let (mut event, mut meters) = (None, None);
        {
            let mut received = self.received();
            remember(&mut received.frames, frame.clone(), RECENT_CAPACITY);
            match message {
                Some(ConsoleMessage::Meters(values)) => {
                    received.meter_frames += 1;
                    received.last_meters = Some(values);
                    let now = self.clock.utc_now();
                    let is_due = received
                        .last_meters_raised
                        .is_none_or(|last| now - last >= ConsoleService::METERS_THROTTLE || now < last);
                    if is_due {
                        received.last_meters_raised = Some(now);
                        meters = Some(values);
                    }
                }
                Some(ConsoleMessage::FaderValue(ref value)) if received.fader_values.get(&value.fader) == Some(&value.value) => {
                    received.repeated_fader_values += 1;
                }
                message => {
                    if let Some(ConsoleMessage::FaderValue(value)) = &message {
                        received.fader_values.insert(value.fader, value.value);
                    }
                    let decoded = ConsoleEvent {
                        frame: frame.clone(),
                        message,
                    };
                    remember(&mut received.events, decoded.clone(), ConsoleService::EVENT_CAPACITY);
                    event = Some(decoded);
                }
            }
        }
        Decoded {
            edges: self.matcher.feed_frame(frame),
            frame: frame.clone(),
            event,
            meters,
        }
    }
}

fn remember<T>(ring: &mut VecDeque<T>, item: T, capacity: usize) {
    ring.push_back(item);
    while ring.len() > capacity {
        ring.pop_front();
    }
}

/// Une liaison ouverte et ses abonnements.
struct Opened {
    link: Arc<dyn ConsoleLink>,
    status: radio_automation::Subscription,
    frames: radio_automation::Subscription,
}

pub type ConsoleLinkFactory = Rc<dyn Fn(DhdRm2200dOptions) -> Arc<dyn ConsoleLink>>;

/// Console de studio du poste : tient la liaison, decode les messages, reconnait les declencheurs et execute les regles sur les commandes de l'antenne. Les regles
/// n'agissent que quand une antenne est ouverte sur ce poste ; chaque execution est ecrite au journal.
///
/// Garde les 500 dernieres trames (bruit de fond d'un apprentissage) et, a part, les 300 derniers evenements hors mesureurs.
pub struct ConsoleService {
    mapping: RefCell<ConsoleMapping>,
    mapping_changed: Trigger,
    link_factory: ConsoleLinkFactory,
    log: Rc<dyn Fn(&str)>,
    clock: Arc<dyn Clock>,
    decoder: Arc<Decoder>,
    opened: RefCell<Option<Opened>>,
    /// Ouvre et ferme les liaisons dans l'ordre : fermer attend les fils du pilote.
    worker: Worker,
    actions: RefCell<Option<Rc<dyn ConsoleActions>>>,
    is_station_open: RefCell<Rc<dyn Fn() -> bool>>,
    disposed: Cell<bool>,
    inbox: Inbox<Message>,
    status: Observable<Option<ConsoleLinkStatus>>,
    pub is_link_up: Observable<bool>,
    /// Puce d'etat : « CONSOLE OK », « CONSOLE : CONNEXION… », « CONSOLE PERDUE ».
    pub status_label: Observable<String>,
    pub tooltip: Observable<String>,
    /// Dernier evenement de console, execute, refuse ou ignore, en clair.
    pub last_event_text: Observable<String>,
    pub last_event_utc: Observable<Option<DateTime>>,
    /// Chaque trame (apprentissage).
    pub frame_received: LocalEvent<ConsoleFrame>,
    /// Chaque evenement decode hors mesureurs, une valeur de fader au changement seulement.
    pub event_received: LocalEvent<ConsoleEvent>,
    /// Derniers mesureurs, au plus quatre fois par seconde.
    pub meters_changed: LocalEvent<ConsoleMeters>,
    /// Chaque regle executee, en une phrase.
    pub rule_executed: LocalEvent<String>,
}

bindable!(ConsoleService { is_link_up, status_label, tooltip, last_event_text, fn is_configured, fn is_connected });

impl fmt::Debug for ConsoleService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConsoleService({})", self.status_label.get())
    }
}

impl ConsoleService {
    pub const EVENT_CAPACITY: usize = 300;
    pub const METERS_THROTTLE: TimeDelta = TimeDelta::milliseconds(250);

    pub fn new(mapping: ConsoleMapping, link_factory: ConsoleLinkFactory, log: Rc<dyn Fn(&str)>) -> Rc<Self> {
        Self::with_clock(mapping, link_factory, log, Arc::new(SystemClock))
    }

    pub fn with_clock(mapping: ConsoleMapping, link_factory: ConsoleLinkFactory, log: Rc<dyn Fn(&str)>, clock: Arc<dyn Clock>) -> Rc<Self> {
        let service = Rc::new_cyclic(|this: &Weak<Self>| {
            let receiver = this.clone();
            Self {
                decoder: Arc::new(Decoder {
                    received: Mutex::default(),
                    matcher: ConsoleMatcher::new(mapping.triggers(), mapping.framing),
                    clock: clock.clone(),
                }),
                mapping: RefCell::new(mapping),
                mapping_changed: Trigger::default(),
                link_factory,
                log,
                clock,
                opened: RefCell::default(),
                worker: Worker::new("console"),
                actions: RefCell::default(),
                is_station_open: RefCell::new(Rc::new(|| true)),
                disposed: Cell::default(),
                inbox: Inbox::new(move |message| {
                    if let Some(service) = receiver.upgrade().filter(|service| !service.disposed.get()) {
                        service.receive(message);
                    }
                }),
                status: Observable::default(),
                is_link_up: Observable::default(),
                status_label: Observable::default(),
                tooltip: Observable::default(),
                last_event_text: Observable::default(),
                last_event_utc: Observable::default(),
                frame_received: LocalEvent::new(),
                event_received: LocalEvent::new(),
                meters_changed: LocalEvent::new(),
                rule_executed: LocalEvent::new(),
            }
        });
        service.refresh_labels();
        service
    }

    /// Configuration en vigueur : celle du fichier, ou la derniere appliquee.
    pub fn mapping(&self) -> ConsoleMapping {
        self.mapping_changed.track();
        self.mapping.borrow().clone()
    }

    pub fn link(&self) -> Option<Arc<dyn ConsoleLink>> {
        self.opened.borrow().as_ref().map(|opened| opened.link.clone())
    }

    /// Commandes de l'antenne ; `None` tant qu'aucune n'est ouverte : rien ne s'execute alors.
    pub fn set_actions(&self, actions: Option<Rc<dyn ConsoleActions>>) {
        self.actions.replace(actions);
    }

    pub fn actions(&self) -> Option<Rc<dyn ConsoleActions>> {
        self.actions.borrow().clone()
    }

    /// Garde supplementaire : l'antenne est-elle bien ouverte ?
    pub fn set_is_station_open(&self, is_open: Rc<dyn Fn() -> bool>) {
        self.is_station_open.replace(is_open);
    }

    pub fn status(&self) -> Option<ConsoleLinkStatus> {
        self.status.get()
    }

    pub fn is_configured(&self) -> bool {
        self.mapping_changed.track();
        self.mapping.borrow().is_configured()
    }

    pub fn is_connected(&self) -> bool {
        self.is_link_up.get()
    }

    /// Trames de la derniere minute, 500 au plus.
    pub fn recent_frames(&self) -> Vec<ConsoleFrame> {
        let cutoff = self.clock.utc_now() + TimeDelta::seconds(-60);
        self.decoder
            .received()
            .frames
            .iter()
            .filter(|frame| frame.utc >= cutoff)
            .cloned()
            .collect()
    }

    /// Du plus ancien au plus recent.
    pub fn recent_events(&self) -> Vec<ConsoleEvent> {
        self.decoder.received().events.iter().cloned().collect()
    }

    /// Trames de mesureurs recues depuis la connexion, omises du moniteur et du texte copie.
    pub fn meter_frames_received(&self) -> i64 {
        self.decoder.received().meter_frames
    }

    /// Valeurs de fader repetees sans changement depuis la connexion, omises aussi.
    pub fn repeated_fader_values(&self) -> i64 {
        self.decoder.received().repeated_fader_values
    }

    pub fn last_meters(&self) -> Option<ConsoleMeters> {
        self.decoder.received().last_meters
    }

    // ---- liaison

    /// Ouvre la liaison si une console est configuree.
    pub fn start(&self) {
        let mapping = self.mapping.borrow().clone();
        if mapping.is_configured() {
            self.connect(&mapping.host, mapping.port, mapping.framing, Some(mapping.capture_enabled));
        } else {
            self.refresh_labels();
        }
    }

    /// Connexion immediate avec les valeurs saisies, sans attendre l'enregistrement.
    pub fn connect(&self, host: &str, port: i32, framing: ConsoleFraming, capture: Option<bool>) {
        self.disconnect();
        let link = (self.link_factory)(DhdRm2200dOptions {
            host: host.trim().to_owned(),
            port,
            framing,
            capture_enabled: capture.unwrap_or_else(|| self.mapping.borrow().capture_enabled),
            ..Default::default()
        });
        *self.decoder.received() = Received::default();
        self.decoder.matcher.reset();
        let send = self.inbox.sender();
        let status = link.status_changed().subscribe(move |status| send(Message::Status(status.clone())));
        let (send, decoder) = (self.inbox.sender(), self.decoder.clone());
        let frames = link
            .frame_received()
            .subscribe(move |frame| send(Message::Frame(Box::new(decoder.decode(frame)))));
        let starting = link.clone();
        drop(self.worker.run(move || starting.start()));
        let current = link.status();
        self.opened.replace(Some(Opened { link, status, frames }));
        self.show_status(current);
    }

    pub fn disconnect(&self) {
        let Some(Opened { link, status, frames }) = self.opened.take() else {
            return;
        };
        link.status_changed().unsubscribe(status);
        link.frame_received().unsubscribe(frames);
        drop(self.worker.run(move || link.stop()));
        self.status.set(None);
        self.is_link_up.set(false);
        self.refresh_labels();
    }

    /// Nouvelle configuration : les regles sont rechargees ; la liaison n'est rouverte que si l'adresse, le port, le pilote ou le decoupage ont change ; la
    /// capture suit la case a cocher.
    pub fn apply(&self, mapping: ConsoleMapping) {
        let is_same_link = mapping.same_link_as(&self.mapping.borrow());
        self.decoder.matcher.set_triggers(mapping.triggers());
        self.mapping.replace(mapping.clone());
        self.mapping_changed.raise();
        if !mapping.is_configured() {
            self.disconnect();
            self.refresh_labels();
            return;
        }
        match self.link().filter(|_| is_same_link) {
            Some(link) => {
                drop(self.worker.run(move || link.set_capture_enabled(mapping.capture_enabled)));
                self.refresh_labels();
            }
            None => self.connect(&mapping.host, mapping.port, mapping.framing, Some(mapping.capture_enabled)),
        }
    }

    /// Bascule la capture de la liaison ouverte, sans attendre son fil ; l'enregistrement des réglages la conserve.
    pub fn set_capture_enabled(&self, enabled: bool) {
        if let Some(link) = self.link() {
            drop(self.worker.run(move || link.set_capture_enabled(enabled)));
        }
    }

    /// Fichier que la capture est en train d'ecrire, demande apres les ordres deja donnes a la liaison.
    pub fn capture_file(&self) -> Answer<Option<PathBuf>> {
        let Some(link) = self.link() else {
            return Box::pin(std::future::ready(None));
        };
        let file = self.worker.run(move || link.capture_file());
        Box::pin(async move { file.await.flatten() })
    }

    fn receive(&self, message: Message) {
        match message {
            Message::Status(status) => {
                if self.opened.borrow().is_some() {
                    self.show_status(status);
                }
            }
            Message::Frame(decoded) => {
                let Decoded {
                    frame,
                    event,
                    meters,
                    edges,
                } = *decoded;
                self.frame_received.raise(&frame);
                if let Some(event) = event {
                    self.event_received.raise(&event);
                }
                if let Some(meters) = meters {
                    self.meters_changed.raise(&meters);
                }
                for edge in edges {
                    let rule = self.mapping.borrow().rules.iter().find(|rule| rule.id == edge.key).cloned();
                    if let Some(rule) = rule {
                        self.execute(&rule, edge.is_on, false);
                    }
                }
            }
        }
    }

    fn show_status(&self, status: ConsoleLinkStatus) {
        self.is_link_up.set(status.is_connected());
        self.status.set(Some(status));
        self.refresh_labels();
    }

    fn refresh_labels(&self) {
        if !self.mapping.borrow().is_configured() {
            self.status_label.set("");
            self.tooltip.set("Aucune console configurée (Paramètres › Console)");
            return;
        }
        let status = self.status.get();
        self.status_label.set(match status.as_ref().map(|status| status.state) {
            Some(ConsoleLinkState::Connected) => "CONSOLE OK",
            Some(ConsoleLinkState::Connecting) => "CONSOLE : CONNEXION…",
            _ => "CONSOLE PERDUE",
        });
        let mut tooltip = self.describe(status.as_ref());
        let last = self.last_event_text.get();
        if !last.is_empty() {
            tooltip += &format!("\nDernier événement : {last}");
        }
        self.tooltip.set(tooltip);
    }

    /// Phrase d'etat pour Paramètres et l'infobulle de la puce.
    pub fn describe(&self, status: Option<&ConsoleLinkStatus>) -> String {
        let Some(status) = status else {
            let text = if self.is_configured() {
                "Non connectée."
            } else {
                "Aucune console configurée."
            };
            return text.to_owned();
        };
        let place = format!(
            "{} {}:{}",
            console_labels::driver(self.mapping.borrow().driver),
            status.host,
            status.port
        );
        let time = |utc: DateTime| time_text::time_of_day(to_local(utc));
        let error = status.last_error.as_ref().map(|error| format!(" · {error}")).unwrap_or_default();
        match status.state {
            ConsoleLinkState::Connected => {
                let since = status
                    .connected_since_utc
                    .map(|at| format!(" depuis {}", time(at)))
                    .unwrap_or_default();
                let last = status.last_frame_utc.map_or_else(
                    || " · aucune trame reçue".to_owned(),
                    |at| format!(" · dernière trame {}", time(at)),
                );
                let resyncs = if status.resyncs > 0 {
                    format!(" · {} recalage(s)", status.resyncs)
                } else {
                    String::new()
                };
                format!(
                    "Connectée{since} · {place} · {} trame(s), {}{last}{resyncs}",
                    status.frames_received,
                    kilo(status.bytes_received)
                )
            }
            ConsoleLinkState::Connecting => format!("Connexion à {place}… (essai {}){error}", status.attempts),
            _ => {
                let now = self.clock.utc_now();
                let retry = status.next_attempt_utc.filter(|at| *at > now).map(|at| {
                    let seconds = ((at - now).num_milliseconds() as f64 / 1000.0).ceil().max(1.0);
                    format!(" · nouvel essai dans {seconds} s")
                });
                format!("Déconnectée · {place}{error}{}", retry.unwrap_or_default())
            }
        }
    }

    // ---- execution

    /// Bouton « Tester » : la regle s'execute comme si la console avait envoye le front, avec les memes gardes.
    pub fn simulate(&self, rule: &ConsoleRule, is_on: bool) -> String {
        self.execute(rule, is_on, true)
    }

    /// Execute une regle pour un front ; rend la phrase ecrite dans le journal.
    pub fn execute(&self, rule: &ConsoleRule, is_on: bool, simulated: bool) -> String {
        let what = console_labels::describe(rule);
        let edge = if is_on { "activé" } else { "relâché" };
        let head = if simulated { "Console (test) : " } else { "Console : " };
        let label = &rule.label;
        let prefix = format!("{head}« {label} » {edge} → {what}");
        let is_open = self.is_station_open.borrow().clone();
        let (line, outcome) = match self.actions().filter(|_| is_open()) {
            None => {
                let outcome = " : ignoré, aucune antenne ouverte sur ce poste".to_owned();
                (prefix + &outcome, outcome)
            }
            Some(_) if !rule.is_enabled && !simulated => {
                let outcome = " : règle désactivée".to_owned();
                (prefix + &outcome, outcome)
            }
            // Un fader ouvert ou ferme par megarde n'interrompt pas l'automation.
            Some(actions) if actions.is_transport_locked() && ConsoleRule::is_transport(rule.action) => (
                format!("{head}« {label} » ignoré en AUTO — {edge} → {what}"),
                " : ignoré en AUTO (sécurité)".to_owned(),
            ),
            Some(actions) => {
                let outcome = perform(rule, is_on, &*actions)
                    .map(|refusal| format!(" : {refusal}"))
                    .unwrap_or_default();
                (prefix + &outcome, outcome)
            }
        };
        (self.log)(&line);
        let now = self.clock.utc_now();
        self.last_event_text
            .set(format!("{} {label} {edge}{outcome}", time_text::time_of_day(to_local(now))));
        self.last_event_utc.set(Some(now));
        self.refresh_labels();
        self.rule_executed.raise(&line);
        line
    }

    pub fn dispose(&self) {
        self.disposed.set(true);
        self.disconnect();
    }
}

impl Drop for ConsoleService {
    fn drop(&mut self) {
        if let Some(Opened { link, status, frames }) = self.opened.take() {
            link.status_changed().unsubscribe(status);
            link.frame_received().unsubscribe(frames);
            drop(self.worker.run(move || link.stop()));
        }
    }
}

fn kilo(bytes: i64) -> String {
    let value = bytes as f64;
    match bytes {
        ..=1023 => format!("{bytes} o"),
        1024..=1_048_575 => format!("{} ko", numbers::french(value / 1024.0, 1)),
        _ => format!("{} Mo", numbers::french(value / 1_048_576.0, 1)),
    }
}

/// `None` si la commande est passee ; sinon la phrase de refus. Le front relache n'agit qu'en mode Suivi.
fn perform(rule: &ConsoleRule, is_on: bool, actions: &dyn ConsoleActions) -> Option<String> {
    use ConsoleActionKind as Kind;

    let follows = rule.mode == ConsoleRuleMode::Tally && ConsoleRule::uses_mode(rule.action);
    if !is_on && !follows {
        return Some("le relâchement n'agit pas en mode impulsion".to_owned());
    }
    match rule.action {
        Kind::DeckAPlay | Kind::DeckBPlay => {
            let deck = if rule.action == Kind::DeckAPlay { "A" } else { "B" };
            match (is_on, rule.release) {
                (true, _) => actions.play_deck(deck),
                (false, ConsoleReleaseAction::Fade) => actions.fade_deck(deck),
                (false, _) => actions.stop_deck(deck),
            }
        }
        Kind::DeckAPfl | Kind::DeckBPfl => {
            let deck = if rule.action == Kind::DeckAPfl { "A" } else { "B" };
            actions.pfl_deck(deck, follows.then_some(is_on))
        }
        Kind::Cartwall if !follows => actions.click_cart(rule.cart_index),
        Kind::Cartwall if is_on => actions.start_cart(rule.cart_index),
        Kind::Cartwall => actions.stop_cart(rule.cart_index),
        Kind::PlayNext => actions.play_next(),
        Kind::Fade => actions.fade(),
        Kind::Stop => actions.stop(),
        Kind::ModeAuto => actions.set_mode(PlayoutMode::Auto),
        Kind::ModeAssist => actions.set_mode(PlayoutMode::Assist),
        Kind::ModeLive => actions.set_mode(PlayoutMode::Live),
        Kind::ServerTrigger => {
            let key = rule.server_key.as_deref().unwrap_or_default().trim();
            if key.is_empty() {
                return Some("clé du déclencheur serveur vide".to_owned());
            }
            let answer = actions.server_trigger(&if is_on { key.to_owned() } else { format!("{key}:off") });
            // Le serveur repond plus tard : le refus eventuel est journalise a l'arrivee.
            start(async move {
                answer.await;
            });
            None
        }
        Kind::Unknown(_) => Some("action inconnue".to_owned()),
    }
}

/// Envoi d'un declencheur au serveur ; rend le refus, ou l'erreur.
pub type ServerTrigger = Rc<dyn Fn(String) -> Answer<Result<Option<String>, String>>>;

/// Les actions de console sur l'antenne : les memes commandes que les boutons, avec leurs droits et leurs verrous.
pub struct MainViewModelConsoleActions {
    main: Weak<MainViewModel>,
    server_trigger: Option<ServerTrigger>,
    log: Rc<dyn Fn(&str)>,
}

impl fmt::Debug for MainViewModelConsoleActions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MainViewModelConsoleActions")
    }
}

const LOCKED_IN_AUTO: &str = "ignoré en AUTO (sécurité)";
const NO_AIR: &str = "ce poste ne tient pas l'antenne";

impl MainViewModelConsoleActions {
    pub fn new(main: &Rc<MainViewModel>, server_trigger: Option<ServerTrigger>, log: Rc<dyn Fn(&str)>) -> Rc<Self> {
        Rc::new(Self {
            main: Rc::downgrade(main),
            server_trigger,
            log,
        })
    }

    fn main(&self) -> Result<Rc<MainViewModel>, String> {
        self.main.upgrade().ok_or_else(|| NO_AIR.to_owned())
    }

    fn deck(&self, name: &str) -> Result<(Rc<MainViewModel>, Rc<DeckViewModel>), String> {
        let main = self.main()?;
        let deck = main.decks.iter().find(|deck| eq_ignore_case(&deck.name, name)).cloned();
        deck.map(|deck| (main, deck)).ok_or_else(|| format!("deck {name} introuvable"))
    }

    /// Le deck, si ce poste peut agir sur l'antenne.
    fn air_deck(&self, name: &str) -> Result<Rc<DeckViewModel>, String> {
        let (main, deck) = self.deck(name)?;
        if !main.has_control.get() {
            return Err(NO_AIR.to_owned());
        }
        if main.is_transport_locked() {
            return Err(LOCKED_IN_AUTO.to_owned());
        }
        Ok(deck)
    }

    fn leave(&self, name: &str, command: fn(&DeckViewModel) -> &Command) -> Result<(), String> {
        let deck = self.air_deck(name)?;
        run(command(&deck), || format!("deck {name} n'est pas à l'antenne"))
    }

    fn holding(&self) -> Result<Rc<MainViewModel>, String> {
        self.main()
            .and_then(|main| if main.has_control.get() { Ok(main) } else { Err(NO_AIR.to_owned()) })
    }

    fn transport(&self, command: fn(&MainViewModel) -> &Command, label: &str) -> Option<String> {
        let transport = || {
            let main = self.main()?;
            if main.has_control.get() && main.is_transport_locked() {
                return Err(format!("{label} {LOCKED_IN_AUTO}"));
            }
            run(command(&main), || format!("{label} indisponible : {NO_AIR}"))
        };
        transport().err()
    }
}

fn run(command: &Command, refusal: impl FnOnce() -> String) -> Result<(), String> {
    if !command.can_execute(&Value::Null) {
        return Err(refusal());
    }
    command.execute(&Value::Null);
    Ok(())
}

impl ConsoleActions for MainViewModelConsoleActions {
    fn is_transport_locked(&self) -> bool {
        self.main.upgrade().is_some_and(|main| main.is_transport_locked())
    }

    fn play_deck(&self, name: &str) -> Option<String> {
        let play = || {
            let deck = self.air_deck(name)?;
            if !deck.has_item() {
                return Err(format!("deck {name} vide"));
            }
            run(&deck.play_command, || {
                if deck.is_on_air() {
                    format!("deck {name} déjà à l'antenne")
                } else if deck.is_blocked.get() {
                    format!("deck {name} bloqué : {}", deck.blocked_text())
                } else {
                    format!("deck {name} pas prêt")
                }
            })
        };
        play().err()
    }

    fn stop_deck(&self, name: &str) -> Option<String> {
        self.leave(name, |deck| &deck.stop_command).err()
    }

    fn fade_deck(&self, name: &str) -> Option<String> {
        self.leave(name, |deck| &deck.fade_command).err()
    }

    fn pfl_deck(&self, name: &str, on: Option<bool>) -> Option<String> {
        let (_, deck) = match self.deck(name) {
            Ok(found) => found,
            Err(refusal) => return Some(refusal),
        };
        if on == Some(deck.is_pfl_playing.get()) {
            return None;
        }
        run(&deck.pfl_command, || {
            if deck.has_item() {
                "pré-écoute indisponible".to_owned()
            } else {
                format!("deck {name} vide")
            }
        })
        .err()
    }

    fn click_cart(&self, one_based: i32) -> Option<String> {
        self.holding()
            .map(|main| main.cartwall.trigger_command.execute(&one_based.to_string().to_value()))
            .err()
    }

    fn start_cart(&self, one_based: i32) -> Option<String> {
        self.holding().map_or_else(Some, |main| main.cartwall.start_cart(one_based))
    }

    fn stop_cart(&self, one_based: i32) -> Option<String> {
        self.holding().map_or_else(Some, |main| main.cartwall.stop_cart(one_based))
    }

    fn play_next(&self) -> Option<String> {
        self.transport(|main| &main.play_next_command, "PLAY NEXT")
    }

    fn fade(&self) -> Option<String> {
        self.transport(|main| &main.fade_current_command, "FADE")
    }

    fn stop(&self) -> Option<String> {
        self.transport(|main| &main.stop_all_command, "STOP")
    }

    fn set_mode(&self, mode: PlayoutMode) -> Option<String> {
        let passed = self
            .main
            .upgrade()
            .is_some_and(|main| main.set_mode_command.execute(&mode.to_value()));
        (!passed).then(|| NO_AIR.to_owned())
    }

    fn server_trigger(&self, key: &str) -> Refusal {
        let Some(trigger) = self.server_trigger.clone() else {
            return Box::pin(async { Some("pas de serveur relié".to_owned()) });
        };
        let (key, log) = (key.to_owned(), self.log.clone());
        Box::pin(async move {
            match trigger(key.clone()).await {
                Ok(refusal) => {
                    if let Some(refusal) = &refusal {
                        log(&format!("Console : déclencheur serveur « {key} » refusé : {refusal}"));
                    }
                    refusal
                }
                Err(error) => {
                    log(&format!("Console : déclencheur serveur « {key} » : {error}"));
                    Some(error)
                }
            }
        })
    }
}
