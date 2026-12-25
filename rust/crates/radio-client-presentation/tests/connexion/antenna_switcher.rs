//! Changer de station et de mode depuis la barre de titre : un clic suffit en telecommande, tout geste qui touche l'antenne se confirme, on ne quitte jamais une
//! antenne avec le micro ouvert. Et la reouverture elle-meme : la nouvelle session se prepare avant que l'ancienne ne se ferme, un refus du serveur ne change rien.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use radio_client_core::api::transport::HttpResponse;
use radio_client_presentation::{
    services::{ConfirmRequest, ManualUiClock, SessionUiClock, UiClock, answered},
    session::{ServerLinks, SessionIdentity, SessionStores, StationSession},
    shell::{AntennaSwitcherViewModel, OpenLive, Page, RootViewModel, ShellOptions, ShellViewModel, StationChip},
    view_models::ConnectViewModel,
};
use radio_contracts::{StationSummaryDto, UserRole, legacy_roles, station_hosting_states::ON_AIR};
use radio_ui::model::{Command, Dispatcher};
use url::Url;

use super::{
    fake_api::{Answer, bare, user},
    harness::{DemoPost, LiveOptions, LiveShell, ms, station, wait, wait_until},
    site::{Ask, Server, Site, press, run, web},
};

fn three() -> Vec<StationSummaryDto> {
    vec![
        station("RADIO", "Radio", ON_AIR),
        station("ROCK", "Radio Rock", ON_AIR),
        station("JAZZ", "Radio Jazz", "stopped"),
    ]
}

fn live(post: &DemoPost, stations: Vec<StationSummaryDto>, role: UserRole) -> (LiveShell, Rc<AntennaSwitcherViewModel>) {
    let live = post.live(LiveOptions {
        stations,
        role: Some(role),
        ..LiveOptions::default()
    });
    let antenna = live.shell.antenna().unwrap();
    (live, antenna)
}

fn chip(antenna: &AntennaSwitcherViewModel, code: &str) -> Rc<StationChip> {
    antenna.all().into_iter().find(|chip| chip.code() == code).unwrap()
}

/// Un geste qui se confirme : rend ce qu'il demandait.
#[track_caller]
fn asked(post: &DemoPost, command: &Command, confirm: bool) -> ConfirmRequest {
    press(command);
    wait_until("une question", || post.dialogs.current.get().is_some());
    let request = post.dialogs.current.get().unwrap().request.clone();
    post.answer(confirm);
    wait_until("la fin du geste", || !command.is_running());
    request
}

fn calls(live: &LiveShell) -> Vec<(String, bool)> {
    live.switches.take()
}

fn to(code: &str, studio_local: bool) -> Vec<(String, bool)> {
    vec![(code.to_owned(), studio_local)]
}

#[test]
fn in_remote_one_click_changes_station_without_any_question() {
    let post = DemoPost::new();
    let (live, antenna) = live(&post, three(), UserRole::Host);
    let chips = antenna.chips();
    let codes: Vec<_> = chips.iter().map(|chip| (chip.code(), chip.is_current)).collect();
    assert_eq!(
        codes,
        [("RADIO".to_owned(), true), ("ROCK".to_owned(), false), ("JAZZ".to_owned(), false)]
    );

    run(&chips[0].open);
    assert_eq!(calls(&live), [], "la station ouverte : rien a faire");

    run(&chips[1].open);
    assert!(post.dialogs.current.get().is_none(), "rien ne change a l'antenne, aucune question");
    assert_eq!(calls(&live), to("ROCK", false));
}

#[test]
fn a_single_station_shows_no_choice_and_the_mode_stays_available() {
    let post = DemoPost::new();
    let (_live, antenna) = live(&post, vec![station("RADIO", "Radio", ON_AIR)], UserRole::Host);
    assert!(!antenna.has_choice());
    assert!(antenna.can_choose_mode());
}

#[test]
fn demo_has_neither_stations_nor_mode() {
    assert!(DemoPost::new().shell.antenna().is_none());
}

#[test]
fn taking_the_air_is_confirmed_and_opens_the_same_station_in_studio_local() {
    let post = DemoPost::new();
    let (live, antenna) = live(&post, three(), UserRole::Host);
    asked(&post, &antenna.use_studio_command, false);
    assert_eq!(calls(&live), [], "« Rester en télécommande »");

    let request = asked(&post, &antenna.use_studio_command, true);
    assert!(request.question.contains("Prendre l'antenne de RADIO"), "{}", request.question);
    assert_eq!(calls(&live), to("RADIO", true));
}

#[test]
fn giving_the_air_back_is_confirmed_and_leaving_a_held_station_always_opens_in_remote() {
    let post = DemoPost::new();
    let (live, antenna) = live(&post, three(), UserRole::Host);
    live.session.set_holds_air(|| true);
    post.tick(40); // la barre relit l'etat chaque seconde
    assert!(antenna.is_studio_local.get());

    let release = asked(&post, &antenna.use_remote_command, true);
    assert_eq!(release.verb, "Rendre l'antenne");
    assert_eq!(calls(&live), to("RADIO", false));

    let rock = chip(&antenna, "ROCK");
    let leave = asked(&post, &rock.open, false);
    assert!(
        leave.detail.contains("télécommande"),
        "aucune antenne n'est jamais prise sans l'avoir demandé"
    );
    assert_eq!(calls(&live), [], "« Rester à l'antenne »");

    asked(&post, &rock.open, true);
    assert_eq!(calls(&live), to("ROCK", false));
}

#[test]
fn an_open_microphone_blocks_any_change_of_antenna() {
    let post = DemoPost::new();
    let (live, antenna) = live(&post, three(), UserRole::Host);
    post.main().is_mic_open.set(true);
    let said = asked(&post, &chip(&antenna, "ROCK").open, true);
    assert!(said.question.contains("Micro ouvert"));
    assert_eq!(calls(&live), [], "le geste couperait ce qui part à l'antenne");
}

#[test]
fn an_observer_stays_in_remote() {
    let post = DemoPost::new();
    let (_live, antenna) = live(&post, three(), UserRole::Observer);
    assert!(!antenna.can_choose_mode());
    assert_eq!(antenna.chips().len(), 3, "changer de station reste possible");
}

#[test]
fn a_refusal_from_the_server_is_said_and_nothing_changes() {
    let post = DemoPost::new();
    let (live, antenna) = live(&post, three(), UserRole::Host);
    let refusal = "La session a expiré : reconnectez-vous.";
    live.refusal.replace(Some(refusal.to_owned()));
    run(&chip(&antenna, "ROCK").open);
    let toasts = post.toasts.items().to_vec();
    assert!(
        toasts
            .iter()
            .any(|t| t.message == "Antenne inchangée" && t.detail.as_deref() == Some(refusal))
    );
    assert_eq!(post.root.shell(), Some(live.shell));
}

#[test]
fn beyond_a_few_stations_the_open_one_stays_visible_and_a_list_gives_them_all() {
    let post = DemoPost::new();
    let many = ["A1", "B2", "C3", "D4", "E5", "F6", "G7", "H8", "I9", "RADIO"].map(|code| station(code, &format!("Radio {code}"), ON_AIR));
    let (live, antenna) = live(&post, many.to_vec(), UserRole::Host);
    let shown = antenna.chips();
    assert!(shown.len() < many.len());
    assert!(shown.iter().any(|chip| chip.is_current), "la station ouverte reste allumée");
    assert!(antenna.has_overflow());
    assert_eq!(antenna.overflow_label(), format!("+{}", many.len() - shown.len()));

    let hidden = antenna.overflow().into_iter().find(|chip| !chip.is_current).unwrap();
    run(&hidden.open);
    assert_eq!(calls(&live), to(&hidden.code(), false));
}

#[test]
fn the_palette_offers_the_stations_and_the_mode() {
    let post = DemoPost::new();
    let (live, _antenna) = live(&post, three(), UserRole::Host);
    live.shell.palette.query.set("passer");
    let titles: Vec<_> = live
        .shell
        .palette
        .results
        .to_vec()
        .iter()
        .map(|command| command.title.clone())
        .collect();
    let offers = |title: &str| titles.iter().any(|t| t == title);
    assert!(
        offers("Passer sur la station Radio Rock") && offers("Passer en studio local"),
        "{titles:?}"
    );
    assert!(!offers("Passer sur la station Radio"), "elle est déjà ouverte");
}

// ------------------------------------------------------------------ la reouverture

/// `Some` : le compte et ses stations ; `None` : la session n'est plus reconnue.
struct Account(Option<Vec<StationSummaryDto>>);

impl Site for Account {
    fn answer(&mut self, ask: &Ask) -> Option<Answer> {
        match (&self.0, ask.path()) {
            (Some(stations), "/api/auth/me") => {
                let me = format!(r#"{{"user":{},"stations":{}}}"#, web(&user(UserRole::Host)), web(stations));
                Some(Ok(HttpResponse::json(200, me)))
            }
            (Some(_), _) => None,
            (None, _) => bare(401),
        }
    }
}

fn connect(post: &DemoPost, account: Option<Vec<StationSummaryDto>>) -> (Arc<Server<Account>>, Rc<ConnectViewModel>) {
    post.config.update(|c| {
        c.server_url = "https://serveur.exemple:8443".to_owned();
        c.session_token = Some("jeton".to_owned());
    });
    let server = Server::new(Account(account));
    let screen = server.screen(&post.config, None);
    (server, screen)
}

/// Une antenne ouverte dont on compte les fermetures ; `links` : elle tient l'antenne.
fn shell_on(post: &DemoPost, links: Option<ServerLinks>) -> (Rc<ShellViewModel>, Rc<Cell<u32>>) {
    let demo = &post.session;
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
        station_code: "RADIO".to_owned(),
        user_name: "julie".to_owned(),
        access: legacy_roles::access(UserRole::Host, None, true),
        api_base: Some(Url::parse("https://serveur.exemple:8443").unwrap()),
    };
    let holds_air = links.is_some();
    let session = StationSession::new(
        demo.main.clone(),
        demo.cartwall.clone(),
        stores,
        identity,
        links.unwrap_or_default(),
    );
    session.set_holds_air(move || holds_air);
    let closed = Rc::new(Cell::new(0));
    let count = closed.clone();
    session.own(move || {
        count.set(count.get() + 1);
        answered(())
    });
    let shell = ShellViewModel::new(
        session,
        post.clock.clone(),
        post.toasts.clone(),
        post.dialogs.clone(),
        post.browser.clone(),
        None,
        ShellOptions::new(post.config.clone(), post.data_dir.clone()),
    );
    (shell, closed)
}

/// Une antenne tenue par ce poste, qui note le moment ou elle est rendue.
fn held(released: impl Fn() + 'static) -> ServerLinks {
    ServerLinks {
        release_air: Some(Rc::new(move || {
            released();
            answered(Ok(()))
        })),
        ..ServerLinks::default()
    }
}

fn root(connect: Rc<ConnectViewModel>, shell: &Rc<ShellViewModel>, open: OpenLive) -> Rc<RootViewModel> {
    let demo = shell.clone();
    let root = RootViewModel::new(connect, Rc::new(move || answered(Ok(demo.clone()))), open);
    root.page.set(Page::Shell(shell.clone()));
    root.air_release_fade.set(Duration::ZERO);
    root
}

fn nothing_opens() -> OpenLive {
    Rc::new(|_| panic!("rien ne s'ouvre"))
}

fn switch(root: &Rc<RootViewModel>, station: StationSummaryDto, studio_local: bool) -> Option<String> {
    let root = root.clone();
    wait(async move { root.switch(&station, studio_local).await })
}

#[test]
fn the_new_session_is_prepared_first_then_the_old_one_gives_the_air_back_and_closes() {
    let post = DemoPost::new();
    let (server, connect) = connect(&post, Some(three()));
    let order = Rc::new(RefCell::new(Vec::new()));
    let (steps, asked) = (order.clone(), server.clone());
    let (old, closed) = shell_on(
        &post,
        Some(held(move || {
            assert!(!asked.asks().is_empty(), "la nouvelle session se prepare d'abord");
            steps.borrow_mut().push("rendu");
        })),
    );
    let (new, _) = shell_on(&post, None);
    let opened = Rc::new(RefCell::new(None));
    let (steps, old_closed, store, next) = (order.clone(), closed.clone(), opened.clone(), new.clone());
    let root = root(
        connect,
        &old,
        Rc::new(move |result| {
            steps.borrow_mut().push("ouverture");
            assert_eq!(old_closed.get(), 1, "l'ancienne session est fermee avant que la nouvelle s'ouvre");
            store.replace(Some((result.station.code.clone(), result.studio_local)));
            answered(Ok(next.clone()))
        }),
    );

    assert_eq!(switch(&root, three().remove(1), false), None);

    assert_eq!(*order.borrow(), ["rendu", "ouverture"]);
    assert_eq!(root.shell(), Some(new));
    assert_eq!(opened.take(), Some(("ROCK".to_owned(), false)));
    assert_eq!(post.config.read(|c| c.last_station.clone()).as_deref(), Some("ROCK"));
}

#[test]
fn a_refused_session_leaves_the_open_antenna_untouched() {
    let post = DemoPost::new();
    let (_server, connect) = connect(&post, None);
    let released = Rc::new(Cell::new(false));
    let told = released.clone();
    let (shell, closed) = shell_on(&post, Some(held(move || told.set(true))));
    let root = root(connect, &shell, nothing_opens());

    let refusal = switch(&root, three().remove(1), false).unwrap();

    assert!(refusal.contains("reconnectez-vous"), "{refusal}");
    assert_eq!(root.shell(), Some(shell));
    assert_eq!(closed.get(), 0);
    assert!(!released.get(), "l'antenne de ce poste continue");
}

#[test]
fn a_station_removed_from_the_account_is_refused_before_touching_anything() {
    let post = DemoPost::new();
    let (_server, connect) = connect(&post, Some(three()));
    let (shell, closed) = shell_on(&post, None);
    let root = root(connect, &shell, nothing_opens());
    let refusal = switch(&root, station("AUTRE", "Autre", ON_AIR), false).unwrap();
    assert!(refusal.contains("n'est plus autorisée"), "{refusal}");
    assert_eq!(closed.get(), 0);
}

#[test]
fn if_the_new_antenna_fails_to_open_the_connect_screen_says_why() {
    let post = DemoPost::new();
    let (_server, connect) = connect(&post, Some(three()));
    let (shell, closed) = shell_on(&post, None);
    let root = root(connect.clone(), &shell, Rc::new(|_| answered(Err("carte son absente".to_owned()))));
    switch(&root, three().remove(1), true);
    assert!(root.is_connecting());
    assert!(connect.status.get().contains("carte son absente"), "{}", connect.status.get());
    assert_eq!(closed.get(), 1);
}

#[test]
fn closing_a_session_stops_every_screen_subscribed_to_its_clock() {
    let source = ManualUiClock::new();
    let clock = SessionUiClock::new(&*source);
    let ticks = Rc::new(Cell::new(0));
    let count = ticks.clone();
    clock.tick().subscribe(move |_| count.set(count.get() + 1)).forever();

    source.advance(ms(40));
    assert_eq!(ticks.get(), 1);

    clock.dispose();
    source.advance(ms(40));
    Dispatcher::advance(Duration::ZERO);
    assert_eq!(ticks.get(), 1, "aucun écran ne tourne plus sur une session libérée");
}
