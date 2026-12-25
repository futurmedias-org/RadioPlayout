//! Hebergement des stations (contrat 1.15) a l'ecran : l'etat de chaque antenne dans la liste de connexion, la puce et l'etat vide d'un poste relie dont l'antenne
//! ne tourne pas sur le serveur, le lien vers la page Stations de l'administration.

use radio_client_presentation::{services::station_hosting_text, shell::Severity};
use radio_contracts::{
    StationSummaryDto, UserRole,
    station_hosting_states::{ERROR, ON_AIR, STARTING, STOPPED},
};

use super::{
    harness::{DemoPost, LiveOptions, LiveShell, Scratch, station},
    site::{Server, press, run},
    station_not_hosted::Hosted,
};

#[test]
fn the_connect_screen_shows_the_state_of_each_antenna_and_explains_a_stopped_one() {
    let server = Server::new(Hosted(vec![
        ("RADIO", ON_AIR, None),
        ("AUTRE", STARTING, None),
        (
            "TEST-1",
            STOPPED,
            Some("hors de la liste des stations de ce serveur (RADIO_STATIONS=RADIO,AUTRE)"),
        ),
        ("TEST-2", ERROR, Some("démarrage en échec : aucune sortie audio")),
    ]));
    let scratch = Scratch::new();
    let config = scratch.config();
    config.update(|c| {
        c.server_url = "https://serveur.exemple:8443".to_owned();
        c.last_station = Some("TEST-1".to_owned());
    });
    let vm = server.screen(&config, None);
    vm.username.set("admin");
    vm.password.set("secret");
    run(&vm.login_command);
    assert!(!vm.has_error.get(), "{}", vm.status.get());

    let stations = vm.stations().to_vec();
    let pills: Vec<_> = stations
        .iter()
        .map(|s| station_hosting_text::pill(s.dto().state.as_deref()))
        .collect();
    assert_eq!(pills, ["À L'ANTENNE", "DÉMARRAGE", "ARRÊTÉE", "EN ERREUR"]);
    assert_eq!(
        stations[3].dto().state_reason.as_deref(),
        Some("démarrage en échec : aucune sortie audio")
    );
    assert!(vm.show_selected_hosting(), "TEST-1 est choisie et arretee");
    assert!(
        vm.selected_hosting_text()
            .starts_with("L'antenne de TEST-1 est arrêtée sur le serveur")
    );
    assert_eq!(vm.connect_label(), "Ouvrir l'antenne TEST-1");
}

/// Le poste de demonstration presente comme relie a la station TEST-1.
fn live(post: &DemoPost, role: UserRole) -> LiveShell {
    let live = post.live(LiveOptions {
        role: Some(role),
        code: Some("TEST-1"),
        stations: vec![StationSummaryDto {
            hosted: Some(false),
            ..station("TEST-1", "Radio Test", STOPPED)
        }],
        ..LiveOptions::default()
    });
    post.main().server_encrypted.set(Some(true));
    live
}

#[test]
fn a_stopped_antenna_shows_its_state_in_the_bars_and_an_empty_state_on_the_antenna_screen() {
    let post = DemoPost::new();
    let shell = live(&post, UserRole::Admin).shell;
    let (main, screen) = (post.main(), shell.antenne.clone());
    main.air_hosting_reason.set(Some("station désactivée".to_owned()));
    main.air_hosting_state.set(Some(STOPPED.to_owned()));
    post.tick(10);

    // Barre de titre et bande d'etat : l'etat de la station, pas une panne.
    assert_eq!(shell.connection_label(), "ANTENNE ARRÊTÉE");
    assert_eq!(shell.connection_icon_key(), "Icon.circle-stop");
    assert!(shell.connection_detail().contains("station désactivée"));
    let labels: Vec<_> = shell.status.chips().iter().map(|chip| chip.label.to_string()).collect();
    for shown in ["ANTENNE ARRÊTÉE", "BASE OK"] {
        assert!(labels.iter().any(|label| label == shown), "{labels:?}");
    }
    assert!(
        !labels.iter().any(|label| label == "SERVEUR PERDU" || label == "BASE PERDUE"),
        "{labels:?}"
    );
    assert_eq!(shell.status.summary_text(), "1 ALERTE TECHNIQUE");

    // Ecran Antenne : l'etat vide a la place de la playlist et des decks, avec le lien vers la page Stations.
    assert!(screen.show_air_not_hosted());
    assert_eq!(screen.air_not_hosted_title(), "Antenne arrêtée sur le serveur");
    assert_eq!(
        screen.air_not_hosted_message(),
        "L'antenne de TEST-1 ne tourne pas sur le serveur : station désactivée. Elle démarre depuis l'administration (Stations)."
    );
    assert!(screen.can_open_server_admin(), "administrateur relie");
    press(&screen.open_administration_command);
    let opened: Vec<_> = post.browser.0.borrow().iter().map(ToString::to_string).collect();
    assert_eq!(opened, ["https://serveur.exemple:8443/admin/stations"]);

    // Raison d'une erreur de demarrage, en rouge-rose ; puis l'antenne tourne : l'ecran revient tel quel.
    main.air_hosting_reason
        .set(Some("démarrage en échec : aucune sortie audio".to_owned()));
    main.air_hosting_state.set(Some(ERROR.to_owned()));
    post.tick(5);
    assert_eq!(shell.connection_label(), "ANTENNE EN ERREUR");
    assert_eq!(shell.connection_severity(), Severity::Error);
    assert_eq!(
        shell.status.chips().iter().find(|chip| chip.key == "server").unwrap().severity,
        Severity::Error
    );
    assert_eq!(
        screen.air_not_hosted_message(),
        "L'antenne de TEST-1 n'a pas pu démarrer sur le serveur : démarrage en échec : aucune sortie audio. Un nouvel essai se demande depuis \
         l'administration (Stations)."
    );

    main.air_hosting_state.set(None);
    main.air_hosting_reason.set(None);
    post.tick(5);
    assert!(!screen.show_air_not_hosted());
    assert_eq!(shell.connection_label(), "SERVEUR OK · CHIFFRÉ");
}

#[test]
fn an_animator_sees_the_state_without_the_administration_link() {
    let post = DemoPost::new();
    let shell = live(&post, UserRole::Host).shell;
    post.main().air_hosting_state.set(Some(STARTING.to_owned()));
    post.tick(10);

    assert_eq!(shell.connection_label(), "ANTENNE EN DÉMARRAGE");
    assert_eq!(
        shell.antenne.air_not_hosted_message(),
        "L'antenne de TEST-1 démarre sur le serveur. Ce poste s'y branche tout seul dès qu'elle tourne."
    );
    assert!(!shell.antenne.can_open_server_admin(), "reserve aux administrateurs");
}
