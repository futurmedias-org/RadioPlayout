use std::{
    cell::Cell,
    fmt,
    rc::{Rc, Weak},
    time::Duration,
};

use radio_contracts::StationSummaryDto;
use radio_ui::{
    bindable,
    model::{Observable, ToValue, delay},
    value::Value,
};

use super::ShellViewModel;
use crate::{
    abstractions::{Answer, start},
    session::StationSession,
    view_models::{ConnectViewModel, ConnectionResult},
};

/// Ce que montre la fenetre.
#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Connect(Rc<ConnectViewModel>),
    Shell(Rc<ShellViewModel>),
}

impl ToValue for Page {
    fn to_value(&self) -> Value {
        match self {
            Self::Connect(screen) => screen.to_value(),
            Self::Shell(shell) => shell.to_value(),
        }
    }
}

pub type OpenDemo = Rc<dyn Fn() -> Answer<Result<Rc<ShellViewModel>, String>>>;
pub type OpenLive = Rc<dyn Fn(ConnectionResult) -> Answer<Result<Rc<ShellViewModel>, String>>>;

/// Racine de la fenetre : l'ecran de connexion, puis la coquille une fois une antenne ouverte. La construction d'une antenne (audio, liaison, magasins) est
/// donnee par la racine de composition.
pub struct RootViewModel {
    this: Weak<Self>,
    open_demo: OpenDemo,
    open_live: OpenLive,
    pub connect: Rc<ConnectViewModel>,
    pub page: Observable<Page>,
    /// Temps laisse au fondu local apres avoir rendu l'antenne au serveur, avant de liberer le moteur.
    pub air_release_fade: Cell<Duration>,
}

bindable!(RootViewModel { connect, fn page, fn shell, fn is_connecting });

impl fmt::Debug for RootViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RootViewModel({:?})", self.page.get())
    }
}

impl RootViewModel {
    pub fn new(connect: Rc<ConnectViewModel>, open_demo: OpenDemo, open_live: OpenLive) -> Rc<Self> {
        let root = Rc::new_cyclic(|this| Self {
            this: this.clone(),
            open_demo,
            open_live,
            page: Observable::new(Page::Connect(connect.clone())),
            connect,
            air_release_fade: Cell::new(Duration::from_secs(2)),
        });
        root.connect.demo_requested.on(&root.this, |root, ()| {
            if let Some(root) = root.this.upgrade() {
                start(async move { root.open_demo().await });
            }
        });
        root.connect.connected.on(&root.this, |root, result| {
            if let Some(root) = root.this.upgrade() {
                let result = result.clone();
                start(async move { root.open_live(result).await });
            }
        });
        root
    }

    pub fn page(&self) -> Page {
        self.page.get()
    }

    pub fn shell(&self) -> Option<Rc<ShellViewModel>> {
        self.page.with(|page| match page {
            Page::Shell(shell) => Some(shell.clone()),
            Page::Connect(_) => None,
        })
    }

    pub fn is_connecting(&self) -> bool {
        self.shell().is_none()
    }

    /// Ouvre l'antenne de demonstration (bouton « Mode démonstration », `--demo`).
    pub async fn open_demo(&self) {
        match (self.open_demo)().await {
            Ok(shell) => {
                self.page.set(Page::Shell(shell));
            }
            Err(error) => self.connect.say_error(format!("Démonstration impossible : {error}")),
        }
    }

    async fn open_live(&self, result: ConnectionResult) {
        match (self.open_live)(result).await {
            Ok(shell) => {
                self.page.set(Page::Shell(shell));
            }
            Err(error) => {
                self.connect.say_error(format!("Impossible d'ouvrir l'antenne : {error}"));
                // Apres un changement d'antenne, l'ancienne session n'existe plus.
                self.page.set(Page::Connect(self.connect.clone()));
            }
        }
    }

    /// Change d'antenne sans repasser par l'ecran de connexion. La nouvelle session se prepare d'abord : si le serveur refuse, l'antenne ouverte n'a pas bouge
    /// et le refus est rendu. Ensuite seulement l'ancienne se ferme et la nouvelle s'ouvre.
    pub async fn switch(&self, station: &StationSummaryDto, studio_local: bool) -> Option<String> {
        let Some(current) = self.shell() else {
            return Some("Aucune antenne ouverte sur ce poste.".to_owned());
        };
        let target = match self.connect.prepare_switch(station, studio_local).await {
            Ok(target) => target,
            Err(refused) => return Some(refused),
        };
        self.close_session(&current.session, false).await;
        self.open_live(target).await;
        None
    }

    /// « Se déconnecter », confirme par l'operateur : les carts s'arretent, l'antenne tenue en studio local est rendue au serveur, la session se termine pendant
    /// que son client est encore la, puis tout se libere et l'ecran de connexion revient. En telecommande, le serveur continue : rien ne s'entend.
    pub async fn logout(&self) {
        let Some(current) = self.shell() else { return };
        let held_air = current.session.holds_air();
        self.close_session(&current.session, true).await;
        let status = if held_air {
            "Déconnecté : le serveur a repris l'antenne et la continue. Entrez votre mot de passe pour rouvrir une session."
        } else {
            "Déconnecté : le serveur continue l'antenne. Entrez votre mot de passe pour rouvrir une session."
        };
        self.connect.signed_out(status).await;
        self.page.set(Page::Connect(self.connect.clone()));
    }

    /// Une etape qui echoue n'empeche pas les suivantes.
    async fn close_session(&self, session: &StationSession, end_on_server: bool) {
        session.cartwall.stop_all_command.execute(&Value::Null);
        if let Some(release) = session.server.release_air.as_ref().filter(|_| session.holds_air()) {
            if let Err(error) = release().await {
                tracing::warn!("Antenne non rendue au serveur : {error}");
            }
            delay(self.air_release_fade.get()).await;
        }
        if let Some(end) = session.server.end_server_session.as_ref().filter(|_| end_on_server)
            && let Err(error) = end().await
        {
            tracing::warn!("Session non terminée sur le serveur : {error}");
        }
        session.dispose().await;
    }
}
