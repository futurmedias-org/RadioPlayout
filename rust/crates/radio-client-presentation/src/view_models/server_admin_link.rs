use std::{fmt, rc::Rc};

use radio_contracts::{AccountAccess, perm};
use radio_ui::bindable;
use url::Url;

/// Ouvre une adresse, ou dit pourquoi elle ne s'ouvre pas.
pub type Launch = Rc<dyn Fn(&Url) -> Result<(), String>>;

/// Entree « Administration du serveur… » : les reglages de la station vivent dans l'administration web, a l'adresse de l'API suivie de « admin/ ». Le poste
/// l'ouvre dans le navigateur. Desactivee, elle dit pourquoi.
#[derive(Clone)]
pub struct ServerAdminLink {
    address: Option<Url>,
    pub is_admin: bool,
    pinned_fingerprint: Option<String>,
    launch: Launch,
}

bindable!(record ServerAdminLink {
    is_admin, fn label, fn is_connected, fn can_open, fn is_self_signed, fn address_text, fn hint, fn certificate_note, fn tool_tip, fn pinned_fingerprint,
});

impl PartialEq for ServerAdminLink {
    fn eq(&self, other: &Self) -> bool {
        self.address == other.address && self.is_admin == other.is_admin && self.pinned_fingerprint == other.pinned_fingerprint
    }
}

impl fmt::Debug for ServerAdminLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ServerAdminLink({})", self.address_text())
    }
}

impl ServerAdminLink {
    pub const LABEL: &str = "Administration du serveur…";
    /// Ce qu'on y regle, ecrit dans les infobulles.
    pub const SCOPE: &str = "sorties, Stereo Tool, comptes, réglages de la station";

    /// Poste non relie a un serveur : entree desactivee.
    pub fn offline() -> Self {
        Self {
            address: None,
            is_admin: false,
            pinned_fingerprint: None,
            launch: Rc::new(|_| Ok(())),
        }
    }

    /// `pinned_fingerprint` : empreinte du certificat auto-signe retenu pour ce serveur, `None` s'il est reconnu ou en http.
    pub fn new(api_base: &Url, access: &AccountAccess, pinned_fingerprint: Option<&str>, launch: Launch) -> Self {
        let is_https = api_base.scheme() == "https";
        let pinned = pinned_fingerprint.map(str::trim).filter(|f| is_https && !f.is_empty());
        Self {
            address: Some(Self::admin_address(api_base)),
            is_admin: perm::opens_administration(access),
            pinned_fingerprint: pinned.map(str::to_owned),
            launch,
        }
    }

    /// « https://serveur:8443/admin/ ».
    pub fn admin_address(api_base: &Url) -> Url {
        let mut address = api_base.clone();
        address.set_query(None);
        address.set_fragment(None);
        let path = format!("{}/admin/", api_base.path().trim_end_matches('/'));
        address.set_path(&path);
        address
    }

    pub fn label(&self) -> &'static str {
        Self::LABEL
    }

    pub fn address(&self) -> Option<&Url> {
        self.address.as_ref()
    }

    pub fn is_connected(&self) -> bool {
        self.address.is_some()
    }

    /// Poste connecte, avec un compte qui a de quoi faire dans l'administration.
    pub fn can_open(&self) -> bool {
        self.is_connected() && self.is_admin
    }

    pub fn pinned_fingerprint(&self) -> Option<String> {
        self.pinned_fingerprint.clone()
    }

    pub fn is_self_signed(&self) -> bool {
        self.pinned_fingerprint.is_some()
    }

    pub fn address_text(&self) -> String {
        self.address.as_ref().map(Url::to_string).unwrap_or_default()
    }

    /// Pourquoi l'entree est desactivee ; vide quand elle est active.
    pub fn hint(&self) -> &'static str {
        match (self.can_open(), self.is_connected()) {
            (true, _) => "",
            (false, true) => "Administration du serveur : votre compte n'a rien à y régler.",
            (false, false) => "Administration du serveur : disponible une fois connecté au serveur.",
        }
    }

    pub fn certificate_note(&self) -> &'static str {
        if self.is_self_signed() {
            "Certificat auto-signé : le navigateur avertit à la première visite ; acceptez-le s'il porte l'empreinte de Paramètres › Serveur."
        } else {
            ""
        }
    }

    pub fn tool_tip(&self) -> String {
        let scope = Self::SCOPE;
        if self.can_open() {
            let note = if self.is_self_signed() {
                format!("\n{}", self.certificate_note())
            } else {
                String::new()
            };
            format!(
                "Ouvre l'administration du serveur dans le navigateur ({scope}) : {}{note}",
                self.address_text()
            )
        } else if self.is_connected() {
            format!("Administration du serveur ({scope}) : votre compte n'a rien à y régler.")
        } else {
            format!("Administration du serveur ({scope}) : disponible une fois connecté au serveur.")
        }
    }

    /// Ouvre l'administration dans le navigateur. Rend la phrase a ecrire : la reussite, ou ce qu'il faut faire.
    pub fn open(&self) -> Result<String, String> {
        let Some(address) = self.address.as_ref().filter(|_| self.can_open()) else {
            return Err(self.hint().to_owned());
        };
        match (self.launch)(address) {
            Ok(()) => Ok(format!(
                "Administration du serveur ouverte dans le navigateur : {}",
                self.address_text()
            )),
            Err(why) => Err(format!(
                "Navigateur introuvable ({why}) : ouvrez {} dans un navigateur.",
                self.address_text()
            )),
        }
    }
}
