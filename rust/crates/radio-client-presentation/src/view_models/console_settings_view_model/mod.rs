//! Paramètres › Console de studio : liaison, moniteur en clair, regles.

mod learning;
mod options;
mod rule;

use std::{
    cell::RefCell,
    fmt,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
};

use futures_util::future::AbortHandle;
pub use options::{
    ConsoleActionOption, ConsoleDiscoveryRow, ConsoleDriverOption, ConsoleFramingOption, ConsoleModeOption, ConsoleReleaseOption,
    ConsoleTriggerOption,
};
use radio_automation::{
    Clock,
    remote::{
        ConsoleActionKind, ConsoleDriver, ConsoleMapping, ConsoleMessage, ConsoleMeters, ConsoleReleaseAction, ConsoleRule,
        ConsoleRuleMode, ConsoleTriggerKind, DhdBeacon, channel_inference, console_hex,
    },
};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Watch, watch},
};
pub use rule::ConsoleRuleViewModel;

use crate::{
    abstractions::{ClipboardService, blocking, start},
    services::{ConfirmRequest, ConsoleEvent, ConsoleService, DialogService, local_now, settings_file::written},
};

/// Lignes du moniteur en clair.
const MONITOR_LINES: usize = 12;
const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };
const FILES: &str = "Console (*.json)|*.json";

type Rule = Rc<ConsoleRuleViewModel>;

/// Ce dont la section Console a besoin.
#[derive(Clone)]
pub struct ConsoleSettingsOptions {
    /// `None` : ce poste n'a pas de liaison de console, seules les regles s'editent.
    pub service: Option<Rc<ConsoleService>>,
    pub dialogs: Rc<dyn DialogService>,
    pub clipboard: Option<Rc<dyn ClipboardService>>,
    /// Faux pour un animateur : les regles se lisent et se testent, ne se modifient pas.
    pub can_edit: bool,
    pub clock: Arc<dyn Clock>,
}

/// Section Console de Paramètres (ADR-0038) : connexion immediate, recherche des adresses sur le reseau, capture des trames, moniteur en clair, regles a
/// declencheur type ou appris par l'exemple, test d'une regle, import et export. Travaille sur un brouillon, qu'Enregistrer ecrit et applique.
pub struct ConsoleSettingsViewModel {
    /// La configuration enregistree.
    current: RefCell<ConsoleMapping>,
    service: Option<Rc<ConsoleService>>,
    dialogs: Rc<dyn DialogService>,
    clipboard: Option<Rc<dyn ClipboardService>>,
    clock: Arc<dyn Clock>,
    can_edit: bool,

    pub selected_driver: Observable<Rc<ConsoleDriverOption>>,
    pub host: Observable<String>,
    pub port_text: Observable<String>,
    pub selected_framing: Observable<Rc<ConsoleFramingOption>>,
    pub capture_enabled: Observable<bool>,
    capture_file: Observable<Option<PathBuf>>,
    watching: RefCell<Option<Watch>>,
    /// Reglages et diagnostic de la liaison deplies : replies par defaut une fois la console configuree (regle T8 : les regles d'abord).
    pub show_link_details: Observable<bool>,
    pub discovered: ObservableList<Rc<ConsoleDiscoveryRow>>,
    pub discovery_text: Observable<String>,
    /// Derniers evenements decodes (hors mesureurs), le plus recent en premier.
    pub console_monitor_text: Observable<String>,
    pub console_meters_text: Observable<String>,

    pub rules: ObservableList<Rule>,
    pub selected_rule: Observable<Option<Rule>>,

    /// Un apprentissage ou une ecoute est en cours ; sa poignee l'annule.
    pub is_learning: Observable<bool>,
    learning: RefCell<Option<AbortHandle>>,
    /// 1 = ecoute du bruit, 2 = geste, 3 = retour au repos, 4 = ecoute du fader, 5 = ecoute de la touche.
    pub learn_step: Observable<i32>,
    pub learn_title: Observable<String>,
    pub learn_instruction: Observable<String>,
    pub learn_detail: Observable<String>,

    pub status: Observable<String>,
    pub has_error: Observable<bool>,

    pub connect_command: Command,
    pub disconnect_command: Command,
    pub discover_command: Command,
    pub use_discovered_command: Command,
    pub copy_recent_frames_command: Command,
    pub add_rule_command: Command,
    pub remove_rule_command: Command,
    pub duplicate_for_faders_command: Command,
    pub test_command: Command,
    pub test_release_command: Command,
    pub learn_command: Command,
    pub listen_fader_command: Command,
    pub listen_key_command: Command,
    pub cancel_learn_command: Command,
    pub import_command: Command,
    pub export_command: Command,
}

bindable!(ConsoleSettingsViewModel {
    fn can_edit, fn read_only_hint, fn has_service, selected_driver, host, port_text, selected_framing, capture_enabled, fn connection_text,
    fn last_frame_text, fn capture_text, fn is_connected, show_link_details, discovered, discovery_text, console_monitor_text, console_meters_text,
    fn has_monitor, fn is_driver_selected, fn capture_directory, rules, selected_rule, fn has_rules, fn has_selection, is_learning, learn_step, learn_title,
    learn_instruction, learn_detail, status, has_error, connect_command, disconnect_command, discover_command, use_discovered_command,
    copy_recent_frames_command, add_rule_command, remove_rule_command, duplicate_for_faders_command, test_command, test_release_command, learn_command,
    listen_fader_command, listen_key_command, cancel_learn_command, import_command, export_command,
});

impl fmt::Debug for ConsoleSettingsViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConsoleSettingsViewModel({:?})", self.status.get())
    }
}

impl ConsoleSettingsViewModel {
    pub fn new(current: ConsoleMapping, options: ConsoleSettingsOptions) -> Rc<Self> {
        let rules: Vec<_> = current.rules.iter().map(ConsoleRuleViewModel::new).collect();
        let is_new = current.driver == ConsoleDriver::None || current.host.trim().is_empty();
        let ConsoleSettingsOptions {
            service,
            dialogs,
            clipboard,
            can_edit,
            clock,
        } = options;
        let vm = Rc::new_cyclic(|this: &Weak<Self>| {
            let for_rule = |run: fn(&Self, &ConsoleRuleViewModel)| {
                Command::with(this, move |vm: &Self, rule: Option<Rule>| {
                    if let Some(rule) = rule {
                        run(vm, &rule);
                    }
                })
            };
            let hear = |for_key| {
                Command::future_with(this, move |vm: Rc<Self>, rule: Option<Rule>| async move {
                    if let Some(rule) = rule {
                        vm.listen(rule, for_key).await;
                    }
                })
                .when(this, Self::can_learn)
            };
            Self {
                service,
                dialogs,
                clipboard,
                clock,
                can_edit,
                selected_driver: Observable::new(ConsoleDriverOption::of(current.driver)),
                host: Observable::new(current.host.clone()),
                port_text: Observable::new(current.port.to_string()),
                selected_framing: Observable::new(ConsoleFramingOption::of(current.framing)),
                capture_enabled: Observable::new(current.capture_enabled),
                capture_file: Observable::default(),
                watching: RefCell::default(),
                show_link_details: Observable::new(is_new),
                discovered: ObservableList::default(),
                discovery_text: Observable::default(),
                console_monitor_text: Observable::default(),
                console_meters_text: Observable::default(),
                selected_rule: Observable::new(rules.first().cloned()),
                rules: rules.into_iter().collect(),
                is_learning: Observable::default(),
                learning: RefCell::default(),
                learn_step: Observable::default(),
                learn_title: Observable::default(),
                learn_instruction: Observable::default(),
                learn_detail: Observable::default(),
                status: Observable::default(),
                has_error: Observable::default(),
                connect_command: Command::new(this, Self::connect).when(this, Self::can_connect),
                disconnect_command: Command::new(this, Self::disconnect).when(this, Self::has_link),
                discover_command: Command::new(this, Self::discover),
                use_discovered_command: Command::with(this, |vm: &Self, row: Option<Rc<ConsoleDiscoveryRow>>| {
                    if let Some(row) = row {
                        vm.use_discovered(&row);
                    }
                }),
                copy_recent_frames_command: Command::future(this, |vm: Rc<Self>| async move { vm.copy_recent_frames().await }),
                add_rule_command: Command::new(this, Self::add_rule).when(this, Self::can_edit),
                remove_rule_command: Command::future(this, |vm: Rc<Self>| async move { vm.remove_rule().await })
                    .when(this, |vm: &Self| vm.can_edit && vm.has_selection()),
                duplicate_for_faders_command: Command::new(this, Self::duplicate_for_faders).when(this, Self::can_duplicate_for_faders),
                test_command: for_rule(|vm, rule| vm.simulate(rule, true)),
                test_release_command: for_rule(|vm, rule| vm.simulate(rule, false)),
                learn_command: Command::future_with(this, |vm: Rc<Self>, rule: Option<Rule>| async move {
                    if let Some(rule) = rule {
                        vm.learn(rule).await;
                    }
                })
                .when(this, Self::can_learn),
                listen_fader_command: hear(false),
                listen_key_command: hear(true),
                cancel_learn_command: Command::new(this, Self::cancel_learning).when(this, |vm: &Self| vm.is_learning.get()),
                import_command: Command::future(this, |vm: Rc<Self>| async move { vm.import().await }).when(this, Self::can_edit),
                export_command: Command::future(this, |vm: Rc<Self>| async move { vm.export().await }),
                current: RefCell::new(current),
            }
        });
        let this = Rc::downgrade(&vm);
        vm.capture_enabled.changed(&this, |vm, enabled| {
            if let Some(service) = &vm.service {
                service.set_capture_enabled(*enabled);
            }
        });
        if let Some(service) = &vm.service {
            service.event_received.on(&this, |vm, _| vm.refresh_monitor());
            service.meters_changed.on(&this, |vm, meters| {
                vm.console_meters_text.set(meters_text(meters));
            });
            // Le fichier depend de la liaison : redemande a chaque changement d'etat, sans attendre le fil qui y ecrit.
            let (reading, link) = (this.clone(), service.clone());
            let read = move || {
                let is_capturing = reading.upgrade()?.capture_enabled.get();
                is_capturing.then(|| link.status())
            };
            let watching = watch(read, move |_| {
                if let Some(vm) = this.upgrade() {
                    start(vm.refresh_capture_file());
                }
            });
            vm.watching.replace(Some(watching));
        }
        vm.refresh_monitor();
        vm
    }

    pub fn can_edit(&self) -> bool {
        self.can_edit
    }

    pub fn read_only_hint(&self) -> &'static str {
        if self.can_edit {
            ""
        } else {
            "Lecture seule : modifier les règles demande le droit « Modifier les événements » ; vous pouvez les tester."
        }
    }

    pub fn has_service(&self) -> bool {
        self.service.is_some()
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text.into());
        self.has_error.set(is_error);
    }

    // ---- liaison

    /// Une liaison est ouverte, connectee ou non.
    fn has_link(&self) -> bool {
        self.service.as_ref().is_some_and(|service| service.status().is_some())
    }

    pub fn is_connected(&self) -> bool {
        self.service.as_ref().is_some_and(|service| service.is_connected())
    }

    pub fn connection_text(&self) -> String {
        match &self.service {
            Some(service) => service.describe(service.status().as_ref()),
            None => "Connexion et écoute indisponibles dans cette fenêtre (aucune liaison de console).".to_owned(),
        }
    }

    /// « Dernière trame : FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert) ».
    pub fn last_frame_text(&self) -> String {
        let status = self.service.as_ref().and_then(|service| service.status());
        let Some(hex) = status.and_then(|status| status.last_frame_hex) else {
            return String::new();
        };
        let message = console_hex::try_parse(Some(&hex)).and_then(|bytes| ConsoleMessage::parse(&bytes));
        let meaning = message.map_or_else(String::new, |message| format!(" — {}", message.describe()));
        format!("Dernière trame : {hex}{meaning}")
    }

    pub fn is_driver_selected(&self) -> bool {
        self.selected_driver.with(|option| option.driver != ConsoleDriver::None)
    }

    pub fn has_monitor(&self) -> bool {
        !self.console_monitor_text.with(String::is_empty)
    }

    pub fn capture_directory(&self) -> String {
        let link = self.service.as_ref().and_then(|service| service.link());
        let directory = link.map_or_else(ConsoleMapping::default_capture_directory, |link| {
            link.capture_directory().to_owned()
        });
        directory.display().to_string()
    }

    /// Ou va la capture : le fichier du jour quand elle tourne, sinon le dossier. Sans liaison ouverte, la case ne fait rien avant Connecter.
    pub fn capture_text(&self) -> String {
        let has_link = self.has_link();
        if !self.capture_enabled.get() {
            return format!("Capture inactive · dossier : {}", self.capture_directory());
        }
        if !has_link {
            return "Capture demandée : elle démarre à la connexion (Connecter ou Enregistrer).".to_owned();
        }
        match self.capture_file.get() {
            Some(file) => format!("Capture en cours : {} — envoyez ce fichier pour le décodage.", file.display()),
            None => format!(
                "Capture active, en attente de la première trame · dossier : {}",
                self.capture_directory()
            ),
        }
    }

    async fn refresh_capture_file(self: Rc<Self>) {
        if let Some(service) = &self.service {
            self.capture_file.set(service.capture_file().await);
        }
    }

    fn parsed_port(&self) -> Option<i32> {
        let port = self.port_text.with(|text| text.trim().parse().ok());
        port.filter(|port| (1..=65535).contains(port))
    }

    fn can_connect(&self) -> bool {
        self.has_service() && self.is_driver_selected() && !self.host.with(|host| host.trim().is_empty()) && !self.is_learning.get()
    }

    /// Connexion immediate avec les valeurs saisies, sans attendre Enregistrer.
    fn connect(&self) {
        let Some(service) = &self.service else { return };
        let Some(port) = self.parsed_port() else {
            self.set_status("Port illisible : 2200 pour le RM2200D.", true);
            return;
        };
        let (host, framing) = (self.host.get(), self.selected_framing.with(|option| option.framing));
        service.connect(&host, port, framing, Some(self.capture_enabled.get()));
        self.set_status(
            format!("Connexion à {}:{port} demandée ; l'état s'écrit ci-dessus.", host.trim()),
            false,
        );
        self.refresh_monitor();
    }

    fn disconnect(&self) {
        if let Some(service) = &self.service {
            service.disconnect();
        }
        self.set_status(
            "Console déconnectée (la configuration enregistrée reconnectera au prochain lancement).",
            false,
        );
    }

    /// Adresses qui diffusent sur le port UDP 2201 (la console et RM2200D.exe s'y annoncent) ; ecoute passive, au mieux.
    fn discover(&self) {
        let Some(service) = &self.service else { return };
        if service.link().is_none() {
            let port = self.parsed_port().unwrap_or(ConsoleMapping::DEFAULT_PORT);
            let framing = self.selected_framing.with(|option| option.framing);
            service.connect(&self.host.get(), port, framing, Some(self.capture_enabled.get()));
        }
        let Some(link) = service.link() else { return };
        let mut found = link.discovered();
        found.sort_by_key(|seen| std::cmp::Reverse(seen.last_seen_utc));
        let now = self.clock.utc_now();
        self.discovered.replace_all(found.iter().map(|seen| {
            let ago = (now - seen.last_seen_utc).num_seconds().max(0);
            // L'annonce du RM2200D porte l'adresse IP et le masque de la console : ecrits quand ils se lisent.
            let beacon = DhdBeacon::parse_hex(Some(&seen.sample_hex)).map_or_else(String::new, |beacon| {
                format!(" · s'annonce comme {} (masque {})", beacon.address, beacon.mask)
            });
            Rc::new(ConsoleDiscoveryRow {
                address: seen.address.clone(),
                text: format!("{} · vue il y a {ago} s · {} annonce(s){beacon}", seen.address, seen.datagrams),
            })
        }));
        let error = link.status().discovery_error;
        self.discovery_text.set(if found.is_empty() {
            error.unwrap_or_else(|| {
                "Écoute des annonces UDP 2201 en cours : rien de vu pour l'instant. Laissez la console allumée, recliquez dans 30 s ; sinon lisez \
                 l'adresse dans RM2200D.exe."
                    .to_owned()
            })
        } else {
            format!(
                "{} adresse(s) vue(s) sur le réseau : cliquez pour la reprendre comme adresse de la console.{}",
                found.len(),
                error.map(|error| format!(" {error}")).unwrap_or_default()
            )
        });
    }

    fn use_discovered(&self, row: &ConsoleDiscoveryRow) {
        self.host.set(row.address.clone());
        if !self.is_driver_selected() {
            self.selected_driver.set(ConsoleDriverOption::of(ConsoleDriver::DhdRm2200d));
        }
        self.set_status(
            format!("Adresse {} reprise : Connecter, puis Enregistrer pour la conserver.", row.address),
            false,
        );
    }

    // ---- moniteur en clair

    fn refresh_monitor(&self) {
        let Some(service) = &self.service else { return };
        let events = service.recent_events();
        let lines: Vec<_> = events.iter().rev().take(MONITOR_LINES).map(ConsoleEvent::text).collect();
        self.console_monitor_text.set(lines.join(LINE_END));
        if let Some(meters) = service.last_meters() {
            self.console_meters_text.set(meters_text(&meters));
        } else if events.is_empty() {
            self.console_meters_text.set("");
        }
    }

    /// Les derniers evenements decodes hors mesureurs, une ligne par trame, puis le nombre de trames omises : le texte a envoyer pour le decodage.
    pub fn build_recent_frames_text(&self) -> String {
        let service = self.service.as_ref();
        let events = service.map(|service| service.recent_events()).unwrap_or_default();
        let place = service
            .and_then(|service| service.status())
            .map_or_else(|| ":".to_owned(), |status| format!("{}:{}", status.host, status.port));
        let mut lines = vec![format!(
            "Console {place} · découpage {} · {} événement(s) décodé(s) hors mesureurs · {}",
            self.selected_framing.with(|option| option.label.clone()),
            events.len(),
            local_now().format("%Y-%m-%d %H:%M:%S")
        )];
        lines.extend(events.iter().map(ConsoleEvent::detailed_text));
        let meters = service.map_or(0, |service| service.meter_frames_received());
        lines.push(format!("{meters} trame(s) de mesureurs omise(s)"));
        let repeated = service.map_or(0, |service| service.repeated_fader_values());
        if repeated > 0 {
            lines.push(format!(
                "{repeated} valeur(s) de fader (message C8) répétée(s) sans changement omise(s)"
            ));
        }
        lines.push(String::new());
        lines.join(LINE_END)
    }

    async fn copy_recent_frames(&self) {
        let count = self.service.as_ref().map_or(0, |service| service.recent_events().len());
        let meters = self.service.as_ref().map_or(0, |service| service.meter_frames_received());
        let has_frames = self.service.as_ref().is_some_and(|service| !service.recent_frames().is_empty());
        if count == 0 && meters == 0 && !has_frames {
            self.set_status(
                "Aucune trame reçue pour l'instant : connectez la console et faites un geste (fader, touche).",
                true,
            );
            return;
        }
        let Some(clipboard) = &self.clipboard else {
            self.set_status("Presse-papiers indisponible : aucun presse-papiers sur ce poste", true);
            return;
        };
        clipboard.set_text(&self.build_recent_frames_text()).await;
        self.set_status(
            format!(
                "{count} événement(s) décodé(s) copié(s) dans le presse-papiers ({meters} trame(s) de mesureurs omise(s)) : collez-les dans la conversation."
            ),
            false,
        );
    }

    // ---- regles

    pub fn has_rules(&self) -> bool {
        !self.rules.is_empty()
    }

    pub fn has_selection(&self) -> bool {
        self.selected_rule.with(Option::is_some)
    }

    fn has_rule_for(&self, channel: i32) -> bool {
        self.rules.with(|rules| rules.iter().any(|rule| rule.channel() == Some(channel)))
    }

    /// Fader a l'antenne du premier fader libre ; Deck A : PLAY, Deck B : PLAY pour la deuxieme regle ; suivi, STOP a la fermeture.
    fn add_rule(&self) {
        let number = self.rules.len() + 1;
        let fader = (1..=ConsoleRule::MAX_FADER).find(|fader| !self.has_rule_for(*fader));
        let rule = ConsoleRuleViewModel::new(&ConsoleRule {
            label: fader.map_or_else(|| format!("Règle {number}"), |fader| format!("Fader {fader} ouvert")),
            trigger: ConsoleTriggerKind::FaderOnAir,
            action: if number == 2 {
                ConsoleActionKind::DeckBPlay
            } else {
                ConsoleActionKind::DeckAPlay
            },
            mode: ConsoleRuleMode::Tally,
            release: ConsoleReleaseAction::Stop,
            channel: fader,
            ..ConsoleRule::default()
        });
        self.rules.push(rule.clone());
        self.selected_rule.set(Some(rule));
        self.set_status(
            fader.map_or_else(
                || "Règle ajoutée : « Écouter » puis ouvrez le fader voulu sur la console, choisissez l'action, puis Enregistrer.".to_owned(),
                |fader| {
                    format!(
                        "Règle ajoutée pour le fader {fader} : « Écouter » puis ouvrez le fader voulu sur la console si ce n'est pas le bon, choisissez \
                         l'action, puis Enregistrer."
                    )
                },
            ),
            false,
        );
    }

    async fn remove_rule(&self) {
        let Some(rule) = self.selected_rule.get() else { return };
        let label = rule.label.get();
        let question = ConfirmRequest::destructive(
            format!("Supprimer la règle « {label} » ?"),
            "Son déclencheur (fader, touche ou trame apprise) est perdu une fois les réglages enregistrés ; Annuler les modifications la garde.",
            "Supprimer la règle",
        );
        if !self.dialogs.confirm(question).await {
            return;
        }
        let Some(index) = self.rules.index_of(&rule) else { return };
        self.rules.remove(index);
        let neighbour = self.rules.get(index).or_else(|| self.rules.get(index.checked_sub(1)?));
        self.selected_rule.set(neighbour);
        self.set_status(format!("Règle « {} » supprimée (à enregistrer).", rule.label.get()), false);
    }

    fn learned_fader(&self, channel: i32) -> Option<Rule> {
        let fits = |rule: &&Rule| !rule.is_typed() && rule.on.with(Option::is_some) && rule.channel() == Some(channel);
        self.rules.with(|rules| rules.iter().find(fits).cloned())
    }

    /// Regle qui suit un fader, avec un numero valide : la selection si elle convient, sinon la premiere.
    fn typed_fader_source(&self) -> Option<Rule> {
        let fits = |rule: &Rule| {
            matches!(rule.kind(), ConsoleTriggerKind::FaderOnAir | ConsoleTriggerKind::FaderOn)
                && ConsoleRule::is_valid_fader(rule.channel())
        };
        let selected = self.selected_rule.get().filter(fits);
        selected.or_else(|| self.rules.with(|rules| rules.iter().find(|rule| fits(rule)).cloned()))
    }

    fn can_duplicate_for_faders(&self) -> bool {
        self.can_edit && (self.typed_fader_source().is_some() || self.learned_fader(1).is_some() && self.learned_fader(2).is_some())
    }

    /// Faders 3 a 16. Une regle qui suit un fader se clone pour chaque fader sans regle, desactivee. Anciennes regles apprises : les trames des faders 1 et 2 ne
    /// different que par un octet, le meme pas donne les autres.
    fn duplicate_for_faders(&self) {
        let proposed = |channel: i32, trigger| ConsoleRule {
            label: format!("Fader {channel} ouvert"),
            is_enabled: false,
            trigger,
            action: ConsoleActionKind::ServerTrigger,
            server_key: Some(format!("fader-{channel}")),
            mode: ConsoleRuleMode::Tally,
            channel: Some(channel),
            ..ConsoleRule::default()
        };
        let already_done = "Les faders 3 à 16 ont déjà une règle.";
        let free = || (3..=ConsoleRule::MAX_FADER).filter(|channel| !self.has_rule_for(*channel));

        if let Some(source) = self.typed_fader_source() {
            let added: Vec<_> = free()
                .map(|channel| ConsoleRuleViewModel::new(&proposed(channel, source.kind())))
                .collect();
            let status = if added.is_empty() {
                already_done.to_owned()
            } else {
                format!(
                    "{} règle(s) ajoutée(s) pour les faders 3 à 16 (déclencheur « {} »), désactivées : activez celles qui servent, choisissez leur action, \
                     puis Enregistrer.",
                    added.len(),
                    source.trigger.with(|trigger| trigger.label.clone())
                )
            };
            self.rules.extend(added);
            self.set_status(status, false);
            return;
        }

        let (Some(first), Some(second)) = (self.learned_fader(1), self.learned_fader(2)) else {
            return;
        };
        let (first, second) = (first.to_rule(), second.to_rule());
        let (Some(on), Some(second_on)) = (first.on_signature(), second.on_signature()) else {
            return;
        };
        let Some(field) = channel_inference::detect(&on, &second_on) else {
            self.set_status(
                "Les trames des faders 1 et 2 diffèrent sur plusieurs octets (ou aucun) : impossible de deviner la numérotation. Apprenez chaque fader.",
                true,
            );
            return;
        };
        let off = first.off_signature().zip(second.off_signature()).and_then(|(off, second)| {
            let same =
                channel_inference::detect(&off, &second).filter(|other| other.byte_index == field.byte_index && other.step == field.step);
            Some((off, same?))
        });
        let mut added = Vec::new();
        for (channel, on) in channel_inference::propose_all(&on, &field, 3..=ConsoleRule::MAX_FADER) {
            if self.has_rule_for(channel) {
                continue;
            }
            let mut rule = proposed(channel, ConsoleTriggerKind::Learned);
            rule.set_on(Some(&on));
            if let Some((off, field)) = &off {
                rule.set_off(channel_inference::propose(off, field, channel).as_ref());
            }
            added.push(ConsoleRuleViewModel::new(&rule));
        }
        let status = if added.is_empty() {
            already_done.to_owned()
        } else {
            format!(
                "{} règle(s) proposée(s) pour les faders 3 à 16 (octet {}, pas {}{}), ajoutées désactivées : activez celles qui servent, choisissez leur \
                 action, puis Enregistrer.",
                added.len(),
                field.byte_index + 1,
                if field.step > 0 { "+" } else { "" },
                field.step
            )
        };
        self.rules.extend(added);
        self.set_status(status, false);
    }

    /// « Tester » : la regle s'execute comme si la console avait envoye le front, avec les memes gardes qu'a l'antenne.
    fn simulate(&self, rule: &ConsoleRuleViewModel, is_on: bool) {
        match &self.service {
            Some(service) => self.set_status(service.simulate(&rule.to_rule(), is_on), false),
            None => self.set_status("Test indisponible dans cette fenêtre.", true),
        }
    }

    fn can_learn(&self) -> bool {
        self.can_edit && self.has_service() && !self.is_learning.get()
    }

    /// Interrompt l'ecoute ou l'apprentissage en cours : bouton Annuler, ou fermeture de l'ecran.
    pub fn cancel_learning(&self) {
        if let Some(learning) = &*self.learning.borrow() {
            learning.abort();
        }
    }

    // ---- import, export

    async fn import(&self) {
        let path = self
            .current
            .borrow()
            .storage_path
            .clone()
            .unwrap_or_else(ConsoleMapping::default_path);
        let folder = path.parent().unwrap_or(Path::new("")).to_string_lossy().into_owned();
        let Some(file) = self.dialogs.pick_file(FILES, Some(&folder)).await else {
            return;
        };
        let name = Path::new(&file)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let read = blocking(move || {
            let text = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
            ConsoleMapping::parse(&text).map_err(|error| error.to_string())
        });
        let imported = match read.await.unwrap_or_else(|| Err("lecture interrompue".to_owned())) {
            Ok(imported) => imported,
            Err(problem) => {
                self.set_status(format!("Import impossible : {problem}"), true);
                return;
            }
        };
        self.selected_driver.set(ConsoleDriverOption::of(imported.driver));
        self.host.set(imported.host.clone());
        self.port_text.set(imported.port.to_string());
        self.selected_framing.set(ConsoleFramingOption::of(imported.framing));
        self.capture_enabled.set(imported.capture_enabled);
        self.rules.replace_all(imported.rules.iter().map(ConsoleRuleViewModel::new));
        self.selected_rule.set(self.rules.get(0));
        self.set_status(
            format!("{} règle(s) importée(s) depuis {name} (à enregistrer).", imported.rules.len()),
            false,
        );
    }

    async fn export(&self) {
        let Some(file) = self.dialogs.save_file(FILES, "console.json").await else {
            self.set_status("Export annulé.", false);
            return;
        };
        let (path, json) = (file.clone(), self.build_mapping().to_json());
        match written(move || std::fs::write(path, json)).await {
            Some(Ok(())) => self.set_status(
                format!(
                    "Console exportée dans {file} (connexion et règles ; le même fichier se charge sur le serveur avec --console-mapping)."
                ),
                false,
            ),
            Some(Err(error)) => self.set_status(format!("Export impossible : {error}"), true),
            None => self.set_status("Export impossible : écriture interrompue", true),
        }
    }

    // ---- brouillon

    /// La configuration telle qu'editee.
    pub fn build_mapping(&self) -> ConsoleMapping {
        let mut mapping = self.current.borrow().clone();
        mapping.driver = self.selected_driver.with(|option| option.driver);
        mapping.host = self.host.get().trim().to_owned();
        mapping.port = self.parsed_port().unwrap_or(0);
        mapping.framing = self.selected_framing.with(|option| option.framing);
        mapping.capture_enabled = self.capture_enabled.get();
        mapping.rules = self.rules.with(|rules| rules.iter().map(|rule| rule.to_rule()).collect());
        mapping
    }

    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        let has_port = self.parsed_port().is_some();
        if !has_port {
            errors.push("Console : port entre 1 et 65535 (2200 pour le RM2200D)".to_owned());
        }
        let is_unreadable = |text: &Observable<String>, value: Option<i32>| value.is_none() && !text.with(|text| text.trim().is_empty());
        for rule in &self.rules.to_vec() {
            let label = rule.label.get();
            if is_unreadable(&rule.channel_text, rule.channel()) {
                errors.push(format!("Console : « {label} » : numéro de fader illisible"));
            }
            if is_unreadable(&rule.key_id_text, rule.key_id()) {
                errors.push(format!(
                    "Console : « {label} » : identifiant de touche illisible (attendu en hexadécimal, ex. 0x000F)"
                ));
            }
        }
        let others = self.build_mapping().validate();
        errors.extend(others.into_iter().filter(|error| has_port || !error.contains("port entre")));
        errors
    }

    pub fn is_dirty(&self) -> bool {
        self.build_mapping().to_json() != self.current.borrow().to_json()
    }

    /// La configuration enregistree.
    pub fn saved_mapping(&self) -> ConsoleMapping {
        self.current.borrow().clone()
    }

    /// Apres Enregistrer : ce qui est ecrit devient la reference du brouillon.
    pub fn committed(&self, saved: ConsoleMapping) {
        self.current.replace(saved);
    }
}

/// « Mesureurs : BDD / BA6 / BA6 » : le plus fort des deux canaux de chaque paire, valeur brute sur 12 bits.
fn meters_text(meters: &ConsoleMeters) -> String {
    let pairs: Vec<_> = meters
        .pairs
        .iter()
        .map(|(left, right)| format!("{:03X}", left.max(right)))
        .collect();
    format!("Mesureurs : {}", pairs.join(" / "))
}
