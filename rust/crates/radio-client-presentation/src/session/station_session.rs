use std::{cell::RefCell, fmt, rc::Rc, sync::Arc};

use radio_client_core::{
    Result, aircheck_store::AircheckStore, cue_store::CueStore, log_store::LogStore, media_store::MediaStore,
    voice_track_store::VoiceTrackStore,
};
use radio_contracts::{AccountAccess, DateTime, PermissionScope, ServerInfoDto, perm, permission_catalog};
use radio_ui::model::Observable;
use url::Url;

use super::StationStudio;
use crate::{
    abstractions::{Answer, LocalEvent},
    services::{PflPlayer, ServerTrigger, StationSync},
    view_models::{CartwallViewModel, ConnectViewModel, ListenVolumesViewModel, MainViewModel},
};

/// Qui est connecte, et a quelle station.
#[derive(Debug, Clone)]
pub struct SessionIdentity {
    /// Antenne simulee sur ce poste, sans serveur (« Mode démonstration », toujours ecrit dans la coquille).
    pub is_demo: bool,
    pub station_id: i32,
    pub station_code: String,
    pub user_name: String,
    pub access: AccountAccess,
    /// Adresse de l'API ; `None` en demonstration.
    pub api_base: Option<Url>,
}

/// Magasins d'une antenne ouverte.
pub struct SessionStores {
    /// Marqueurs des lignes de la playlist (cle : le media de la ligne, sinon la ligne).
    pub cues: Arc<dyn CueStore>,
    pub media: Arc<dyn MediaStore>,
    pub log: Arc<dyn LogStore>,
    pub voice_tracks: Arc<dyn VoiceTrackStore>,
    pub airchecks: Arc<dyn AircheckStore>,
}

/// Ce que seule une antenne reliee a un serveur sait faire. Tout est absent en demonstration.
#[derive(Default)]
pub struct ServerLinks {
    /// Rend l'antenne au serveur (fondu local, verrou libere). Fermer la session sans cet appel laisserait le bail expirer : plusieurs secondes de blanc.
    pub release_air: Option<Rc<dyn Fn() -> Answer<Result<()>>>>,
    /// Ecran de reconnexion sur le client de cette antenne : la session et l'audio continuent pendant ce temps.
    pub reconnect: Option<Rc<dyn Fn() -> Rc<ConnectViewModel>>>,
    /// Ecran du code du telephone redemande sur cette session : meme volet, l'antenne continue.
    pub enter_code: Option<Rc<dyn Fn() -> Rc<ConnectViewModel>>>,
    /// Le code du telephone est du maintenant (echeance passee, ou geste refuse pour cette raison).
    pub is_code_due: Option<Rc<dyn Fn(DateTime) -> bool>>,
    /// Echeance du code, pour prevenir un peu avant.
    pub code_due_utc: Option<Rc<dyn Fn() -> Option<DateTime>>>,
    /// Intervalle du code redemande, en minutes.
    pub code_minutes: Option<Rc<dyn Fn() -> Option<i32>>>,
    /// « Se déconnecter » : termine la session sur le serveur, avant que le client ne soit libere.
    pub end_server_session: Option<Rc<dyn Fn() -> Answer<Result<()>>>>,
    /// Version du serveur relie (« À propos »).
    pub server_info: Option<Rc<dyn Fn() -> Answer<Result<ServerInfoDto>>>>,
    /// Declencheur REST d'une regle de console (« fader-3 »). Rend rien ou le refus.
    pub server_trigger: Option<ServerTrigger>,
}

type Closing = Box<dyn FnOnce() -> Answer<()>>;

/// Une antenne ouverte dans le poste, demonstration ou serveur : le ViewModel d'antenne, le cartwall, les magasins et qui est connecte. La coquille et les
/// ecrans ne lisent que cet objet ; la racine de composition le construit et le libere a la fermeture.
pub struct StationSession {
    pub main: Rc<MainViewModel>,
    pub cartwall: Rc<CartwallViewModel>,
    pub cues: Arc<dyn CueStore>,
    pub media: Arc<dyn MediaStore>,
    pub log: Arc<dyn LogStore>,
    pub voice_tracks: Arc<dyn VoiceTrackStore>,
    pub airchecks: Arc<dyn AircheckStore>,
    pub is_demo: bool,
    pub station_id: i32,
    pub station_code: String,
    pub user_name: String,
    pub api_base: Option<Url>,
    pub server: ServerLinks,
    /// Domaines modifies ailleurs ; rien en demonstration.
    pub sync: StationSync,
    access: Observable<AccountAccess>,
    /// Les droits du compte viennent de changer. Le poste continue, y compris a l'antenne.
    pub access_changed: LocalEvent<()>,
    media_cues: RefCell<Option<Arc<dyn CueStore>>>,
    media_pfl: RefCell<Option<Rc<dyn PflPlayer>>>,
    studio: RefCell<Option<Rc<StationStudio>>>,
    listening: RefCell<Option<Rc<ListenVolumesViewModel>>>,
    holds_air: RefCell<Option<Rc<dyn Fn() -> bool>>>,
    owned: RefCell<Vec<Closing>>,
}

impl fmt::Debug for StationSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StationSession({}, {})", self.station_code, self.user_name)
    }
}

impl StationSession {
    pub fn new(
        main: Rc<MainViewModel>,
        cartwall: Rc<CartwallViewModel>,
        stores: SessionStores,
        identity: SessionIdentity,
        server: ServerLinks,
    ) -> Rc<Self> {
        Rc::new(Self {
            main,
            cartwall,
            cues: stores.cues,
            media: stores.media,
            log: stores.log,
            voice_tracks: stores.voice_tracks,
            airchecks: stores.airchecks,
            is_demo: identity.is_demo,
            station_id: identity.station_id,
            station_code: identity.station_code,
            user_name: identity.user_name,
            api_base: identity.api_base,
            server,
            sync: StationSync::default(),
            access: Observable::new(identity.access),
            access_changed: LocalEvent::new(),
            media_cues: RefCell::default(),
            media_pfl: RefCell::default(),
            studio: RefCell::default(),
            listening: RefCell::default(),
            holds_air: RefCell::default(),
            owned: RefCell::default(),
        })
    }

    /// Marqueurs indexes par media (editeur de cue ouvert depuis la mediatheque). Relie a un serveur : le meme magasin que `cues` ; en demonstration, un
    /// magasin a part (les lignes de la playlist n'y sont pas des medias).
    pub fn media_cues(&self) -> Arc<dyn CueStore> {
        self.media_cues.borrow().clone().unwrap_or_else(|| self.cues.clone())
    }

    pub fn set_media_cues(&self, cues: Arc<dyn CueStore>) {
        self.media_cues.replace(Some(cues));
    }

    /// Pre-ecoute des lignes de la mediatheque ; par defaut celle de la playlist.
    pub fn media_pfl(&self) -> Option<Rc<dyn PflPlayer>> {
        self.media_pfl.borrow().clone().or_else(|| self.main.pfl())
    }

    pub fn set_media_pfl(&self, pfl: Rc<dyn PflPlayer>) {
        self.media_pfl.replace(Some(pfl));
    }

    /// Outils d'ecoute et de prise des editeurs ; `None` : editeurs sans son.
    pub fn studio(&self) -> Option<Rc<StationStudio>> {
        self.studio.borrow().clone()
    }

    pub fn set_studio(&self, studio: StationStudio) {
        self.studio.replace(Some(Rc::new(studio)));
    }

    /// Volumes d'ecoute vus des ecrans ; poses par la coquille, qui connait la configuration du poste.
    pub fn listening(&self) -> Option<Rc<ListenVolumesViewModel>> {
        self.listening.borrow().clone()
    }

    pub fn set_listening(&self, listening: Rc<ListenVolumesViewModel>) {
        self.listening.replace(Some(listening));
    }

    /// Droits du compte, tenus a jour par le serveur. Ils reglent les boutons ; le serveur reste seul juge.
    pub fn access(&self) -> AccountAccess {
        self.access.get()
    }

    pub fn update_access(&self, access: AccountAccess) {
        if self.access.with(|old| same_rights(old, &access)) {
            return;
        }
        self.access.set(access);
        self.access_changed.raise(&());
    }

    /// Le compte a ce droit : sur cette station, ou pour tout le serveur s'il s'agit d'un droit de tout le serveur.
    pub fn can(&self, permission: &str) -> bool {
        let of_server = permission_catalog::find(permission).is_some_and(|p| p.scope == PermissionScope::Server);
        let station = (!of_server).then_some(self.station_code.as_str());
        self.access.with(|access| access.can(permission, station))
    }

    /// Ce poste tient l'antenne en studio local ; faux en demonstration et en telecommande.
    pub fn holds_air(&self) -> bool {
        let holds = self.holds_air.borrow().clone();
        holds.is_some_and(|holds| holds())
    }

    pub fn set_holds_air(&self, holds: impl Fn() -> bool + 'static) {
        self.holds_air.replace(Some(Rc::new(holds)));
    }

    /// Le compte a de quoi faire dans l'administration web.
    pub fn can_open_admin(&self) -> bool {
        self.access.with(perm::opens_administration)
    }

    pub fn can_edit_media(&self) -> bool {
        self.can(perm::MEDIATHEQUE_MODIFIER)
    }

    /// Nom du compte, et la mention du drapeau s'il l'a.
    pub fn user_label(&self) -> String {
        if self.access.with(|access| access.is_super_admin) {
            format!("{} · super administrateur", self.user_name)
        } else {
            self.user_name.clone()
        }
    }

    /// A faire a la fermeture de la session, dans l'ordre inverse des ajouts.
    pub fn own(&self, close: impl FnOnce() -> Answer<()> + 'static) {
        self.owned.borrow_mut().push(Box::new(close));
    }

    /// Garde `resource` jusqu'a la fermeture de la session.
    pub fn keep(&self, resource: impl Sized + 'static) {
        self.own(move || {
            drop(resource);
            Box::pin(std::future::ready(()))
        });
    }

    pub async fn dispose(&self) {
        if let Some(studio) = self.studio() {
            studio.dispose();
        }
        while let Some(close) = { self.owned.borrow_mut().pop() } {
            close().await;
        }
    }
}

/// Memes droits, quel que soit l'ordre des regles.
fn same_rights(a: &AccountAccess, b: &AccountAccess) -> bool {
    let fingerprint = |access: &AccountAccess| {
        let mut rules: Vec<_> = access.rules.iter().map(permission_catalog::rule_text).collect();
        rules.sort_unstable();
        (access.is_enabled, access.is_super_admin, rules)
    };
    fingerprint(a) == fingerprint(b)
}
