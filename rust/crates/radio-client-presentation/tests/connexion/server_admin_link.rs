//! « Administration du serveur… » : ouverte dans le navigateur a l'adresse de l'API suivie de « admin/ », pour l'administrateur connecte seulement, sinon grisee avec
//! sa raison ; certificat auto-signe annonce une fois.

use std::{cell::RefCell, rc::Rc};

use radio_client_presentation::view_models::ServerAdminLink;
use radio_contracts::{UserRole, legacy_roles};
use url::Url;

const PIN: &str = "AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89";
const SERVER: &str = "https://203.0.113.24:8443";

fn url(address: &str) -> Url {
    Url::parse(address).unwrap()
}

fn link(api: &str, role: UserRole, pin: Option<&str>, launch: impl Fn(&Url) -> Result<(), String> + 'static) -> ServerAdminLink {
    ServerAdminLink::new(&url(api), &legacy_roles::access(role, None, true), pin, Rc::new(launch))
}

#[test]
fn admin_address_is_the_api_address_followed_by_admin() {
    for (api, expected) in [
        ("https://203.0.113.24:8443", "https://203.0.113.24:8443/admin/"),
        ("https://203.0.113.24:8443/", "https://203.0.113.24:8443/admin/"),
        ("http://localhost:8080", "http://localhost:8080/admin/"),
        ("https://antenne.example.org/radio/", "https://antenne.example.org/radio/admin/"),
    ] {
        assert_eq!(ServerAdminLink::admin_address(&url(api)).as_str(), expected);
    }
}

#[test]
fn only_an_administrator_opens_it_and_the_browser_receives_the_admin_address() {
    let opened: Rc<RefCell<Vec<Url>>> = Rc::default();
    let browser = |opened: &Rc<RefCell<Vec<Url>>>| {
        let opened = opened.clone();
        move |address: &Url| {
            opened.borrow_mut().push(address.clone());
            Ok(())
        }
    };
    let admin = link(SERVER, UserRole::Admin, None, browser(&opened));
    assert!(admin.can_open());
    assert_eq!(admin.hint(), "");
    assert_eq!(
        admin.tool_tip(),
        "Ouvre l'administration du serveur dans le navigateur (sorties, Stereo Tool, comptes, réglages de la station) : https://203.0.113.24:8443/admin/"
    );
    assert_eq!(
        admin.open().unwrap(),
        "Administration du serveur ouverte dans le navigateur : https://203.0.113.24:8443/admin/"
    );
    assert_eq!(*opened.borrow(), [url("https://203.0.113.24:8443/admin/")]);

    for role in [UserRole::Programmer, UserRole::Host, UserRole::Observer] {
        let other = link(SERVER, role, Some(PIN), browser(&opened));
        assert!(!other.can_open(), "{role:?}");
        assert_eq!(other.hint(), "Administration du serveur : votre compte n'a rien à y régler.");
        assert_eq!(
            other.tool_tip(),
            "Administration du serveur (sorties, Stereo Tool, comptes, réglages de la station) : votre compte n'a rien à y régler."
        );
        assert!(other.open().is_err());
    }
    let offline = ServerAdminLink::offline();
    assert_eq!(
        (offline.is_connected(), offline.can_open(), offline.address_text()),
        (false, false, String::new())
    );
    assert_eq!(
        offline.hint(),
        "Administration du serveur : disponible une fois connecté au serveur."
    );
    assert!(offline.open().is_err());
    assert_eq!(opened.borrow().len(), 1, "rien n'est ouvert sans administrateur connecte");
}

#[test]
fn self_signed_certificate_is_announced_only_over_https_and_a_missing_browser_says_what_to_open() {
    let pinned = link(SERVER, UserRole::Admin, Some(PIN), |_| Ok(()));
    assert!(pinned.is_self_signed());
    assert_eq!(
        pinned.certificate_note(),
        "Certificat auto-signé : le navigateur avertit à la première visite ; acceptez-le s'il porte l'empreinte de Paramètres › Serveur."
    );
    assert!(pinned.tool_tip().ends_with(&format!("\n{}", pinned.certificate_note())));
    let known = link("https://radio.example.org", UserRole::Admin, None, |_| Ok(()));
    assert_eq!(known.certificate_note(), "", "certificat reconnu : rien a dire");
    let clear = link("http://localhost:8080", UserRole::Admin, Some(PIN), |_| Ok(()));
    assert!(!clear.is_self_signed(), "en http, pas de certificat");

    let broken = link(
        SERVER,
        UserRole::Admin,
        Some(PIN),
        |_| Err("Aucune application associée".to_owned()),
    );
    assert_eq!(
        broken.open().unwrap_err(),
        "Navigateur introuvable (Aucune application associée) : ouvrez https://203.0.113.24:8443/admin/ dans un navigateur."
    );
}
