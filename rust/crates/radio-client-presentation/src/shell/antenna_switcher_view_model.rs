use std::{
    cell::Cell,
    fmt,
    rc::{Rc, Weak},
};

use radio_audio::TimeSpan;
use radio_client_core::{Result, SharedConfig, station_ordering};
use radio_contracts::{StationSummaryDto, perm, text::eq_ignore_case};
use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::{Severity, ShellViewModel, StationIndicator, ToastShow};
use crate::{
    abstractions::{Answer, Inbox, Keep, start, write_to_disk},
    services::{ConfirmRequest, Tick, UiClock},
    session::StationSession,
    view_models::{ConnectStep, MainViewModel, StationItem, Stations},
};

pub type SwitchTo = Rc<dyn Fn(StationSummaryDto, bool) -> Answer<Option<String>>>;
pub type SignOut = Rc<dyn Fn() -> Answer<()>>;
pub type ReadStations = Rc<dyn Fn() -> Answer<Result<Vec<StationSummaryDto>>>>;

/// Ce que la racine donne a la coquille d'un poste relie pour changer d'antenne.
#[derive(Clone)]
pub struct AntennaSwitchOptions {
    /// Les stations du compte, partagees avec l'ecran de connexion.
    pub stations: Stations,
    /// Rouvre sur cette station et ce mode (vrai : studio local) ; rend le refus. Le poste reste sur l'antenne actuelle tant que la nouvelle n'est pas prete.
    pub switch_to: SwitchTo,
    /// « Se déconnecter » ; `None` : pas de bouton.
    pub sign_out: Option<SignOut>,
    /// Relit les stations du compte et l'etat de leur antenne ; `None` : la liste de la connexion seulement.
    pub read_stations: Option<ReadStations>,
}

impl fmt::Debug for AntennaSwitchOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AntennaSwitchOptions({} stations)", self.stations.len())
    }
}

/// Une station de la barre de titre : un clic y passe, son point dit l'etat de son antenne, un glisser ou le menu la range. La meme ligne sert la liste de
/// Parametres › Connexion au serveur.
pub struct StationChip {
    main: Rc<MainViewModel>,
    pub station: Observable<Rc<StationItem>>,
    pub is_current: bool,
    /// Rang dans l'ordre du poste (1 : la premiere).
    pub position: Observable<i32>,
    pub open: Command,
    pub move_first: Command,
    /// Un rang vers le debut : gauche dans la barre, haut dans Parametres.
    pub move_earlier: Command,
    pub move_later: Command,
    /// Parametres › Connexion au serveur, sur l'ordre des stations.
    pub open_order_settings: Command,
}

bindable!(StationChip {
    station, fn code, fn name, is_current, open, fn is_ok, fn is_info, fn is_warning, fn is_error, fn is_unknown, fn is_hollow, fn state_label,
    position, fn position_text, move_first, move_earlier, move_later, open_order_settings, fn tip, fn accessible_name,
});

impl fmt::Debug for StationChip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StationChip({})", self.code())
    }
}

impl StationChip {
    pub fn code(&self) -> String {
        self.station.with(|station| station.code.clone())
    }

    pub fn name(&self) -> String {
        self.station.with(|station| station.name.clone())
    }

    /// Etat d'antenne : celui que le poste connait pour la station ouverte, celui de la liste du serveur pour les autres.
    pub fn indicator(&self) -> StationIndicator {
        if self.is_current {
            StationIndicator::for_open(&self.main)
        } else {
            self.station.with(|station| StationIndicator::for_other(station.dto()))
        }
    }

    pub fn is_ok(&self) -> bool {
        self.indicator().severity == Some(Severity::Ok)
    }

    pub fn is_info(&self) -> bool {
        self.indicator().severity == Some(Severity::Info)
    }

    pub fn is_warning(&self) -> bool {
        self.indicator().severity == Some(Severity::Warning)
    }

    pub fn is_error(&self) -> bool {
        self.indicator().severity == Some(Severity::Error)
    }

    pub fn is_unknown(&self) -> bool {
        self.indicator().severity.is_none()
    }

    pub fn is_hollow(&self) -> bool {
        self.indicator().hollow
    }

    pub fn state_label(&self) -> String {
        self.indicator().label
    }

    pub fn position_text(&self) -> String {
        self.position.get().to_string()
    }

    pub fn tip(&self) -> String {
        let words = self.indicator().words;
        let mut letters = words.chars();
        let state: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        let (name, code) = (self.name(), self.code());
        let head = if self.is_current {
            format!("{name} ({code}) : l'antenne ouverte sur ce poste")
        } else {
            format!("Passer sur {name} ({code})")
        };
        format!("{head}\n{state}\nGlisser pour changer l'ordre · clic droit : Mettre en premier")
    }

    /// Nom lu par un lecteur d'ecran (« ROCK, À L'ANTENNE »).
    pub fn accessible_name(&self) -> String {
        let open = if self.is_current { ", ouverte sur ce poste" } else { "" };
        format!("{}, {}{open}", self.code(), self.indicator().label)
    }
}

type Chips = Vec<Rc<StationChip>>;

/// Changer d'antenne sans repasser par l'ecran de connexion : les stations du compte et le mode du poste, dans la barre de titre. Changer de station ouvre
/// toujours en telecommande : aucune antenne n'est jamais prise sans l'avoir demande. Tout geste qui touche l'antenne se confirme et dit sa consequence. Micro
/// ouvert : refuse, rien n'est coupe en silence.
///
/// L'ordre des stations est celui de ce poste, enregistre tout de suite. La barre en montre [`visible_limit`](Self::visible_limit), la station ouverte toujours ;
/// les autres sont derriere « +N ».
pub struct AntennaSwitcherViewModel {
    this: Weak<Self>,
    shell: Weak<ShellViewModel>,
    session: Rc<StationSession>,
    options: AntennaSwitchOptions,
    config: SharedConfig,
    keep: Keep,
    save_failed: Inbox<String>,
    since_refresh: Cell<TimeSpan>,
    since_stations: Cell<TimeSpan>,
    reading: Cell<bool>,
    syncing: Cell<bool>,
    disposed: Cell<bool>,

    /// Toutes les stations du compte, dans l'ordre de ce poste.
    pub all: Observable<Chips>,
    /// Celles que la barre montre.
    pub chips: Observable<Chips>,
    /// Celles qui n'y tiennent pas.
    pub overflow: Observable<Chips>,
    pub is_studio_local: Observable<bool>,
    pub is_busy: Observable<bool>,
    /// Nombre de stations que la barre peut montrer ; pose par la vue d'apres la place.
    pub visible_limit: Observable<i32>,

    pub open_order_settings_command: Command,
    pub use_remote_command: Command,
    pub use_studio_command: Command,
    pub sign_out_command: Command,
}

bindable!(AntennaSwitcherViewModel {
    fn all, fn chips, fn overflow, is_studio_local, fn is_remote, is_busy, visible_limit, fn has_choice, fn has_overflow, fn overflow_label, fn overflow_tip,
    fn can_choose_mode, fn remote_tip, fn studio_tip, fn can_sign_out, fn sign_out_tip, open_order_settings_command, use_remote_command, use_studio_command,
    sign_out_command,
});

impl fmt::Debug for AntennaSwitcherViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AntennaSwitcherViewModel({:?})", self.all.get())
    }
}

impl AntennaSwitcherViewModel {
    /// Stations visibles tant que la vue n'a pas mesure la place.
    pub const MAX_CHIPS: i32 = 4;
    /// Relecture de l'etat des stations du compte.
    pub const STATIONS_REFRESH: TimeSpan = TimeSpan::from_secs(30);

    pub fn new(
        shell: &Weak<ShellViewModel>,
        session: &Rc<StationSession>,
        options: AntennaSwitchOptions,
        clock: &dyn UiClock,
        config: &SharedConfig,
    ) -> Rc<Self> {
        let switcher = Rc::new_cyclic(|this: &Weak<Self>| {
            let failed = shell.clone();
            Self {
                this: this.clone(),
                shell: shell.clone(),
                session: session.clone(),
                options,
                config: config.clone(),
                keep: Keep::default(),
                save_failed: Inbox::new(move |error: String| {
                    if let Some(shell) = failed.upgrade() {
                        let detail =
                            format!("Il vaut jusqu'à la fermeture du poste ; le fichier des réglages n'a pas pu être écrit ({error}).");
                        shell
                            .toasts
                            .show("Ordre des stations non enregistré", Severity::Warning, Some(&detail));
                    }
                }),
                since_refresh: Cell::new(TimeSpan::ZERO),
                since_stations: Cell::new(TimeSpan::ZERO),
                reading: Cell::default(),
                syncing: Cell::default(),
                disposed: Cell::default(),
                all: Observable::default(),
                chips: Observable::default(),
                overflow: Observable::default(),
                is_studio_local: Observable::new(session.holds_air()),
                is_busy: Observable::default(),
                visible_limit: Observable::new(Self::MAX_CHIPS),
                open_order_settings_command: Command::new(this, |switcher: &Self| {
                    if let Some(shell) = switcher.shell.upgrade() {
                        shell.navigate("parametres");
                        shell.show_part("parametres", "connexion");
                    }
                }),
                use_remote_command: Command::future(this, |switcher: Rc<Self>| async move { switcher.use_remote().await }),
                use_studio_command: Command::future(this, |switcher: Rc<Self>| async move { switcher.use_studio().await }),
                sign_out_command: Command::future(this, |switcher: Rc<Self>| async move { switcher.sign_out().await }),
            }
        });
        let changed = switcher.this.clone();
        switcher.keep.add(switcher.options.stations.subscribe(move |_| {
            if let Some(switcher) = changed.upgrade() {
                switcher.rebuild();
            }
        }));
        let ticking = switcher.this.clone();
        switcher.keep.add(clock.tick().subscribe(move |tick| {
            if let Some(switcher) = ticking.upgrade() {
                switcher.on_tick(tick);
            }
        }));
        switcher
            .visible_limit
            .changed(&switcher.this, |switcher, _| switcher.split_visible());
        // La liste de l'ecran de connexion suit deja l'ordre du poste ; une liste venue d'ailleurs y est remise.
        if switcher.config.read(|c| !c.station_order.is_empty()) {
            let listed = switcher
                .options
                .stations
                .with(|list| list.iter().map(|s| s.dto().clone()).collect());
            switcher.sync(listed);
        }
        switcher.rebuild();
        switcher
    }

    pub fn all(&self) -> Chips {
        self.all.get()
    }

    pub fn chips(&self) -> Chips {
        self.chips.get()
    }

    pub fn overflow(&self) -> Chips {
        self.overflow.get()
    }

    pub fn is_remote(&self) -> bool {
        !self.is_studio_local.get()
    }

    /// Une seule station : rien a choisir, la barre ne montre que le nom.
    pub fn has_choice(&self) -> bool {
        self.all.with(Vec::len) > 1
    }

    pub fn has_overflow(&self) -> bool {
        self.overflow.with(|chips| !chips.is_empty())
    }

    /// « +3 ».
    pub fn overflow_label(&self) -> String {
        format!("+{}", self.overflow.with(Vec::len))
    }

    pub fn overflow_tip(&self) -> String {
        let codes: Vec<_> = self.overflow.get().iter().map(|chip| chip.code()).collect();
        match codes.as_slice() {
            [one] => format!("Une autre station : {one}"),
            codes => format!("{} autres stations : {}", codes.len(), codes.join(", ")),
        }
    }

    /// Le studio local demande un droit sur cette station ; sans lui, le choix n'est pas propose.
    pub fn can_choose_mode(&self) -> bool {
        self.session.can(perm::ANTENNE_STUDIO)
    }

    pub fn remote_tip(&self) -> &'static str {
        "Télécommande : le serveur joue l'antenne, ce poste la pilote"
    }

    pub fn studio_tip(&self) -> &'static str {
        "Studio local : ce poste joue l'antenne sur sa carte son, le serveur attend en veille"
    }

    fn rebuild(&self) {
        if self.syncing.get() {
            return;
        }
        let known = self.all.get();
        let mut list: Chips = Vec::new();
        for station in self.options.stations.to_vec() {
            let is_same = |chip: &&Rc<StationChip>| eq_ignore_case(&chip.code(), &station.code);
            if list.iter().any(|chip| is_same(&chip)) {
                continue;
            }
            let chip = match known.iter().find(is_same) {
                Some(chip) => {
                    chip.station.set(station);
                    chip.clone()
                }
                None => self.create(station),
            };
            chip.position.set(list.len() as i32 + 1);
            list.push(chip);
        }
        self.all.set(list);
        self.split_visible();
    }

    fn create(&self, station: Rc<StationItem>) -> Rc<StationChip> {
        let switcher = &self.this;
        Rc::new_cyclic(|this: &Weak<StationChip>| {
            let code = station.code.clone();
            // Un rang voulu d'apres le rang actuel ; `None` : deja au bout.
            let to = |rank: fn(usize, usize) -> Option<usize>| {
                let (chip, can) = (this.clone(), this.clone());
                let target = move |switcher: &Self, chip: &Weak<StationChip>| {
                    let chip = chip.upgrade()?;
                    let (at, count) = switcher.all.with(|all| (all.iter().position(|other| *other == chip), all.len()));
                    rank(at?, count).map(|rank| (chip, rank))
                };
                Command::new(switcher, move |switcher: &Self| {
                    if let Some((chip, rank)) = target(switcher, &chip) {
                        switcher.move_to(&chip, rank as i32);
                    }
                })
                .when(switcher, move |switcher| target(switcher, &can).is_some())
            };
            StationChip {
                main: self.session.main.clone(),
                is_current: eq_ignore_case(&station.code, &self.session.station_code),
                station: Observable::new(station),
                position: Observable::default(),
                open: Command::future(switcher, move |switcher: Rc<Self>| {
                    let code = code.clone();
                    async move { switcher.open(&code).await }
                }),
                move_first: to(|at, _| (at > 0).then_some(0)),
                move_earlier: to(|at, _| at.checked_sub(1)),
                move_later: to(|at, count| (at + 1 < count).then_some(at + 1)),
                open_order_settings: self.open_order_settings_command.clone(),
            }
        })
    }

    /// Les premieres stations de l'ordre dans la barre, la station ouverte a la derniere place visible si elle est plus loin.
    fn split_visible(&self) {
        let limit = self.visible_limit.get().max(1) as usize;
        let mut shown = self.all.get();
        if shown.len() <= limit {
            self.chips.set(shown);
            self.overflow.set(Vec::new());
            return;
        }
        let current = shown.iter().position(|chip| chip.is_current);
        if let Some(current) = current.filter(|at| *at >= limit) {
            shown.swap(limit - 1, current);
        }
        shown.truncate(limit);
        let rest = self
            .all
            .with(|all| all.iter().filter(|chip| !shown.contains(chip)).cloned().collect::<Vec<_>>());
        self.chips.set(shown);
        self.overflow.set(rest);
    }

    // ---- ordre des stations

    /// Range une station a ce rang (0 : la premiere) et enregistre l'ordre du poste. Faux si rien ne bouge.
    pub fn move_to(&self, chip: &StationChip, index: i32) -> bool {
        let Some(from) = self.index_of_code(&chip.code()) else {
            return false;
        };
        let index = index.clamp(0, self.options.stations.len() as i32 - 1) as usize;
        if index == from {
            return false;
        }
        self.options.stations.move_item(from, index);
        self.save_order();
        true
    }

    /// Rang d'une station deposee avant ou apres une autre ; `None` si rien ne changerait.
    fn rank_beside(&self, chip: &StationChip, target: &StationChip, after: bool) -> Option<usize> {
        let (from, to) = self.index_of_code(&chip.code()).zip(self.index_of_code(&target.code()))?;
        let to = to + usize::from(after);
        let to = to - usize::from(from < to);
        (to != from).then_some(to)
    }

    /// Depot d'un glisser : la station tombe avant ou apres la station visee.
    pub fn move_beside(&self, chip: &StationChip, target: &StationChip, after: bool) -> bool {
        self.rank_beside(chip, target, after)
            .is_some_and(|rank| self.move_to(chip, rank as i32))
    }

    /// Faux : le depot ne changerait rien, la vue n'affiche pas de repere.
    pub fn would_move(&self, chip: &StationChip, target: &StationChip, after: bool) -> bool {
        self.rank_beside(chip, target, after).is_some()
    }

    fn index_of_code(&self, code: &str) -> Option<usize> {
        self.options
            .stations
            .with(|list| list.iter().position(|station| eq_ignore_case(&station.code, code)))
    }

    /// L'ordre affiche devient celui du poste ; les stations absentes de ce compte gardent leur place.
    fn save_order(&self) {
        let shown: Vec<_> = self.all.get().iter().map(|chip| chip.code()).collect();
        self.config
            .update(|c| c.station_order = station_ordering::merge(&shown, &c.station_order));
        let (config, failed) = (self.config.clone(), self.save_failed.sender());
        write_to_disk(move || {
            if let Err(error) = config.save() {
                failed(error.to_string());
            }
        });
    }

    // ---- etat des stations

    fn on_tick(&self, tick: &Tick) {
        self.since_refresh.set(self.since_refresh.get() + tick.delta);
        self.since_stations.set(self.since_stations.get() + tick.delta);
        if self.since_stations.get() >= Self::STATIONS_REFRESH {
            self.since_stations.set(TimeSpan::ZERO);
            start(self.refresh_stations());
        }
        if self.since_refresh.get() >= TimeSpan::from_secs(1) {
            self.since_refresh.set(TimeSpan::ZERO);
            self.is_studio_local.set(self.session.holds_air());
        }
    }

    /// Relit les stations du compte et les remet dans l'ordre du poste. Une erreur laisse la liste telle quelle : la liaison dit deja ce qui ne va pas.
    pub fn refresh_stations(&self) -> Answer<()> {
        let is_possible = !self.reading.get() && !self.disposed.get() && !self.session.main.is_session_expired.get();
        let Some(read) = self.options.read_stations.clone().filter(|_| is_possible) else {
            return Box::pin(std::future::ready(()));
        };
        self.reading.set(true);
        let this = self.this.clone();
        Box::pin(async move {
            let fresh = read().await;
            let Some(switcher) = this.upgrade() else { return };
            switcher.reading.set(false);
            if let Some(fresh) = fresh.ok().filter(|fresh| !fresh.is_empty() && !switcher.disposed.get()) {
                switcher.sync(fresh);
            }
        })
    }

    /// Remet la liste partagee dans l'ordre du poste : en place quand les stations sont les memes, sinon en entier ; un seul recalcul.
    fn sync(&self, fresh: Vec<StationSummaryDto>) {
        let order = self.config.read(|c| c.station_order.clone());
        let ordered = station_ordering::sort(fresh, |s| s.code.as_str(), &order);
        let list = &self.options.stations;
        let is_same =
            list.with(|old| old.len() == ordered.len() && old.iter().zip(&ordered).all(|(a, b)| eq_ignore_case(&a.code, &b.code)));
        self.syncing.set(true);
        if is_same {
            for (i, station) in ordered.into_iter().enumerate() {
                if list.with(|old| old[i].dto() != &station) {
                    list.set(i, StationItem::new(station));
                }
            }
        } else {
            list.replace_all(ordered.into_iter().map(StationItem::new));
        }
        self.syncing.set(false);
        self.rebuild();
    }

    // ---- changer d'antenne

    fn toast(&self, message: &str, detail: Option<&str>) {
        if let Some(shell) = self.shell.upgrade() {
            shell.toasts.show(message, Severity::Warning, detail);
        }
    }

    async fn confirm(&self, request: ConfirmRequest) -> bool {
        let Some(dialogs) = self.shell.upgrade().map(|shell| shell.dialog_service()) else {
            return false;
        };
        dialogs.confirm(request).await
    }

    async fn info(&self, title: &str, message: &str) {
        if let Some(dialogs) = self.shell.upgrade().map(|shell| shell.dialog_service()) {
            dialogs.info(title, message).await;
        }
    }

    fn listed(&self, code: &str) -> Option<StationSummaryDto> {
        let station = self
            .options
            .stations
            .with(|list| list.iter().find(|s| eq_ignore_case(&s.code, code)).map(|s| s.dto().clone()));
        if station.is_none() {
            self.toast("Cette station n'est plus dans la liste de ce compte", None);
        }
        station
    }

    /// Passer sur une autre station, toujours en telecommande.
    pub async fn open(&self, code: &str) {
        let own = &self.session.station_code;
        if self.is_busy.get() || eq_ignore_case(code, own) {
            return;
        }
        // La liste relue a pu remplacer l'enregistrement : la station telle qu'elle est maintenant.
        let Some(station) = self.listed(code) else { return };
        if !self.may_leave(false).await {
            return;
        }
        if self.session.holds_air() {
            let question = ConfirmRequest::destructive(
                format!("Quitter l'antenne de {own} ?"),
                format!(
                    "Ce poste tient l'antenne de {own} en studio local. Le serveur la reprend, puis ce poste passe sur {} en télécommande.",
                    station.code
                ),
                format!("Rendre l'antenne et passer sur {}", station.code),
            );
            if !self.confirm(question.or_else("Rester à l'antenne")).await {
                return;
            }
        }
        self.switch_to(station, false).await;
    }

    async fn use_remote(&self) {
        if self.is_busy.get() || self.is_remote() || !self.may_leave(false).await {
            return;
        }
        let question = ConfirmRequest::destructive(
            "Rendre l'antenne au serveur ?",
            format!(
                "Ce poste arrête de jouer {} sur sa carte son. Le serveur reprend l'antenne à l'heure courante et ce poste passe en télécommande.",
                self.session.station_code
            ),
            "Rendre l'antenne",
        );
        if self.confirm(question.or_else("Rester en studio local")).await {
            self.switch_current(false).await;
        }
    }

    async fn use_studio(&self) {
        if self.is_busy.get() || self.is_studio_local.get() {
            return;
        }
        if !self.can_choose_mode() {
            let detail = "Votre compte n'a pas le droit de prendre l'antenne en studio local : il reste en télécommande.";
            return self.info("Studio local indisponible", detail).await;
        }
        if !self.may_leave(false).await {
            return;
        }
        let question = ConfirmRequest::normal(
            format!("Prendre l'antenne de {} sur ce poste ?", self.session.station_code),
            "Ce poste joue l'antenne sur sa carte son et le serveur passe en veille : ce qui sort de ce poste part à l'antenne. Vérifiez la sortie audio et le \
             routage de la console.",
            "Passer en studio local",
        );
        if self.confirm(question.or_else("Rester en télécommande")).await {
            self.switch_current(true).await;
        }
    }

    pub fn can_sign_out(&self) -> bool {
        self.options.sign_out.is_some()
    }

    pub fn sign_out_tip(&self) -> &'static str {
        "Se déconnecter : la session se termine sur le serveur et ce poste revient à l'écran de connexion. Le serveur continue l'antenne"
    }

    /// « Se déconnecter ». Ce poste tient l'antenne en studio local : la confirmation dit que le serveur la reprend, et c'est fait avant la fin de la session.
    async fn sign_out(&self) {
        let Some(sign_out) = self.options.sign_out.clone().filter(|_| !self.is_busy.get()) else {
            return;
        };
        if !self.may_leave(true).await {
            return;
        }
        let code = &self.session.station_code;
        let question = if self.session.holds_air() {
            ConfirmRequest::destructive(
                format!("Rendre l'antenne de {code} et se déconnecter ?"),
                format!(
                    "Ce poste tient l'antenne de {code} en studio local. Le serveur la reprend à l'heure courante, puis la session se termine et ce poste revient \
                     à l'écran de connexion."
                ),
                "Rendre l'antenne et se déconnecter",
            )
            .or_else("Rester à l'antenne")
        } else {
            ConfirmRequest::normal(
                "Se déconnecter ?",
                "Le serveur continue l'antenne. La session se termine sur le serveur et ce poste revient à l'écran de connexion : le mot de passe et le code \
                 seront redemandés.",
                "Se déconnecter",
            )
            .or_else("Annuler")
        };
        if self.confirm(question).await {
            self.is_busy.set(true);
            sign_out().await;
            self.is_busy.set(false);
        }
    }

    async fn switch_current(&self, studio_local: bool) {
        if let Some(station) = self.listed(&self.session.station_code) {
            self.switch_to(station, studio_local).await;
        }
    }

    async fn switch_to(&self, station: StationSummaryDto, studio_local: bool) {
        self.is_busy.set(true);
        if let Some(refused) = (self.options.switch_to)(station, studio_local).await {
            self.toast("Antenne inchangée", Some(&refused));
        }
        self.is_busy.set(false);
    }

    /// Ce qui empeche de quitter cette session : le micro ouvert se ferme d'abord, une modification en cours se garde ou s'abandonne par son operateur.
    async fn may_leave(&self, signing_out: bool) -> bool {
        let Some(shell) = self.shell.upgrade() else { return false };
        let what = if signing_out { "vous déconnecter" } else { "changer d'antenne" };
        // Les codes de secours ne se montrent qu'une fois, et une reconnexion se ferait sur le client de cette session : elle se termine ou se remet
        // d'abord. Le volet du code redemande n'empeche pas de se deconnecter.
        let waits_for_code = shell
            .reconnection
            .get()
            .is_some_and(|screen| screen.step.get() == ConnectStep::SessionCode);
        if shell.is_reconnecting() && !(signing_out && waits_for_code) {
            let detail = format!("Une reconnexion est ouverte : terminez-la ou remettez-la à plus tard avant de {what}.");
            self.toast(if signing_out { "Toujours connecté" } else { "Antenne inchangée" }, Some(&detail));
            return false;
        }
        if self.session.main.is_mic_open.get() {
            self.info(
                "Micro ouvert",
                &format!("Fermez le micro avant de {what} : le geste couperait ce qui part à l'antenne."),
            )
            .await;
            return false;
        }
        !shell.needs_close_confirmation() || shell.confirm_close().await
    }

    /// Fermeture de la session : plus d'horloge, plus de relecture.
    pub fn dispose(&self) {
        self.disposed.set(true);
        self.keep.clear();
    }
}
