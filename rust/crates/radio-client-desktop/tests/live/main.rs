//! Le poste entier contre le vrai serveur C#, lance ici sur une base jetable. Ignore par defaut : il demande .NET, ffmpeg et le serveur publie.
//!
//! ```text
//! dotnet publish src/Server/Radio.Server.Host -c Release -o <dossier>
//! RADIO_CSHARP_SERVER=<dossier>/radio-server.dll cargo test -p radio-client-desktop --test live -- --ignored
//! ```
//!
//! Contre le serveur Rust : `RADIO_RUST_SERVER=<dossier>/radio-server`.

#[path = "../post/harness.rs"]
mod harness;
#[path = "../../../radio-client-core/tests/client_core/scratch.rs"]
#[allow(dead_code)]
mod scratch;
#[path = "../../../radio-client-core/tests/live_server/server.rs"]
#[allow(dead_code)]
mod server;
mod wire;

use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use radio_audio::TimeSpan;
use radio_client_core::{api::api_client::ApiClient, block_on, client_config::AudioBusConfig};
use radio_client_presentation::view_models::{ConnectStep, PlayoutMode};
use radio_contracts::{LockHolderKind, StationStateDto};
use radio_ui::value::Value;
use sha1::{Digest, Sha1};

use harness::Post;
use server::{PASSWORD, Server};
use wire::Wire;

/// Fait vivre le poste a l'heure vraie : battements, sondages et sons n'attendent pas l'horloge manuelle des autres essais.
#[track_caller]
fn live_until(post: &Post, what: &str, done: impl Fn(&Post) -> bool) {
    let limit = Instant::now() + Duration::from_secs(60);
    while !done(post) {
        assert!(
            Instant::now() < limit,
            "rien ne vient : {what} {:?} {:?}",
            post.toasts(),
            post.window().texts()
        );
        post.tick(1);
        std::thread::sleep(Duration::from_millis(40));
    }
    post.tick(3);
}

/// L'operateur ecrit dans un champ.
fn fill(post: &Post, field: &str, text: &str) {
    let window = post.window();
    let field = window.named(field);
    window.focus(field);
    window.tree.borrow_mut().select_all(field);
    window.write(text);
    post.tick(1);
}

fn press(post: &Post, button: &str) {
    let window = post.window();
    window.click(window.named(button));
    post.tick(1);
}

/// Repond a la question posee dans la fenetre.
fn confirm(post: &Post) {
    live_until(post, "la question", |post| post.host.dialogs.current.get().is_some());
    let verb = post.host.dialogs.current.get().unwrap().verb().to_string();
    post.window().click_text(&verb);
    post.tick(2);
}

fn sign_in(post: &Post, url: &str) {
    post.host.root.connect.server_url.set(url);
    fill(post, "UsernameBox", "regie");
    fill(post, "PasswordBox", PASSWORD);
    post.window().key("Enter");
    live_until(post, "les stations", |post| post.host.root.connect.has_stations());
    assert!(!post.host.root.connect.has_error.get(), "{}", post.host.root.connect.status.get());
}

fn open_station(post: &Post, code: &str, studio_local: bool) {
    let connect = post.host.root.connect.clone();
    let stations = connect.stations().to_vec();
    let station = stations.iter().find(|station| station.code == code).unwrap();
    let window = post.window();
    window.click(window.row(window.named("StationList"), station));
    post.tick(1);
    assert_eq!(
        connect.selected_station.get().map(|station| station.code.clone()).as_deref(),
        Some(code)
    );
    connect.studio_local.set(studio_local);
    connect.connect_command.execute(&Value::Null);
    live_until(post, "l'antenne", |post| post.host.root.shell().is_some());
}

/// Ce que l'appli du telephone afficherait maintenant (RFC 6238, SHA-1, 30 s, 6 chiffres), avec la cle lue a l'ecran.
fn phone_code(key: &str) -> String {
    const LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut secret, mut bits, mut held) = (Vec::new(), 0_u32, 0);
    for letter in key.chars().filter(|letter| *letter != ' ') {
        bits = bits << 5 | LETTERS.find(letter).unwrap() as u32;
        held += 5;
        if held >= 8 {
            held -= 8;
            secret.push((bits >> held) as u8);
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 30;
    let pad = |with: u8| {
        let mut block = [with; 64];
        block.iter_mut().zip(&secret).for_each(|(byte, secret)| *byte ^= secret);
        block
    };
    let inner = Sha1::new().chain_update(pad(0x36)).chain_update(now.to_be_bytes()).finalize();
    let mac = Sha1::new().chain_update(pad(0x5c)).chain_update(inner).finalize();
    let offset = usize::from(mac[19] & 0x0F);
    let value = u32::from_be_bytes(mac[offset..offset + 4].try_into().unwrap()) & 0x7FFF_FFFF;
    format!("{:06}", value % 1_000_000)
}

/// Premiere connexion a un serveur qui demande un second facteur : le QR, la cle, un code refuse, le bon, les codes de secours.
#[test]
#[ignore = "demande le serveur C#"]
fn a_first_connection_enrolls_a_phone() {
    let server = Server::with_second_factor();
    let post = Post::start();
    let connect = post.host.root.connect.clone();
    connect.server_url.set(server.https().to_string());
    fill(&post, "UsernameBox", "regie");
    fill(&post, "PasswordBox", PASSWORD);
    post.window().key("Enter");
    live_until(&post, "l'enrôlement", |post| {
        post.host.root.connect.step.get() == ConnectStep::Enroll
    });
    let window = post.window();
    let is_shown = |name: &str| window.find(name).is_some_and(|id| window.tree.borrow().is_effectively_visible(id));
    assert!(is_shown("EnrollQr") && !is_shown("LoginButton") && !is_shown("DemoButton"));
    let qr = window.named("EnrollQr");
    assert_eq!(window.tree.borrow().bounds(qr).width, 208.0);
    assert!(connect.password.get().is_empty(), "oublié dès cette étape");
    post.assert_views_are_whole();
    let key = window.text(window.named("EnrollKey"));
    let good = phone_code(&key);
    fill(&post, "CodeBox", if good == "000000" { "000001" } else { "000000" });
    window.key("Enter");
    live_until(&post, "le refus", |_| connect.has_error.get());
    assert!(is_shown("CodeError"));
    fill(&post, "CodeBox", &phone_code(&key));
    window.key("Enter");
    live_until(&post, "les codes de secours", |_| connect.step.get() == ConnectStep::RecoveryCodes);
    assert!(is_shown("RecoveryCodes") && !is_shown("EnrollQr"));
    post.assert_views_are_whole();
    press(&post, "RecoveryContinue");
    live_until(&post, "les stations", |_| connect.is_authenticated.get());
    assert!(is_shown("StationList"));
}

/// Une journee d'antenne : connexion, studio local, un titre, un cart, la liaison coupee puis rendue, la telecommande, la deconnexion.
#[test]
#[ignore = "demande le serveur C#"]
fn a_studio_takes_the_air_survives_a_cut_and_gives_it_back() {
    let server = Server::all_stations();
    let wire = Wire::to(server.https_port());
    let post = Post::start();
    sign_in(&post, &wire.url());
    open_station(&post, "RADIO", true);
    let shell = post.shell();
    let main = shell.main();
    live_until(&post, "la playlist", |_| !main.playlist.is_empty());
    live_until(&post, "l'antenne tenue par ce poste", |post| post.shell().session.holds_air());
    let window = post.window();
    assert!(window.find("TitleGrid").is_some());
    assert_eq!(
        shell
            .antenna()
            .unwrap()
            .all()
            .to_vec()
            .iter()
            .map(|chip| chip.code())
            .collect::<Vec<_>>(),
        ["RADIO", "TEST"]
    );

    // Un titre part au clavier, et joue.
    window.key("Ctrl+D2");
    live_until(&post, "le mode ASSIST", |_| main.mode.get() == PlayoutMode::Assist);
    window.key("Space");
    live_until(&post, "un titre a l'antenne", |_| main.current.get().is_some());
    live_until(&post, "le titre avance", |_| {
        main.decks.iter().any(|deck| deck.position.get() > TimeSpan::from_millis(500))
    });

    // Le cartoucheur : une cellule remplie revient du serveur.
    shell.navigate("cartoucheur");
    live_until(&post, "les pages du cartoucheur", |_| !main.cartwall.pages.is_empty());

    // La liaison tombe : l'antenne continue sur le poste. Elle revient : le serveur aussi.
    wire.cut();
    live_until(&post, "la perte du serveur", |_| !main.server_connected.get());
    assert!(main.current.get().is_some(), "la coupure n'arrete pas l'antenne");
    wire.restore();
    live_until(&post, "le retour du serveur", |post| {
        main.server_connected.get() && post.shell().session.holds_air()
    });
    assert!(main.current.get().is_some());

    // La telecommande : l'antenne est rendue au serveur.
    shell.navigate("antenne");
    post.tick(3);
    press(&post, "UseRemoteButton");
    confirm(&post);
    live_until(&post, "la télécommande", |post| {
        post.host
            .root
            .shell()
            .is_some_and(|open| !Rc::ptr_eq(&open, &shell) && open.antenna().is_some_and(|antenna| antenna.is_remote()))
    });
    assert!(!post.shell().session.holds_air());

    // Puis reprise, et deconnexion : l'antenne est rendue d'abord.
    press(&post, "UseStudioButton");
    confirm(&post);
    live_until(&post, "l'antenne reprise", |post| {
        post.host.root.shell().is_some_and(|shell| shell.session.holds_air())
    });
    press(&post, "SignOutButton");
    confirm(&post);
    live_until(&post, "l'écran de connexion", |post| post.host.root.shell().is_none());
    assert!(post.window().shows("ConnectView"));
    post.assert_views_are_whole();
}

/// Le titulaire de l'antenne, selon le serveur.
struct Watcher(Arc<ApiClient>);

impl Watcher {
    fn sign_in(server: &Server) -> Self {
        let api = ApiClient::new(server.url(), None);
        block_on(api.login("regie", PASSWORD, Some("observation"), false)).unwrap();
        Self(api)
    }

    fn holder(&self, code: &str) -> LockHolderKind {
        let path = format!("/api/stations/{code}/state");
        block_on(self.0.get::<StationStateDto>(&path)).unwrap().lock.holder_kind
    }
}

/// Attend en repondant oui a chaque question : quitter une antenne vide n'en pose pas.
#[track_caller]
fn agree_until(post: &Post, what: &str, done: impl Fn(&Post) -> bool) {
    live_until(post, what, |post| {
        if let Some(dialog) = post.host.dialogs.current.get() {
            post.window().click_text(dialog.verb());
        }
        done(post)
    });
}

/// Le poste est ouvert en studio local, ou en telecommande, et sa barre le montre.
fn is_local(post: &Post, wanted: bool) -> bool {
    post.host.root.shell().is_some_and(|shell| {
        let antenna = shell.antenna().unwrap();
        shell.session.holds_air() == wanted && antenna.is_remote() != wanted && !antenna.is_busy.get()
    })
}

/// Changer souvent de station et de mode : le serveur sait toujours qui tient l'antenne, et rien ne s'accumule dans le poste.
#[test]
#[ignore = "demande le serveur C#"]
fn stations_and_modes_change_many_times_and_the_server_knows_who_holds_the_air() {
    let server = Server::all_stations();
    let watcher = Watcher::sign_in(&server);
    let post = Post::start();
    post.host.root.air_release_fade.set(Duration::from_millis(100));
    sign_in(&post, server.https().as_str());
    open_station(&post, "RADIO", false);

    let mut closed = Vec::new();
    let mut switch = |to: &str| {
        let before = post.shell();
        let window = post.window();
        let antenna = before.antenna().unwrap();
        let chip = antenna.all().to_vec().into_iter().find(|chip| chip.code() == to).unwrap();
        window.click(window.showing(&chip));
        closed.push(Rc::downgrade(&before));
        drop((antenna, chip));
        agree_until(&post, to, |post| {
            post.host.root.shell().is_some_and(|shell| !Rc::ptr_eq(&shell, &before))
        });
        live_until(&post, to, |post| is_local(post, false));
        assert_eq!(post.shell().session.station_code, to);
        assert!(!post.shell().session.holds_air(), "changer de station ne prend jamais l'antenne");
    };
    for round in 0..7 {
        let to = if round % 2 == 0 { "TEST" } else { "RADIO" };
        switch(to);
        assert_eq!(watcher.holder(to), LockHolderKind::Server);
    }

    for _ in 0..4 {
        press(&post, "UseStudioButton");
        agree_until(&post, "l'antenne prise", |post| is_local(post, true));
        live_until(&post, "le serveur voit le poste", |_| {
            watcher.holder("TEST") == LockHolderKind::Client
        });
        press(&post, "UseRemoteButton");
        agree_until(&post, "l'antenne rendue", |post| is_local(post, false));
        let asked = Instant::now();
        live_until(&post, "le serveur reprend", |_| watcher.holder("TEST") == LockHolderKind::Server);
        assert!(asked.elapsed() < Duration::from_secs(10), "sans attendre la fin du bail");
    }

    // Quitter une antenne tenue la rend d'abord.
    press(&post, "UseStudioButton");
    agree_until(&post, "l'antenne prise", |post| is_local(post, true));
    switch("RADIO");
    live_until(&post, "le serveur reprend", |_| watcher.holder("TEST") == LockHolderKind::Server);

    let air = post.host.audio.air_bus("AIR", &AudioBusConfig::default()).unwrap();
    assert!(air.players().len() <= 3, "cinq prises d'antenne, toujours les mêmes places");
    live_until(&post, "les sessions fermées libérées", |_| {
        closed.iter().all(|shell| shell.strong_count() == 0)
    });
    post.assert_views_are_whole();
}
