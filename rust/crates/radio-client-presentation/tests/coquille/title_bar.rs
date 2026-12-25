//! Barre de titre d'un poste relie : les stations du compte avec leur etat ecrit, rangees dans l'ordre de ce poste, enregistre dans client.json ; la premiere ouvre
//! le poste quand il n'a pas de derniere station.

use std::{cell::Cell, rc::Rc};

use radio_client_core::{ClientConfig, SharedConfig};
use radio_client_presentation::{
    abstractions::flush_disk,
    messaging::AlertKind,
    services::answered,
    shell::{AntennaSwitcherViewModel, Severity, StationChip, StationIndicator},
    view_models::{ConnectOptions, ConnectViewModel},
};
use radio_contracts::{
    DateTime, LoginResponse, ServerInfoDto, StationSummaryDto, UserRole, contract_version,
    station_hosting_states::{ERROR, ON_AIR, STARTING, STOPPED},
};

use crate::{
    fake_api::{self, FakeApi, ok},
    harness::{DemoPost, LiveOptions, LiveShell, Scratch, station, wait_until},
    support::{can, run},
};

fn three() -> Vec<StationSummaryDto> {
    vec![
        station("DEMO", "Radio Démo", ON_AIR),
        station("ROCK", "Radio Rock", ON_AIR),
        station("JAZZ", "Radio Jazz", STOPPED),
    ]
}

fn many() -> Vec<StationSummaryDto> {
    let mut stations = three();
    stations.extend([
        station("CLASSIQUE", "Radio Classique", ON_AIR),
        station("NEWS", "Radio Info", ERROR),
        station("KIDS", "Radio Kids", STARTING),
        station("LOUNGE", "Radio Lounge", ON_AIR),
        StationSummaryDto {
            state: None,
            ..station("ELECTRO", "Radio Electro", ON_AIR)
        },
        station("FOLK", "Radio Folk", ON_AIR),
    ]);
    stations
}

/// La coquille reliee a DEMO, avec ces stations au compte.
fn live(post: &DemoPost, stations: Vec<StationSummaryDto>) -> LiveShell {
    post.live(LiveOptions {
        stations,
        role: Some(UserRole::Admin),
        code: Some("DEMO"),
        ..LiveOptions::default()
    })
}

fn antenna(rig: &LiveShell) -> Rc<AntennaSwitcherViewModel> {
    rig.shell.antenna().unwrap()
}

fn codes(chips: &[Rc<StationChip>]) -> Vec<String> {
    chips.iter().map(|chip| chip.code()).collect()
}

fn order(rig: &LiveShell) -> Vec<String> {
    codes(&antenna(rig).all())
}

fn chip(rig: &LiveShell, code: &str) -> Rc<StationChip> {
    antenna(rig).all().into_iter().find(|chip| chip.code() == code).unwrap()
}

fn set_order(config: &SharedConfig, codes: &[&str]) {
    config.update(|c| c.station_order = codes.iter().map(|code| (*code).to_owned()).collect());
}

fn kept(config: &SharedConfig) -> Vec<String> {
    config.read(|c| c.station_order.clone())
}

// ---- ranger

#[test]
fn first_left_and_right_reorder_the_bar_and_are_saved_on_this_poste() {
    let post = DemoPost::new();
    let rig = live(&post, three());
    assert_eq!(order(&rig), ["DEMO", "ROCK", "JAZZ"]);

    run(&chip(&rig, "JAZZ").move_first);
    assert_eq!(order(&rig), ["JAZZ", "DEMO", "ROCK"]);
    assert!(!can(&chip(&rig, "JAZZ").move_first), "deja la premiere");
    assert!(!can(&chip(&rig, "JAZZ").move_earlier));
    assert!(!can(&chip(&rig, "ROCK").move_later), "deja la derniere");

    run(&chip(&rig, "DEMO").move_later);
    assert_eq!(order(&rig), ["JAZZ", "ROCK", "DEMO"]);
    run(&chip(&rig, "ROCK").move_earlier);
    assert_eq!(order(&rig), ["ROCK", "JAZZ", "DEMO"]);
    assert_eq!(antenna(&rig).all().iter().map(|c| c.position.get()).collect::<Vec<_>>(), [1, 2, 3]);

    assert_eq!(kept(&post.config), ["ROCK", "JAZZ", "DEMO"]);
    flush_disk();
    let file = ClientConfig::load(Some(&post.data_dir.join("client.json")));
    assert_eq!(
        file.station_order,
        ["ROCK", "JAZZ", "DEMO"],
        "client.json est reecrit tout de suite"
    );
    assert!(rig.switches.borrow().is_empty(), "ranger ne change pas d'antenne");
}

#[test]
fn a_saved_order_applies_with_new_stations_last_and_absent_ones_kept() {
    let post = DemoPost::new();
    set_order(&post.config, &["JAZZ", "GONE", "DEMO"]);
    let mut stations = three();
    stations.push(station("NEW", "Radio Nouvelle", ON_AIR));
    let rig = live(&post, stations);

    assert_eq!(order(&rig), ["JAZZ", "DEMO", "ROCK", "NEW"]);
    run(&chip(&rig, "NEW").move_first);
    assert_eq!(kept(&post.config), ["NEW", "JAZZ", "DEMO", "ROCK", "GONE"]);
}

/// Connexion par le mot de passe a un serveur simule qui donne ces stations.
fn logged_in(config: &SharedConfig, stations: &[StationSummaryDto]) -> Rc<ConnectViewModel> {
    config.update(|c| c.server_url = "https://serveur.exemple:8443".to_owned());
    let stations = stations.to_vec();
    let server = FakeApi::new(move |_, path, _| match path {
        "/api/version" => ok(&ServerInfoDto {
            version: "test".to_owned(),
            contract: contract_version::full(),
            ..ServerInfoDto::default()
        }),
        "/api/auth/login" => ok(&LoginResponse {
            token: "a.b.c".to_owned(),
            expires_utc: DateTime::utc_now().add_ms(12 * 3_600_000),
            user: fake_api::user(UserRole::Host),
            stations: stations.clone(),
            server_contract: contract_version::full(),
            server_version: "test".to_owned(),
            ..LoginResponse::default()
        }),
        _ => None,
    });
    let options = ConnectOptions {
        api_factory: Some(Rc::new(move |_| server.client(None))),
        ..ConnectOptions::default()
    };
    let connect = ConnectViewModel::new(config, options);
    connect.username.set("julie");
    connect.password.set("secret");
    run(&connect.login_command);
    wait_until("la connexion", || !connect.login_command.is_running());
    assert!(!connect.has_error.get(), "{}", connect.status.get());
    connect
}

#[test]
fn after_a_restart_the_connect_screen_lists_the_order_and_proposes_the_first_without_a_last_station() {
    let scratch = Scratch::new();
    {
        let post = DemoPost::open(crate::harness::PostOptions {
            data_dir: Some(scratch.dir().to_owned()),
            ..Default::default()
        });
        run(&chip(&live(&post, three()), "JAZZ").move_first);
        flush_disk();
    }

    // Le poste redemarre : le serveur donne toujours ses stations dans son ordre, plus une nouvelle.
    let mut server = three();
    server.push(station("NEW", "Radio Nouvelle", ON_AIR));
    let config = SharedConfig::load(Some(&scratch.dir().join("client.json")));
    assert_eq!(kept(&config), ["JAZZ", "DEMO", "ROCK"]);
    let selected = |connect: &ConnectViewModel| connect.selected_station.get().unwrap().code.clone();
    let connect = logged_in(&config, &server);
    let listed: Vec<_> = connect.stations().to_vec().iter().map(|s| s.code.clone()).collect();
    assert_eq!(listed, ["JAZZ", "DEMO", "ROCK", "NEW"]);
    assert_eq!(selected(&connect), "JAZZ", "pas de derniere station : la premiere de l'ordre");

    for (last, proposed) in [("ROCK", "ROCK"), ("RETIREE", "JAZZ")] {
        config.update(|c| c.last_station = Some(last.to_owned()));
        assert_eq!(selected(&logged_in(&config, &server)), proposed, "derniere station : {last}");
    }
}

// ---- etat de chaque station

#[test]
fn each_station_says_its_state_in_words_never_by_colour_only() {
    let post = DemoPost::new();
    let mut stations = three();
    stations.extend([
        StationSummaryDto {
            state_reason: Some("démarrage en échec".to_owned()),
            ..station("NEWS", "Radio Info", ERROR)
        },
        station("KIDS", "Radio Kids", STARTING),
        StationSummaryDto {
            state: None,
            ..station("OLD", "Ancien serveur", ON_AIR)
        },
    ]);
    let rig = live(&post, stations);
    let main = post.main();

    let open = chip(&rig, "DEMO");
    assert!(open.is_ok());
    assert_eq!(open.state_label(), "À L'ANTENNE · AUTO");
    assert!(
        open.tip().contains("l'antenne ouverte sur ce poste") && open.tip().contains("À l'antenne en AUTO"),
        "{}",
        open.tip()
    );
    assert_eq!(open.accessible_name(), "DEMO, À L'ANTENNE · AUTO, ouverte sur ce poste");

    let on_air = StationIndicator {
        severity: Some(Severity::Ok),
        hollow: false,
        label: "À L'ANTENNE".to_owned(),
        words: "à l'antenne sur le serveur".to_owned(),
    };
    assert_eq!(chip(&rig, "ROCK").indicator(), on_air);
    assert!(chip(&rig, "JAZZ").is_hollow(), "arretee : un anneau, pas un point");
    assert_eq!(chip(&rig, "JAZZ").state_label(), "ARRÊTÉE");
    assert!(chip(&rig, "NEWS").is_error());
    assert!(chip(&rig, "NEWS").tip().contains("en erreur sur le serveur : démarrage en échec"));
    assert!(chip(&rig, "KIDS").is_info());
    assert!(chip(&rig, "KIDS").is_hollow());
    assert!(chip(&rig, "OLD").is_unknown());
    assert_eq!(chip(&rig, "OLD").state_label(), "ÉTAT INCONNU");

    // La station ouverte suit le poste : pause, silence, antenne arretee, liaison perdue.
    main.is_paused.set(true);
    assert_eq!(open.state_label(), "EN PAUSE · AUTO");
    assert!(open.is_warning());
    main.is_paused.set(false);
    main.set_alert(AlertKind::Silence, "SILENCE", true);
    assert_eq!(open.state_label(), "SILENCE");
    assert!(open.is_error());
    main.set_alert(AlertKind::Silence, "SILENCE", false);
    main.air_hosting_state.set(Some(STOPPED.to_owned()));
    assert_eq!(open.state_label(), "ARRÊTÉE");
    assert!(open.is_hollow());
    main.air_hosting_state.set(None);
    main.server_connected.set(false);
    assert_eq!(open.state_label(), "SERVEUR PERDU");
    main.server_connected.set(true);
    assert_eq!(open.state_label(), "À L'ANTENNE · AUTO");
}

#[test]
fn the_station_list_is_read_again_and_keeps_this_poste_s_order() {
    let post = DemoPost::new();
    set_order(&post.config, &["JAZZ", "DEMO", "ROCK"]);
    let fresh = vec![
        station("DEMO", "Radio Démo", ON_AIR),
        station("JAZZ", "Radio Jazz", ON_AIR),
        station("NEW", "Radio Nouvelle", STARTING),
    ];
    let reads = Rc::new(Cell::new(0));
    let count = reads.clone();
    let rig = post.live(LiveOptions {
        stations: three(),
        role: Some(UserRole::Admin),
        code: Some("DEMO"),
        read_stations: Some(Rc::new(move || {
            count.set(count.get() + 1);
            answered(Ok(fresh.clone()))
        })),
        ..LiveOptions::default()
    });
    assert_eq!(order(&rig), ["JAZZ", "DEMO", "ROCK"]);
    let jazz = chip(&rig, "JAZZ");
    assert!(jazz.is_hollow(), "arretee a la connexion");

    // Toutes les 30 s : JAZZ tourne de nouveau, ROCK a quitte le compte, NEW arrive (a la fin : elle n'est pas rangee).
    post.clock.advance_to(AntennaSwitcherViewModel::STATIONS_REFRESH, post.now());
    post.tick(3);
    assert_eq!(reads.get(), 1);
    assert_eq!(order(&rig), ["JAZZ", "DEMO", "NEW"]);
    let all = antenna(&rig).all();
    assert_eq!(all[0], jazz, "la meme station reste le meme objet : rien ne clignote");
    assert!(jazz.is_ok());
    assert!(all[2].is_info());
}

// ---- glisser, cliquer, menu

#[test]
fn dragging_a_station_sideways_shows_a_marker_and_drops_it_there_without_switching() {
    let post = DemoPost::new();
    let rig = live(&post, three());
    let bar = antenna(&rig);

    let (jazz, demo) = (chip(&rig, "JAZZ"), chip(&rig, "DEMO"));
    assert!(bar.would_move(&jazz, &demo, false), "un repere s'affiche avant la premiere");
    assert!(bar.move_beside(&jazz, &demo, false));
    assert_eq!(order(&rig), ["JAZZ", "DEMO", "ROCK"]);
    assert_eq!(kept(&post.config), ["JAZZ", "DEMO", "ROCK"]);

    // Apres la derniere : moitie droite de la derniere station.
    assert!(bar.move_beside(&jazz, &chip(&rig, "ROCK"), true));
    assert_eq!(order(&rig), ["DEMO", "ROCK", "JAZZ"]);
    assert!(
        rig.switches.borrow().is_empty(),
        "un glisser ne clique pas : on reste sur l'antenne ouverte"
    );
}

#[test]
fn a_click_still_switches_and_a_drop_in_place_changes_nothing() {
    let post = DemoPost::new();
    let rig = live(&post, three());
    let rock = chip(&rig, "ROCK");

    run(&rock.open);
    post.tick(3);
    assert_eq!(rig.switches.take(), [("ROCK".to_owned(), false)]);

    // Lacher ROCK juste avant JAZZ (sa voisine de droite) : sa place ne change pas, aucun repere, rien d'enregistre.
    let (bar, jazz) = (antenna(&rig), chip(&rig, "JAZZ"));
    assert!(!bar.would_move(&rock, &jazz, false));
    assert!(!bar.move_beside(&rock, &jazz, false));
    assert_eq!(order(&rig), ["DEMO", "ROCK", "JAZZ"]);
    assert!(rig.switches.borrow().is_empty());
    assert!(kept(&post.config).is_empty(), "rien n'a bouge, rien n'est range");
}

#[test]
fn the_context_menu_puts_first_shifts_and_opens_the_order_in_settings() {
    let post = DemoPost::new();
    let rig = live(&post, three());
    run(&chip(&rig, "JAZZ").move_first);
    assert_eq!(order(&rig), ["JAZZ", "DEMO", "ROCK"]);

    run(&chip(&rig, "JAZZ").open_order_settings);
    assert_eq!(rig.shell.current_screen().unwrap().base().key, "parametres");
    let palette = &rig.shell.palette;
    palette.query.set("ordre des stations");
    assert!(palette.results.to_vec().iter().any(|c| c.title == "Changer l'ordre des stations"));
}

#[test]
fn the_more_list_names_the_other_stations_with_their_state_and_closes_on_a_choice() {
    let post = DemoPost::new();
    let rig = live(&post, many());
    let bar = antenna(&rig);
    assert!(bar.has_overflow());
    assert_eq!(codes(&bar.chips()), ["DEMO", "ROCK", "JAZZ", "CLASSIQUE"]);
    let rest = bar.overflow();
    assert_eq!(codes(&rest), ["NEWS", "KIDS", "LOUNGE", "ELECTRO", "FOLK"]);
    assert_eq!(bar.overflow_label(), "+5");
    assert_eq!(bar.overflow_tip(), "5 autres stations : NEWS, KIDS, LOUNGE, ELECTRO, FOLK");
    assert_eq!(
        (rest[0].name(), rest[0].state_label()),
        ("Radio Info".to_owned(), "EN ERREUR".to_owned()),
        "l'etat s'ecrit a cote du point"
    );

    run(&rest[0].open);
    post.tick(3);
    assert_eq!(rig.switches.take(), [("NEWS".to_owned(), false)]);
}

/// La part du modele : la place visible change, la station ouverte reste visible et aucune ne se perd.
#[test]
fn nothing_overflows_or_overlaps_and_every_station_is_reachable() {
    let post = DemoPost::new();
    for stations in [three(), many()] {
        let count = stations.len();
        let rig = live(&post, stations);
        let bar = antenna(&rig);
        // La station ouverte n'est pas la premiere : elle prend la derniere place visible.
        run(&chip(&rig, "DEMO").move_later);
        run(&chip(&rig, "DEMO").move_later);
        for limit in 0..=count as i32 + 1 {
            bar.visible_limit.set(limit);
            let shown = bar.chips();
            assert!(shown.iter().any(|c| c.is_current), "{limit}");
            assert_eq!(shown.len(), (limit.max(1) as usize).min(count));
            assert_eq!(
                shown.len() + bar.overflow().len(),
                count,
                "chaque station est dans la barre ou derriere « +N »"
            );
            assert_eq!(bar.has_overflow(), shown.len() < count);
        }
        set_order(&post.config, &[]);
    }
}
