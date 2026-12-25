//! Un poste reste ouvert des semaines : fermer une antenne ne laisse rien derriere elle.

use std::rc::{Rc, Weak};

use radio_client_presentation::shell::{Severity, ShellViewModel, ToastShow as _};
use radio_contracts::station_hosting_states::ON_AIR;
use radio_ui::{
    model::{Data, Dispatcher},
    value::{Size, Value},
};

use super::{
    harness::{DemoPost, LiveOptions, PostOptions, station, wait_until},
    screens, views,
};

/// Se sert de l'antenne : ecrans, recherche, cartouches, volumes, bandeaux et palette.
fn use_everything(post: &DemoPost, shell: &Rc<ShellViewModel>) {
    let main = post.main();
    for item in shell.items() {
        shell.navigate(item.key);
        post.tick(2);
    }
    shell.navigate("antenne");
    shell.antenne.open_add_picker(None);
    let cell = main.cartwall.pages.get(0).unwrap().cells.get(0).unwrap();
    main.cartwall.open_picker(&cell);
    main.refresh_hour_choices_command.execute(&Value::Null);
    shell.palette.open();
    shell.toasts.show("Message", Severity::Warning, None);
    shell.detach("cartoucheur");
    post.tick(30);
}

fn dead<T>(what: &str, object: &Weak<T>) {
    // Un appel en cours sur un autre fil finit d'abord.
    wait_until(what, || {
        Dispatcher::advance(std::time::Duration::from_secs(60));
        object.strong_count() == 0
    });
}

#[test]
fn closing_a_post_frees_every_view_model() {
    let post = DemoPost::open(PostOptions {
        screens: screens::all(),
        ..PostOptions::default()
    });
    use_everything(&post, &post.shell.clone());
    let live = post.live(LiveOptions {
        stations: ["RADIO", "ROCK"].map(|code| station(code, "Ma Radio", ON_AIR)).to_vec(),
        ..LiveOptions::default()
    });
    use_everything(&post, &live.shell);

    let shells = [Rc::downgrade(&post.shell), Rc::downgrade(&live.shell)];
    let main = Rc::downgrade(&post.session.main);
    let deck = Rc::downgrade(&post.session.main.decks[0]);
    let cartwall = Rc::downgrade(&post.session.cartwall);
    let cell = Rc::downgrade(&post.session.cartwall.pages.get(0).unwrap().cells.get(0).unwrap());
    let antenne = Rc::downgrade(&post.shell.antenne);
    let antenna = Rc::downgrade(&live.shell.antenna().unwrap());
    let sessions = [Rc::downgrade(&post.session), Rc::downgrade(&live.session)];
    let clock = post.clock.clone();
    super::harness::wait({
        let session = live.session.clone();
        async move { session.dispose().await }
    });
    post.close();
    drop((live, post));

    for shell in &shells {
        dead("la coquille", shell);
    }
    for session in &sessions {
        dead("la session", session);
    }
    dead("l'antenne", &main);
    dead("un deck", &deck);
    dead("le cartoucheur", &cartwall);
    dead("une case", &cell);
    dead("l'ecran Antenne", &antenne);
    dead("la barre des stations", &antenna);
    // L'horloge du poste survit a l'antenne : ses abonnes, eux, sont partis.
    clock.advance(radio_audio::TimeSpan::from_millis(40));
}

#[test]
fn a_window_does_not_keep_the_antenna_it_showed() {
    let post = DemoPost::open(PostOptions {
        screens: screens::all(),
        ..PostOptions::default()
    });
    let ui = views::application();
    let mut tree = views::open(
        &ui,
        "MainWindow",
        Value::Data(Data::new(post.root.clone())),
        Size::new(1280.0, 720.0),
    );
    use_everything(&post, &post.shell.clone());
    tree.layout(Size::new(1280.0, 720.0));
    let (shell, main) = (Rc::downgrade(&post.shell), Rc::downgrade(&post.session.main));
    drop(tree);
    drop(post);
    dead("la coquille", &shell);
    dead("l'antenne", &main);
}

#[test]
fn the_mic_button_shows_the_remapped_key_from_the_opening() {
    let gestures = [("Microphone".to_owned(), "F9".to_owned())].into_iter().collect();
    let post = DemoPost::open(PostOptions {
        gestures: Some(gestures),
        ..PostOptions::default()
    });
    assert_eq!(post.main().mic_key_gesture.get(), "F9");
}
