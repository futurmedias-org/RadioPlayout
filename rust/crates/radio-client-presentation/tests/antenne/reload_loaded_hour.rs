//! « Recharger l'heure » sur l'Antenne : l'en-tete d'une heure dont le LOG a change porte la puce et « RECHARGER… », qui confirme puis recharge ; sans
//! reponse, « peut-être », jamais « refusé » ; un serveur plus ancien ne montre rien.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use radio_client_core::{Error, generation_tracking::generation_outcome};
use radio_client_presentation::{abstractions::start, services::answered, view_models::MainViewModel};
use radio_contracts::{DateTime, ItemKind, LoadedHourLineDto, LoadedHourReloadDto, LogHourDto};
use tokio::sync::oneshot;

use super::{
    harness::{DemoPost, wait, wait_until},
    support::{Line, can_with, line, run_with},
};

/// Les demandes de rechargement : heure, confirmation, jeton.
type Calls = Rc<RefCell<Vec<(DateTime, bool, Option<String>)>>>;

fn log_hour(hour: DateTime, loaded_version: i32) -> LogHourDto {
    LogHourDto {
        station_id: 1,
        hour_start_utc: hour,
        clock_name: Some("Standard".to_owned()),
        state: 1,
        version: 4,
        loaded_version: Some(loaded_version),
        ..LogHourDto::default()
    }
}

/// Antenne d'un faux serveur : la premiere heure de la playlist de demonstration a son LOG modifie. `silent` : la confirmation reste sans reponse.
fn wire(silent: bool) -> (DemoPost, Calls, DateTime) {
    let post = DemoPost::new();
    post.tick(25);
    let main = post.main();
    let hour = line(&main, |p| p.log_hour_utc.get().is_some()).log_hour_utc.get().unwrap();
    let (loaded, calls) = (Rc::new(Cell::new(3)), Calls::default());
    main.set_reloads_hours(Some(Rc::new(|| true)));
    let version = loaded.clone();
    main.set_log_hours_source(Some(Rc::new(move |_, _| answered(Ok(vec![log_hour(hour, version.get())])))));
    let seen = calls.clone();
    main.set_reload_hour_source(Some(Rc::new(move |hour, confirmed, token| {
        seen.borrow_mut().push((hour, confirmed, token));
        if confirmed && silent {
            return answered(Err(Error::GenerationOutcomeUnknown(generation_outcome::RELOAD_UNKNOWN.to_owned())));
        }
        let answer = LoadedHourReloadDto {
            hour_start_utc: hour,
            applied: confirmed,
            frozen: 2,
            ..LoadedHourReloadDto::default()
        };
        answered(Ok(if confirmed {
            loaded.set(4);
            LoadedHourReloadDto {
                message: Some("heure rechargée".to_owned()),
                ..answer
            }
        } else {
            LoadedHourReloadDto {
                removed: vec![LoadedHourLineDto {
                    playlist_entry_id: Some(9),
                    kind: ItemKind::Ad,
                    title: "Spot".to_owned(),
                    artist: "Annonceur".to_owned(),
                    air_length_ms: 30_000,
                    ..LoadedHourLineDto::default()
                }],
                confirm_question: Some("Recharger l'heure 12:00 ?".to_owned()),
                confirm_detail: Some("Sort : spot « Annonceur — Spot ».".to_owned()),
                preview_token: Some("jeton-1".to_owned()),
                ..answer
            }
        }))
    })));
    (post, calls, hour)
}

fn refresh(main: &Rc<MainViewModel>) {
    let main = main.clone();
    wait(async move { main.refresh_log_changed().await });
}

fn header(main: &MainViewModel, hour: DateTime) -> Line {
    line(main, |p| p.has_hour_header() && p.log_hour_utc.get() == Some(hour))
}

#[test]
fn on_air_the_hour_header_shows_the_chip_and_reload_confirms_in_red_when_a_spot_leaves() {
    let (post, calls, hour) = wire(false);
    let main = post.main();
    refresh(&main);
    post.tick(3);
    let header = header(&main, hour);
    assert!(header.hour_log_changed.get());
    let said = main.last_info.get();
    assert!(said.contains("modifié") && said.contains("RECHARGER"), "{said}");

    assert!(run_with(&main.reload_hour_command, header.clone()));
    let dialog = post.dialogs.current.get().unwrap();
    assert!(dialog.is_destructive(), "un spot sort de la playlist");
    assert!(dialog.detail().contains("Spot"));
    post.answer(true);
    post.tick(3);
    assert_eq!(*calls.borrow(), [(hour, false, None), (hour, true, Some("jeton-1".to_owned()))]);
    assert_eq!(main.last_info.get(), "heure rechargée");
    assert!(!header.hour_log_changed.get(), "le LOG relu suit la playlist");
}

#[test]
fn without_an_answer_the_reload_says_maybe_and_reads_again_never_refused() {
    let (post, calls, hour) = wire(true);
    let main = post.main();
    refresh(&main);
    assert!(run_with(&main.reload_hour_command, header(&main, hour)));
    post.answer(true);
    assert_eq!(calls.borrow().len(), 2);
    let said = main.last_info.get();
    assert!(said.contains("peut-être") && !said.contains("refus"), "{said}");
}

#[test]
fn facing_an_older_server_the_antenna_shows_no_chip() {
    let (post, calls, hour) = wire(false);
    let main = post.main();
    main.set_reloads_hours(Some(Rc::new(|| false)));
    refresh(&main);
    assert!(!main.playlist.to_vec().iter().any(|p| p.hour_log_changed.get()));
    assert!(!can_with(&main.reload_hour_command, header(&main, hour)));
    assert!(calls.borrow().is_empty());
}

#[test]
fn crossing_reads_of_the_modified_hours_keep_only_the_latest_answer() {
    let (post, _, hour) = wire(false);
    let main = post.main();
    let (late, slow) = oneshot::channel();
    let slow = RefCell::new(Some(slow));
    main.set_log_hours_source(Some(Rc::new(move |_, _| match slow.take() {
        Some(slow) => Box::pin(async move { Ok(vec![log_hour(hour, slow.await.unwrap())]) }),
        None => answered(Ok(vec![log_hour(hour, 4)])),
    })));
    // Ancienne lecture : LOG modifié, réponse tardive.
    let (first, done) = (main.clone(), Rc::new(Cell::new(false)));
    let ended = done.clone();
    start(async move {
        first.refresh_log_changed().await;
        ended.set(true);
    });
    refresh(&main); // lecture plus récente : à jour
    late.send(3).unwrap();
    wait_until("la premiere lecture", || done.get());
    assert!(
        !main.playlist.to_vec().iter().any(|p| p.hour_log_changed.get()),
        "la réponse la plus ancienne n'écrase pas la plus récente"
    );
}
