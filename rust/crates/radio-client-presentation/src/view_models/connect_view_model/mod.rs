use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_client_core::{
    Error, SharedConfig,
    api::{api_client::ApiClient, server_certificate_policy::ServerCertificatePolicy},
    session_keeper::SessionKeeper,
    station_ordering,
};
use radio_contracts::{LoginResponse, StationSummaryDto, TotpEnrollmentDto, contract_version, station_hosting_states, text, totp_guide};
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, Observable, ObservableList, Trigger},
};
use url::Url;

use crate::{
    abstractions::{Answer, Inbox, Keep, LocalEvent, listen, start, write_to_disk},
    local_time::to_local,
    services::{AppUpdateService, client_version, station_hosting_text},
    view_models::{StationItem, station_item::Stations},
};

mod opening;
mod second_factor;

/// Resultat d'une connexion reussie : le client API authentifie et la station choisie.
#[derive(Clone)]
pub struct ConnectionResult {
    pub api: Arc<ApiClient>,
    pub station: StationSummaryDto,
    pub config: SharedConfig,
    pub studio_local: bool,
    /// Ce que « Rester connecté » garde ; la session ouverte s'en sert pour se terminer et pour se rouvrir.
    pub keeper: Arc<SessionKeeper>,
}

impl fmt::Debug for ConnectionResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConnectionResult({}, studio local : {})", self.station.code, self.studio_local)
    }
}

bindable_enum! {
    /// Ou s'ecrit une erreur : sous le champ concerne, sinon au-dessus de l'action.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ConnectErrorPlace {
        /// Au-dessus de l'action principale (erreur sans champ precis).
        #[default]
        General,
        /// Sous l'adresse du serveur : injoignable, certificat refuse, version incompatible.
        Server,
        /// Sous le mot de passe : identifiants refuses, compte desactive, mauvais compte en reconnexion.
        Credentials,
        /// Sous l'antenne et le mode : aucune station autorisee, studio local refuse.
        Antenna,
        /// Sous le champ du code : code refuse, deja utilise, trop d'essais.
        SecondFactor,
    }
}

bindable_enum! {
    /// Ou en est la connexion : le mot de passe, puis, quand le serveur l'exige, le code ou le premier enrolement.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ConnectStep {
        /// Serveur, compte, mot de passe.
        #[default]
        Credentials,
        /// Mot de passe accepte, le compte a une appli reliee : code a 6 chiffres ou code de secours.
        Code,
        /// Mot de passe accepte, pas d'appli reliee : instructions, QR code, premier code. Aucun acces avant.
        Enroll,
        /// Enrolement confirme, session ouverte : les codes de secours, cette seule fois.
        RecoveryCodes,
        /// Code redemande sur une session : a la reprise « Rester connecté » quand il est du, ou sur l'antenne ouverte. Jamais le mot de passe.
        SessionCode,
    }
}

/// Un mode d'antenne propose a la connexion : ce qui joue l'antenne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectModeOption {
    pub studio_local: bool,
    pub title: &'static str,
    pub detail: &'static str,
}

bindable!(record ConnectModeOption { studio_local, title, detail });

impl ConnectModeOption {
    /// Les deux modes, en toutes lettres.
    pub fn all() -> [Rc<Self>; 2] {
        [
            Rc::new(Self {
                studio_local: false,
                title: "Télécommande",
                detail: "Le serveur joue l'antenne ; ce poste la pilote.",
            }),
            Rc::new(Self {
                studio_local: true,
                title: "Studio local",
                detail: "Ce poste joue l'antenne sur sa carte son (avec le droit de prendre l'antenne).",
            }),
        ]
    }
}

pub type ApiFactory = Rc<dyn Fn(Url) -> Arc<ApiClient>>;

/// Ce qui a empeche une connexion.
#[derive(Debug)]
pub enum ConnectFailure {
    /// Deja ecrit pour l'operateur, avec le champ sous lequel l'erreur s'affiche.
    Said(String, ConnectErrorPlace),
    /// L'adresse du serveur ne se lit pas.
    Address,
    Core(Error),
}

impl From<Error> for ConnectFailure {
    fn from(error: Error) -> Self {
        Self::Core(error)
    }
}

type Outcome<T = ()> = Result<T, ConnectFailure>;

/// Ecran de connexion : adresse du serveur, compte, mot de passe (jamais conserve), puis choix de la station parmi celles autorisees.
///
/// Une adresse en http bascule d'elle-meme en https quand le serveur l'annonce, en exigeant l'empreinte annoncee. Second facteur : le mot de passe accepte
/// n'ouvre rien tant que le code n'est pas passe ; il est oublie des cette etape. « Rester connecté » : coche, le poste garde son jeton de renouvellement
/// protege par le systeme et se rouvre au demarrage sans mot de passe, avec le code du telephone s'il est du.
pub struct ConnectViewModel {
    this: Weak<Self>,
    config: SharedConfig,
    keeper: Arc<SessionKeeper>,
    api_factory: ApiFactory,
    keep: Keep,
    api: RefCell<Option<Arc<ApiClient>>>,
    user_changed: Trigger,
    config_changed: Trigger,
    /// Client de l'antenne ouverte dont la session a expire (mode reconnexion).
    reconnect: Option<Arc<ApiClient>>,
    /// Code redemande sur l'antenne ouverte : ni mot de passe, ni choix d'antenne.
    session_code_only: Observable<bool>,
    /// Client de la connexion en cours pendant le second facteur : pas encore authentifie.
    second_factor_api: RefCell<Option<Arc<ApiClient>>>,
    /// Jeton court de cette connexion, rendu par le serveur avec le mot de passe accepte.
    challenge: RefCell<Option<String>>,
    /// Jeton de renouvellement de la reprise en cours, quand le serveur demande le code avant de la rouvrir.
    resume_token: RefCell<Option<String>>,
    /// Session ouverte par l'enrolement, en attendant que les codes de secours soient notes.
    pending_login: RefCell<Option<LoginResponse>>,
    /// Codes de secours restants, a dire une fois la session ouverte.
    recovery_codes_left: Cell<Option<i32>>,
    started: Cell<bool>,
    /// Faux pour un client qui ne sait pas montrer le second facteur : il dit alors quoi faire.
    pub supports_second_factor: Cell<bool>,

    pub step: Observable<ConnectStep>,
    pub stay_signed_in: Observable<bool>,
    /// Code a 6 chiffres, ou code de secours ; jamais conserve.
    pub totp_code: Observable<String>,
    enrollment: Observable<Option<TotpEnrollmentDto>>,
    /// Les codes de secours, montres une seule fois ; effaces de la memoire en quittant l'ecran.
    pub recovery_codes_text: Observable<String>,
    pub server_url: Observable<String>,
    pub username: Observable<String>,
    pub password: Observable<String>,
    pub studio_local: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub error_place: Observable<ConnectErrorPlace>,
    pub is_authenticated: Observable<bool>,
    pub selected_station: Observable<Option<Rc<StationItem>>>,
    pub server_info: Observable<String>,
    stations: Stations,
    /// Mise a jour du poste : la ligne de telechargement et ses boutons.
    pub updates: Observable<Option<Rc<AppUpdateService>>>,
    /// Bascule http vers https, ou l'avertissement quand le port TLS annonce est injoignable.
    pub transport_notice: Observable<String>,
    pub has_transport_warning: Observable<bool>,
    /// Avis de la politique de certificat (premier contact enregistre).
    pub certificate_notice: Observable<String>,

    /// Connexion aboutie : la racine lance l'antenne.
    pub connected: LocalEvent<ConnectionResult>,
    pub demo_requested: LocalEvent<()>,
    /// Parametres du poste, accessibles avant meme la connexion.
    pub settings_requested: LocalEvent<()>,
    /// Reconnexion reussie : la vue se ferme, l'antenne reprend la main.
    pub reconnected: LocalEvent<()>,
    /// Reconnexion remise a plus tard : la vue se ferme, la session reste expiree.
    pub reconnect_cancelled: LocalEvent<()>,

    pub login_command: Command,
    pub submit_code_command: Command,
    pub finish_recovery_codes_command: Command,
    pub cancel_second_factor_command: Command,
    pub cancel_reconnect_command: Command,
    pub refresh_stations_command: Command,
    pub connect_command: Command,
    pub demo_command: Command,
    pub open_settings_command: Command,
    pub logout_command: Command,
}

bindable!(ConnectViewModel {
    step, stay_signed_in, totp_code, recovery_codes_text, server_url, username, password, studio_local, is_busy, status, has_error, error_place,
    is_authenticated, selected_station, server_info, fn stations, updates, transport_notice, has_transport_warning, certificate_notice, fn is_reconnect,
    fn can_edit_server, fn heading, fn subheading, fn show_session_code_waiting, fn session_code_waiting, fn cancel_reconnect_tip, fn show_code_back,
    fn code_back_label, fn stay_signed_in_hint, fn is_second_factor_step, fn show_demo, fn show_cancel_reconnect, fn show_credentials, fn show_code_step,
    fn show_enroll_step, fn show_recovery_step, fn show_code_entry, fn enrollment_key, fn qr_rows, fn enrollment_account, fn second_factor_account,
    fn selected_mode = set_selected_mode, fn connect_label, fn show_selected_hosting, fn selected_hosting_text, fn show_server_error, fn show_login_error,
    fn show_antenna_error, fn show_code_error, fn show_general_error, fn info_text, fn has_stations, fn user_label, fn version, fn app_version, fn version_line,
    fn is_encrypted, fn transport_label, fn transport_detail, login_command, submit_code_command, finish_recovery_codes_command, cancel_second_factor_command,
    cancel_reconnect_command, refresh_stations_command, connect_command, demo_command, open_settings_command, logout_command,
});

impl fmt::Debug for ConnectViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConnectViewModel({:?})", self.step.get())
    }
}

/// Ce que l'ecran recoit d'autre que les reglages du poste.
#[derive(Default)]
pub struct ConnectOptions {
    /// `None` : un client neuf par adresse, sous la politique de certificat donnee.
    pub api_factory: Option<ApiFactory>,
    pub certificates: Option<Arc<ServerCertificatePolicy>>,
    /// `None` : le coffre du poste, a cote de ses reglages.
    pub keeper: Option<Arc<SessionKeeper>>,
}

impl ConnectViewModel {
    pub fn new(config: &SharedConfig, options: ConnectOptions) -> Rc<Self> {
        Self::build(config, options, None)
    }

    /// Reconnexion apres une session expiree : meme ecran, serveur de l'antenne ouverte (non modifiable), identifiant prerempli. La connexion se fait sur le
    /// client de l'antenne : le jeton neuf remplace l'expire, sans choix d'antenne ni fermeture (le studio local continue de jouer).
    pub fn for_reconnect(config: &SharedConfig, live: Arc<ApiClient>, keeper: Option<Arc<SessionKeeper>>) -> Rc<Self> {
        let options = ConnectOptions {
            keeper,
            ..ConnectOptions::default()
        };
        Self::build(config, options, Some(live))
    }

    /// Code redemande sur l'antenne ouverte : le meme ecran avec le seul champ du code. Le code accepte rend ses gestes a la session. Un compte qui n'a plus
    /// de telephone relie repasse par le mot de passe, sur le meme volet.
    pub fn for_session_code(config: &SharedConfig, live: Arc<ApiClient>, keeper: Option<Arc<SessionKeeper>>) -> Rc<Self> {
        let screen = Self::for_reconnect(config, live, keeper);
        screen.session_code_only.set(true);
        screen.step.set(ConnectStep::SessionCode);
        screen.status.set("");
        screen
    }

    fn build(config: &SharedConfig, options: ConnectOptions, live: Option<Arc<ApiClient>>) -> Rc<Self> {
        let set = config.snapshot();
        let certificates = options.certificates;
        let of_client = certificates.clone();
        let api_factory = options
            .api_factory
            .unwrap_or_else(|| Rc::new(move |address| ApiClient::new(address, of_client.clone())));
        let live_user = live.as_ref().and_then(|live| live.user()).map(|user| user.username);
        let server_url = live.as_ref().map_or_else(|| set.server_url.clone(), |live| base_of(live));
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            config: config.clone(),
            keeper: options.keeper.unwrap_or_else(|| Arc::new(SessionKeeper::new(config))),
            api_factory,
            keep: Keep::default(),
            api: RefCell::default(),
            user_changed: Trigger::default(),
            config_changed: Trigger::default(),
            session_code_only: Observable::default(),
            second_factor_api: RefCell::default(),
            challenge: RefCell::default(),
            resume_token: RefCell::default(),
            pending_login: RefCell::default(),
            recovery_codes_left: Cell::default(),
            started: Cell::default(),
            supports_second_factor: Cell::new(true),
            step: Observable::default(),
            stay_signed_in: Observable::new(set.stay_signed_in),
            totp_code: Observable::default(),
            enrollment: Observable::default(),
            recovery_codes_text: Observable::default(),
            server_url: Observable::new(server_url),
            username: Observable::new(live_user.or_else(|| set.last_user.clone()).unwrap_or_default()),
            password: Observable::default(),
            studio_local: Observable::new(is_studio(&set.air_mode)),
            is_busy: Observable::default(),
            status: Observable::new(if live.is_some() {
                "Session expirée : entrez votre mot de passe pour reprendre la télécommande.".to_owned()
            } else {
                String::new()
            }),
            reconnect: live,
            has_error: Observable::default(),
            error_place: Observable::default(),
            is_authenticated: Observable::default(),
            selected_station: Observable::default(),
            server_info: Observable::default(),
            stations: Rc::new(ObservableList::new()),
            updates: Observable::default(),
            transport_notice: Observable::default(),
            has_transport_warning: Observable::default(),
            certificate_notice: Observable::default(),
            connected: LocalEvent::new(),
            demo_requested: LocalEvent::new(),
            settings_requested: LocalEvent::new(),
            reconnected: LocalEvent::new(),
            reconnect_cancelled: LocalEvent::new(),
            login_command: Command::future(this, |vm: Rc<Self>| async move { vm.login().await }).when(this, Self::can_login),
            submit_code_command: Command::future(this, |vm: Rc<Self>| async move { vm.submit_code().await })
                .when(this, Self::can_submit_code),
            finish_recovery_codes_command: Command::future(this, |vm: Rc<Self>| async move { vm.finish_recovery_codes().await }),
            cancel_second_factor_command: Command::new(this, Self::cancel_second_factor),
            cancel_reconnect_command: Command::new(this, Self::cancel_reconnect).when(this, Self::show_cancel_reconnect),
            refresh_stations_command: Command::future(this, |vm: Rc<Self>| async move { vm.refresh_stations().await })
                .when(this, Self::can_refresh_stations),
            connect_command: Command::new(this, Self::connect).when(this, Self::can_connect),
            demo_command: Command::new(this, |vm: &Self| vm.demo_requested.raise(&())),
            open_settings_command: Command::new(this, |vm: &Self| vm.settings_requested.raise(&())),
            logout_command: Command::future(this, |vm: Rc<Self>| async move { vm.logout().await }),
        });
        if let Some(certificates) = certificates {
            let notices = screen.this.clone();
            let notices = Inbox::new(move |notice: String| {
                if let Some(screen) = notices.upgrade() {
                    screen.certificate_notice.set(notice);
                }
            });
            let send = notices.sender();
            screen
                .keep
                .add(listen(&certificates, ServerCertificatePolicy::notice, move |notice: &str| {
                    send(notice.to_owned())
                }));
            screen.keep.add((notices, certificates));
        }
        screen
    }

    // ---- titre et etape

    /// L'ecran rouvre la session de l'antenne ouverte au lieu d'en ouvrir une.
    pub fn is_reconnect(&self) -> bool {
        self.reconnect.is_some()
    }

    /// L'adresse du serveur se saisit a l'ouverture du poste seulement.
    pub fn can_edit_server(&self) -> bool {
        !self.is_authenticated.get() && !self.is_reconnect() && self.step.get() == ConnectStep::Credentials
    }

    pub fn heading(&self) -> &'static str {
        match self.step.get() {
            ConnectStep::Code => totp_guide::CODE_TITLE,
            ConnectStep::Enroll => totp_guide::ENROLL_TITLE,
            ConnectStep::RecoveryCodes => totp_guide::RECOVERY_TITLE,
            ConnectStep::SessionCode => totp_guide::REVERIFY_TITLE,
            ConnectStep::Credentials if self.is_reconnect() => "Reconnexion",
            ConnectStep::Credentials => "Radio Playout",
        }
    }

    /// Phrase sous le titre.
    pub fn subheading(&self) -> String {
        let text = match self.step.get() {
            ConnectStep::Code => totp_guide::CODE_INTRO,
            ConnectStep::Enroll => totp_guide::ENROLL_INTRO,
            ConnectStep::RecoveryCodes => totp_guide::RECOVERY_INTRO,
            // A la reprise, le client n'a pas encore de reponse de connexion : la phrase se passe de l'intervalle.
            ConnectStep::SessionCode => {
                let api = self.reconnect.clone().or_else(|| self.second_factor_api.borrow().clone());
                return totp_guide::reverify_intro(api.and_then(|api| api.second_factor_minutes()));
            }
            ConnectStep::Credentials if self.is_reconnect() => "Rien n'est coupé : l'antenne continue pendant que vous vous reconnectez.",
            ConnectStep::Credentials => "Connectez ce poste au serveur d'antenne de votre station.",
        };
        text.to_owned()
    }

    fn is_open_session_code(&self) -> bool {
        self.step.get() == ConnectStep::SessionCode && self.session_code_only.get()
    }

    /// Code redemande sur l'antenne ouverte : ce que fait le poste en attendant.
    pub fn show_session_code_waiting(&self) -> bool {
        self.is_open_session_code()
    }

    pub fn session_code_waiting(&self) -> &'static str {
        totp_guide::REVERIFY_WAITING
    }

    /// Infobulle de « Plus tard » : ce qui reste en attente, et comment y revenir.
    pub fn cancel_reconnect_tip(&self) -> &'static str {
        if self.session_code_only.get() {
            "Le code reste attendu : le bandeau en haut de l'écran permet de revenir ici. En attendant, ce poste regarde sans rien changer"
        } else {
            "La session reste expirée : le bandeau en haut de l'écran permet de revenir ici"
        }
    }

    /// « Retour » (au mot de passe), ou « Changer de compte » a la reprise ; absent sur l'antenne ouverte, ou « Plus tard » suffit.
    pub fn show_code_back(&self) -> bool {
        !self.is_open_session_code()
    }

    pub fn code_back_label(&self) -> &'static str {
        if self.step.get() == ConnectStep::SessionCode {
            "Changer de compte"
        } else {
            "Retour"
        }
    }

    /// Ce que « Rester connecté » change, ecrit sous la case.
    pub fn stay_signed_in_hint(&self) -> &'static str {
        if self.stay_signed_in.get() {
            "Ce poste se rouvrira sans mot de passe. Le code de votre téléphone reste demandé régulièrement. « Se déconnecter » l'oublie."
        } else {
            "Au prochain démarrage, le mot de passe sera redemandé. Sur un poste partagé, laissez décoché."
        }
    }

    /// Un des ecrans du second facteur : serveur et demonstration s'effacent.
    pub fn is_second_factor_step(&self) -> bool {
        self.step.get() != ConnectStep::Credentials
    }

    /// La demonstration se propose a l'ouverture du poste seulement.
    pub fn show_demo(&self) -> bool {
        !self.is_second_factor_step() && !self.is_reconnect()
    }

    /// On peut remettre la reconnexion a plus tard, sauf devant les codes de secours : ils ne se montrent qu'une fois.
    pub fn show_cancel_reconnect(&self) -> bool {
        self.is_reconnect() && self.step.get() != ConnectStep::RecoveryCodes
    }

    pub fn show_credentials(&self) -> bool {
        !self.is_authenticated.get() && self.step.get() == ConnectStep::Credentials
    }

    /// Le compte et l'aide des codes de secours.
    pub fn show_code_step(&self) -> bool {
        matches!(self.step.get(), ConnectStep::Code | ConnectStep::SessionCode)
    }

    pub fn show_enroll_step(&self) -> bool {
        self.step.get() == ConnectStep::Enroll
    }

    pub fn show_recovery_step(&self) -> bool {
        self.step.get() == ConnectStep::RecoveryCodes
    }

    /// Le champ du code et son bouton.
    pub fn show_code_entry(&self) -> bool {
        self.show_code_step() || self.show_enroll_step()
    }

    /// Cle groupee par quatre, plus facile a recopier ; les applis ignorent les espaces.
    pub fn enrollment_key(&self) -> String {
        let secret: Vec<char> = self.enrollment.get().map(|e| e.secret.chars().collect()).unwrap_or_default();
        let groups: Vec<String> = secret.chunks(4).map(|group| group.iter().collect()).collect();
        groups.join(" ")
    }

    pub fn qr_rows(&self) -> Option<Vec<String>> {
        self.enrollment.get().map(|e| e.qr_rows)
    }

    /// Pour reconnaitre la ligne dans l'appli.
    pub fn enrollment_account(&self) -> String {
        self.enrollment.get().map(|e| format!("Compte : {}", e.account)).unwrap_or_default()
    }

    pub fn second_factor_account(&self) -> String {
        format!("Compte : {}", self.username.get().trim())
    }

    // ---- choix de l'antenne

    pub fn stations(&self) -> &ObservableList<Rc<StationItem>> {
        &self.stations
    }

    pub fn shared_stations(&self) -> Stations {
        self.stations.clone()
    }

    pub fn has_stations(&self) -> bool {
        self.is_authenticated.get() && !self.stations.is_empty()
    }

    pub fn selected_mode(&self) -> Rc<ConnectModeOption> {
        let [remote, studio] = ConnectModeOption::all();
        if self.studio_local.get() { studio } else { remote }
    }

    pub fn set_selected_mode(&self, mode: Option<Rc<ConnectModeOption>>) {
        if let Some(mode) = mode {
            self.studio_local.set(mode.studio_local);
        }
    }

    pub fn connect_label(&self) -> String {
        let station = self.selected_station.get();
        station.map_or_else(
            || "Ouvrir l'antenne".to_owned(),
            |station| format!("Ouvrir l'antenne {}", station.code),
        )
    }

    /// Etat de la station choisie quand son antenne ne tourne pas sur le serveur.
    fn selected_state(&self) -> Option<(Rc<StationItem>, String)> {
        let station = self.selected_station.get()?;
        let state = station
            .state
            .clone()
            .filter(|state| !state.is_empty() && state != station_hosting_states::ON_AIR)?;
        Some((station, state))
    }

    /// On peut ouvrir quand meme une station dont l'antenne ne tourne pas : une phrase dit ce qui marche.
    pub fn show_selected_hosting(&self) -> bool {
        self.selected_state().is_some()
    }

    pub fn selected_hosting_text(&self) -> String {
        let Some((station, state)) = self.selected_state() else {
            return String::new();
        };
        format!(
            "L'antenne de {} est {} sur le serveur. Vous pouvez l'ouvrir : la Médiathèque, la Programmation et la préparation des voix fonctionnent ; \
             l'écran Antenne dira quand elle tourne.",
            station.code,
            station_hosting_text::words(Some(&state))
        )
    }

    /// Stations du compte dans l'ordre de ce poste : les stations rangees d'abord, une station inconnue ensuite, dans l'ordre du serveur.
    fn fill_stations(&self, from_server: Vec<StationSummaryDto>) {
        let order = self.config.read(|c| c.station_order.clone());
        let sorted = station_ordering::sort(from_server, |s| s.code.as_str(), &order);
        self.stations.replace_all(sorted.into_iter().map(StationItem::new));
    }

    fn find_station(&self, is: impl Fn(&StationSummaryDto) -> bool) -> Option<Rc<StationItem>> {
        self.stations.with(|list| list.iter().find(|s| is(s.dto())).cloned())
    }

    // ---- messages

    fn shows(&self, place: ConnectErrorPlace) -> bool {
        self.has_error.get() && self.error_place.get() == place
    }

    pub fn show_server_error(&self) -> bool {
        self.shows(ConnectErrorPlace::Server)
    }

    pub fn show_login_error(&self) -> bool {
        self.shows(ConnectErrorPlace::Credentials) && !self.is_authenticated.get()
    }

    pub fn show_antenna_error(&self) -> bool {
        self.shows(ConnectErrorPlace::Antenna)
    }

    pub fn show_code_error(&self) -> bool {
        self.shows(ConnectErrorPlace::SecondFactor)
    }

    /// Erreur sans champ precis, ou dont le champ n'est plus affiche.
    pub fn show_general_error(&self) -> bool {
        self.shows(ConnectErrorPlace::General) || (self.shows(ConnectErrorPlace::Credentials) && self.is_authenticated.get())
    }

    /// Information (pas une erreur) sous l'action ; vide en erreur.
    pub fn info_text(&self) -> String {
        if self.has_error.get() { String::new() } else { self.status.get() }
    }

    fn set_status(&self, text: impl Into<String>) {
        self.status.set(text);
        self.error_place.set(ConnectErrorPlace::General);
        self.has_error.set(false);
    }

    fn set_error(&self, text: impl Into<String>, place: ConnectErrorPlace) {
        self.status.set(text);
        self.error_place.set(place);
        self.has_error.set(true);
    }

    /// Erreur sans champ : la racine l'ecrit quand l'antenne n'a pas pu s'ouvrir.
    pub fn say_error(&self, text: String) {
        self.status.set(text);
        self.has_error.set(true);
    }

    // ---- pied et liaison

    /// Le nom du compte une fois connecte ; l'identifiant saisi avant.
    pub fn user_label(&self) -> String {
        self.user_changed.track();
        let user = self.api.borrow().as_ref().and_then(|api| api.user());
        user.map_or_else(|| self.username.get().trim().to_owned(), |user| user.display_name)
    }

    /// Version du contrat d'API (diagnostic) ; jamais ecrite a l'ecran.
    pub fn version(&self) -> String {
        contract_version::full()
    }

    pub fn app_version(&self) -> String {
        client_version::current()
    }

    /// La version du poste, puis celle du serveur une fois lue.
    pub fn version_line(&self) -> String {
        let info = self.server_info.get();
        let own = format!("Ce poste : version {}", self.app_version());
        if info.is_empty() { own } else { format!("{own} · {info}") }
    }

    fn address(&self) -> Option<Url> {
        Url::parse(self.server_url.get().trim()).ok()
    }

    /// L'adresse saisie est en https : REST et WebSocket chiffres.
    pub fn is_encrypted(&self) -> bool {
        self.address().is_some_and(|address| address.scheme() == "https")
    }

    pub fn transport_label(&self) -> &'static str {
        if self.is_encrypted() { "Chiffré" } else { "Non chiffré" }
    }

    /// Certificat enregistre et depuis quand, ou ce qui se passera en http.
    pub fn transport_detail(&self) -> String {
        self.config_changed.track();
        let Some(address) = self.address() else { return String::new() };
        if address.scheme() != "https" {
            return "http : le poste basculera en https à la connexion si le serveur le propose.".to_owned();
        }
        let (host, port) = (
            address.host_str().unwrap_or_default(),
            address.port_or_known_default().unwrap_or(443),
        );
        match self
            .config
            .read(|c| c.find_trusted_server(host, port).map(|trusted| trusted.first_seen_utc))
        {
            None => "https : le certificat du serveur sera enregistré au premier contact.".to_owned(),
            Some(seen) => format!(
                "https : certificat du serveur enregistré le {}.",
                to_local(seen).format("%d/%m/%Y %H:%M")
            ),
        }
    }

    /// Apres modification des parametres : l'adresse du serveur ou l'empreinte enregistree peuvent avoir change.
    pub fn refresh_from_config(&self) {
        let (server_url, air_mode) = self.config.read(|c| (c.server_url.clone(), c.air_mode.clone()));
        if !self.is_authenticated.get() {
            self.server_url.set(server_url);
        }
        self.studio_local.set(is_studio(&air_mode));
        self.config_changed.raise();
    }

    /// Ecrit les reglages. L'ecriture qui echoue n'empeche rien : la connexion est faite.
    fn save_config(&self) {
        let config = self.config.clone();
        write_to_disk(move || {
            if let Err(error) = config.save() {
                tracing::warn!("Réglages non enregistrés : {error}");
            }
        });
        self.config_changed.raise();
    }

    fn check_updates(&self) {
        if let Some(updates) = self.updates.get() {
            start(updates.check_now(None));
        }
    }

    /// Premier affichage de l'ecran, au lancement du poste : la reprise de la session gardee par « Rester connecté », une seule fois par ecran.
    pub fn start(&self) -> Answer<()> {
        let screen = self.this.upgrade().filter(|_| !self.started.replace(true));
        Box::pin(async move {
            if let Some(screen) = screen {
                screen.try_resume().await;
            }
        })
    }
}

fn is_studio(air_mode: &str) -> bool {
    text::eq_ignore_case(air_mode, "StudioLocal")
}

fn mode_name(studio_local: bool) -> String {
    if studio_local { "StudioLocal" } else { "Remote" }.to_owned()
}

/// Adresse du serveur sans barre finale, comme dans les reglages.
fn base_of(api: &ApiClient) -> String {
    api.base_address().as_str().trim_end_matches('/').to_owned()
}
