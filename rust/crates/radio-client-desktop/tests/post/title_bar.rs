//! Barre de titre d'un poste relie : ranger les stations a la souris, passer sur une autre d'un clic, « +N », et rien qui deborde.

use std::{cell::RefCell, rc::Rc};

use radio_client_desktop::views::shell::station_strip::count;
use radio_client_presentation::{
    services::answered,
    session::{ServerLinks, SessionIdentity, SessionStores, StationSession},
    shell::{AntennaSwitchOptions, AntennaSwitcherViewModel, Page, ShellOptions, ShellViewModel, StationChip},
    view_models::{StationItem, Stations},
};
use radio_contracts::{
    StationSummaryDto, UserRole, legacy_roles,
    station_hosting_states::{ERROR, ON_AIR, STOPPED},
};
use radio_ui::{tree::ElementId, value::Point};
use url::Url;

use crate::harness::{Post, screen};

fn station(code: &str, state: &str) -> StationSummaryDto {
    StationSummaryDto {
        id: code.bytes().map(i32::from).sum(),
        code: code.to_owned(),
        name: format!("Radio {code}"),
        time_zone: "Europe/Paris".to_owned(),
        is_enabled: true,
        hosted: Some(true),
        state: Some(state.to_owned()),
        ..StationSummaryDto::default()
    }
}

fn three() -> Vec<StationSummaryDto> {
    vec![station("DEMO", ON_AIR), station("ROCK", ON_AIR), station("JAZZ", STOPPED)]
}

fn many() -> Vec<StationSummaryDto> {
    let mut stations = three();
    stations.push(station("NEWS", ERROR));
    stations.extend(["CLASSIQUE", "KIDS", "LOUNGE", "ELECTRO", "FOLK"].map(|code| station(code, ON_AIR)));
    stations
}

/// Le poste en demonstration dont la coquille se croit reliee a DEMO, avec ces stations au compte.
struct Rig {
    post: Post,
    shell: Rc<ShellViewModel>,
    antenna: Rc<AntennaSwitcherViewModel>,
    switches: Rc<RefCell<Vec<String>>>,
}

impl Rig {
    fn open(stations: Vec<StationSummaryDto>, width: i32, height: i32) -> Self {
        let post = Post::demo_in(Rc::default(), vec![screen(0, width, height)]);
        post.window().move_to(0, 0, f64::from(width), f64::from(height));
        let demo = post.shell().session.clone();
        let stores = SessionStores {
            cues: demo.cues.clone(),
            media: demo.media.clone(),
            log: demo.log.clone(),
            voice_tracks: demo.voice_tracks.clone(),
            airchecks: demo.airchecks.clone(),
        };
        let identity = SessionIdentity {
            is_demo: false,
            station_id: demo.station_id,
            station_code: "DEMO".to_owned(),
            user_name: "julie".to_owned(),
            access: legacy_roles::access(UserRole::Admin, None, true),
            api_base: Some(Url::parse("https://serveur.exemple:8443").unwrap()),
        };
        let session = StationSession::new(demo.main.clone(), demo.cartwall.clone(), stores, identity, ServerLinks::default());
        let listed: Stations = Rc::default();
        listed.extend(stations.into_iter().map(StationItem::new));
        let switches: Rc<RefCell<Vec<String>>> = Rc::default();
        let asked = switches.clone();
        let antenna = AntennaSwitchOptions {
            stations: listed,
            switch_to: Rc::new(move |station, _| {
                asked.borrow_mut().push(station.code);
                answered(None)
            }),
            sign_out: Some(Rc::new(|| answered(()))),
            read_stations: None,
        };
        let host = &post.host;
        let shell = ShellViewModel::new(
            session,
            post.clock.clone(),
            host.toasts.clone(),
            host.dialogs.clone(),
            post.browser.clone(),
            None,
            ShellOptions {
                antenna: Some(antenna),
                ..ShellOptions::new(host.config.clone(), host.data_dir().to_owned())
            },
        );
        host.root.page.set(Page::Shell(shell.clone()));
        post.tick(5);
        let antenna = shell.antenna().unwrap();
        Self {
            post,
            shell,
            antenna,
            switches,
        }
    }

    fn codes(&self) -> Vec<String> {
        self.antenna.all().to_vec().iter().map(|chip| chip.code()).collect()
    }

    fn chip(&self, code: &str) -> Rc<StationChip> {
        self.antenna.all().to_vec().into_iter().find(|chip| chip.code() == code).unwrap()
    }

    fn button(&self, code: &str) -> ElementId {
        let window = self.post.window();
        window.row(window.named("StationChips"), &self.chip(code))
    }

    /// Glisse une station sur une autre, a cette fraction de sa largeur, sans lacher.
    fn drag(&self, from: &str, to: &str, x: f64) -> Point {
        let window = self.post.window();
        let (from, to) = (window.at(self.button(from), 0.5, 0.5), window.at(self.button(to), x, 0.5));
        window.press(from);
        window.move_mouse(Point::new(from.x + if to.x > from.x { 12.0 } else { -12.0 }, from.y));
        window.move_mouse(to);
        self.post.tick(2);
        to
    }

    fn is_dragging(&self, code: &str) -> bool {
        self.post.window().within(self.button(code), "dragging").is_some()
    }
}

#[test]
fn the_bar_shows_what_fits_and_always_the_open_station() {
    let same = [60.0; 4];
    assert_eq!(count(&same, Some(0), 300.0, 40.0, 2.0), 4, "tout tient");
    assert_eq!(count(&same, Some(0), 200.0, 40.0, 2.0), 2, "deux stations, puis « +2 »");
    assert_eq!(
        count(&same, Some(3), 200.0, 40.0, 2.0),
        2,
        "la station ouverte prend la derniere place visible"
    );
    assert_eq!(
        count(&[60.0, 60.0, 200.0], Some(2), 200.0, 40.0, 2.0),
        1,
        "une station ouverte large : elle seule"
    );
    assert_eq!(count(&same, Some(0), 10.0, 40.0, 2.0), 1, "jamais moins que la station ouverte");
}

#[test]
fn a_dragged_station_drops_at_the_mark_without_switching() {
    let rig = Rig::open(three(), 1600, 900);
    let window = rig.post.window();
    // Sous le seuil, un clic reste un clic.
    let at = window.at(rig.button("JAZZ"), 0.5, 0.5);
    window.press(at);
    window.move_mouse(Point::new(at.x - 4.0, at.y));
    assert!(!rig.is_dragging("JAZZ"));
    window.key("Escape");
    window.release(Point::new(0.0, 0.0));

    let to = rig.drag("JAZZ", "DEMO", 0.2);
    assert!(rig.is_dragging("JAZZ"));
    window.release(to);
    rig.post.tick(3);
    assert_eq!(rig.codes(), ["JAZZ", "DEMO", "ROCK"]);
    assert!(rig.switches.borrow().is_empty(), "un glisser ne clique pas");
    assert!(!rig.is_dragging("JAZZ"));
    assert_eq!(rig.post.scratch.read().station_order, ["JAZZ", "DEMO", "ROCK"]);
    // Moitie droite de la derniere : apres elle.
    let to = rig.drag("JAZZ", "ROCK", 0.9);
    window.release(to);
    rig.post.tick(3);
    assert_eq!(rig.codes(), ["DEMO", "ROCK", "JAZZ"]);
}

#[test]
fn a_click_switches_and_a_drop_in_place_or_escape_changes_nothing() {
    let rig = Rig::open(three(), 1600, 900);
    let window = rig.post.window();
    window.click(rig.button("ROCK"));
    rig.post.tick(3);
    assert_eq!(rig.switches.take(), ["ROCK"]);
    let to = rig.drag("ROCK", "JAZZ", 0.1);
    window.release(to);
    rig.post.tick(3);
    let to = rig.drag("JAZZ", "DEMO", 0.1);
    window.key("Escape");
    window.release(to);
    rig.post.tick(3);
    assert_eq!(rig.codes(), ["DEMO", "ROCK", "JAZZ"]);
    assert!(rig.switches.borrow().is_empty());
    assert!(rig.post.scratch.read().station_order.is_empty(), "rien n'a bougé, rien n'est rangé");
}

#[test]
fn the_context_menu_puts_a_station_first() {
    let rig = Rig::open(three(), 1600, 900);
    let window = rig.post.window();
    window.right_click(rig.button("JAZZ"));
    rig.post.tick(3);
    let texts = window.popup_texts();
    for entry in ["Mettre en premier", "Décaler à gauche", "Décaler à droite", "Ordre des stations…"] {
        assert!(texts.iter().any(|text| text == entry), "{entry} : {texts:?}");
    }
    window.click_popup_text("Mettre en premier");
    rig.post.tick(3);
    assert_eq!(rig.codes(), ["JAZZ", "DEMO", "ROCK"]);
    assert!(window.popup_texts().is_empty());
}

#[test]
fn the_more_list_names_the_others_with_their_state_and_closes_on_a_choice() {
    let rig = Rig::open(many(), 1280, 720);
    let window = rig.post.window();
    assert!(rig.antenna.has_overflow());
    window.click(window.named("StationMore"));
    rig.post.tick(4);
    let texts = window.popup_texts();
    // Les stations repliees dependent de la largeur de la date du jour, a droite de la barre.
    let others = rig.antenna.overflow().to_vec();
    for chip in &others {
        assert!(texts.contains(&chip.code()) && texts.contains(&chip.state_label()), "{texts:?}");
    }
    let chosen = others[0].code();
    window.click_popup_text(&chosen);
    rig.post.tick(4);
    assert_eq!(*rig.switches.borrow(), [chosen]);
    assert!(window.popup_texts().is_empty(), "la liste se ferme sur un choix");
}

#[test]
fn nothing_overflows_or_overlaps_and_every_station_is_reachable() {
    for (width, height) in [(1280, 720), (1600, 900), (1920, 1080)] {
        for stations in [vec![station("DEMO", ON_AIR)], three(), many()] {
            let (total, place) = (stations.len(), format!("{} station(s), {width} px", stations.len()));
            let rig = Rig::open(stations, width, height);
            let window = rig.post.window();
            for key in ["antenne", "cartoucheur"] {
                rig.shell.navigate(key);
                rig.post.tick(4);
                let place = format!("{place}, {key}");
                let tree = window.tree.borrow();
                let names = [
                    "IdentityBlock",
                    "StationSwitcher",
                    "AntennaGroup",
                    "OnAirStrip",
                    "ToolsGroup",
                    "ConnectionGroup",
                    "ClockGroup",
                    "SignOutButton",
                ];
                let mut groups: Vec<_> = names
                    .iter()
                    .filter_map(|name| {
                        let id = tree.find_name(tree.root()?, name).or_else(|| window.find(name))?;
                        tree.is_effectively_visible(id).then(|| (*name, tree.window_bounds(id)))
                    })
                    .collect();
                groups.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
                assert!(groups.len() >= 5, "{groups:?}");
                for pair in groups.windows(2) {
                    let ((left, a), (right, b)) = (&pair[0], &pair[1]);
                    assert!(b.x >= a.x + a.width - 0.5, "{place} : {right} chevauche {left}");
                }
                let (name, last) = groups.last().unwrap();
                assert!(last.x + last.width <= f64::from(width) + 0.5, "{place} : {name} sort de la barre");
                if key == "cartoucheur" {
                    assert!(
                        groups.iter().any(|(name, _)| *name == "OnAirStrip"),
                        "{place} : le rappel de l'antenne a sa place"
                    );
                }
                if total == 3 && (width >= 1600 || key == "antenne") {
                    assert!(!rig.antenna.has_overflow(), "{place}");
                }
                if total > 1 {
                    assert!(rig.antenna.chips().iter().any(|chip| chip.is_current), "{place}");
                    assert_eq!(rig.antenna.chips().len() + rig.antenna.overflow().len(), total, "{place}");
                }
            }
            drop(window);
            rig.post.assert_views_are_whole();
        }
    }
}
