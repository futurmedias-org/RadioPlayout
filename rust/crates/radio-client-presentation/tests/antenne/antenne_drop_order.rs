//! Deposer plusieurs elements de la mediatheque garde leur ordre, meme quand le premier est recale apres un ecran, et le recalage se dit : en telecommande
//! (serveur simule qui applique la regle partagee) et en studio local (moteur reel du poste). En demonstration, insertion, recyclage, « Jouer ensuite » et
//! retrait passent par la meme regle, rejugee au moment du geste.

use std::{rc::Rc, sync::Arc};

use async_trait::async_trait;
use radio_audio::{AudioFormat, TimeSpan, testing::SyntheticDecoderFactory};
use radio_automation::{
    EntryOrigin, EntryStatus, Playlist, PlaylistEntry, playlist_dto_mapping,
    playlist_edit_rules::{self, PlaylistEditContext},
};
use radio_client_core::{
    Result,
    api::{
        api_client::{ApiClient, ApiClientOptions},
        http_station_link::HttpStationLink,
        transport::{HttpRequest, HttpResponse, HttpTransport},
    },
};
use radio_client_presentation::{
    services::{EntryFactory, LocalAirController, RemoteAirController},
    view_models::{ItemStatus, ItemType, MainViewModel, PlaylistItemFacts, PlaylistItemViewModel, PlayoutMode},
};
use radio_contracts::{AirCommandDto, AirCommandResultDto, CuePointsDto, DateTime, StationStateDto, json};
use url::Url;

use super::{
    harness::{DemoPost, Scratch, seconds, wait},
    support::{Line, StudioLocal, can, first_queued, index, line, run, titles},
};

fn entry(title: &str) -> PlaylistEntry {
    PlaylistEntry {
        title: title.to_owned(),
        artist: "Artiste".to_owned(),
        file_path: "silence:1440000".to_owned(),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..CuePointsDto::default()
        },
        ..PlaylistEntry::default()
    }
}

fn media(id: i64) -> PlaylistEntry {
    PlaylistEntry {
        media_item_id: Some(id),
        ..entry(if id == 501 { "X" } else { "Y" })
    }
}

/// Playlist du tenant de l'antenne : A, l'ecran S1-S2-S3, B.
fn lines() -> Vec<PlaylistEntry> {
    let of_screen = |title: &str| PlaylistEntry {
        screen: Some("Écran".to_owned()),
        ..entry(title)
    };
    vec![entry("A"), of_screen("S1"), of_screen("S2"), of_screen("S3"), entry("B")]
}

/// Remplace la playlist affichee par les lignes du tenant de l'antenne (memes identifiants, meme ordre).
fn mirror(main: &MainViewModel, playlist: &Playlist) {
    let lines = playlist.snapshot().into_iter().map(|e| {
        let kind = if e.screen.is_none() { ItemType::Music } else { ItemType::Ad };
        let line = PlaylistItemViewModel::new(
            e.id,
            kind,
            "Artiste",
            &e.title,
            seconds(180),
            TimeSpan::ZERO,
            TimeSpan::ZERO,
            "Test",
        );
        line.status.set(if e.status == EntryStatus::Playing {
            ItemStatus::Playing
        } else {
            ItemStatus::Queued
        });
        line.screen.set(e.screen);
        line
    });
    main.playlist.replace_all(lines.collect::<Vec<_>>());
}

/// X puis Y laches entre S1 et S2 : X passe apres l'ecran, Y juste apres X.
fn drop_in_the_screen(main: &Rc<MainViewModel>) {
    let s2 = index(main, &line(main, |p| p.title == "S2")) as i32;
    let on = main.clone();
    assert_eq!(wait(async move { on.drop_media_range(&[501, 502], s2).await }), 2);
}

fn order(playlist: &Playlist) -> Vec<String> {
    playlist.snapshot().into_iter().map(|e| e.title).collect()
}

/// Serveur simule : la commande Insert passe par la regle partagee, et l'etat revient avec la reponse.
struct RuleServer(Arc<Playlist>);

#[async_trait]
impl HttpTransport for RuleServer {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse> {
        if request.method.as_str() != "POST" || !request.url.path().ends_with("/air/commands") {
            return Ok(HttpResponse::new(404, Default::default(), ""));
        }
        let command: AirCommandDto = json::WEB.from_slice(&request.body.unwrap().read().await?).unwrap();
        let mut message = None;
        if command.kind == "Insert" {
            let entry = PlaylistEntry {
                origin: EntryOrigin::Manual,
                ..media(command.media_item_id.unwrap())
            };
            let idle = PlaylistEditContext::idle(DateTime::utc_now());
            message = playlist_edit_rules::apply_insert(&self.0, entry, |_| command.index.unwrap(), &idle)
                .0
                .moved;
        }
        let state = StationStateDto {
            station_id: 1,
            station_code: "RADIO".to_owned(),
            server_utc: DateTime::utc_now(),
            server_on_air: true,
            playlist: self.0.snapshot().iter().map(playlist_dto_mapping::to_dto).collect(),
            ..StationStateDto::default()
        };
        let result = AirCommandResultDto {
            accepted: true,
            message,
            state: Some(state),
        };
        Ok(HttpResponse::json(200, json::WEB.to_vec(&result).unwrap()))
    }
}

#[test]
fn remote_dropping_two_items_in_the_middle_of_a_screen_keeps_their_order_and_says_where_they_went() {
    let post = DemoPost::new();
    let main = post.main();
    let playlist = Arc::new(Playlist::new());
    playlist.append(PlaylistEntry {
        status: EntryStatus::Playing,
        ..entry("Joue")
    });
    playlist.append_range(lines());
    mirror(&main, &playlist);
    let options = ApiClientOptions {
        transport: Some(Arc::new(RuleServer(playlist.clone()))),
        ..ApiClientOptions::default()
    };
    let api = ApiClient::with(Url::parse("http://radio.example.org/").unwrap(), options);
    main.set_air(Some(RemoteAirController::new(Arc::new(HttpStationLink::new(api, "RADIO")))));

    drop_in_the_screen(&main);
    assert_eq!(order(&playlist), ["Joue", "A", "S1", "S2", "S3", "X", "Y", "B"]);
    assert_eq!(
        main.last_info.get(),
        "2 éléments ajoutés, à la suite : le premier placé après l'écran « Écran » : un écran ne se coupe pas"
    );
}

struct Library;

#[async_trait]
impl EntryFactory for Library {
    async fn entry(&self, media_item_id: i64) -> Result<Option<PlaylistEntry>> {
        Ok(Some(media(media_item_id)))
    }
}

#[test]
fn studio_local_dropping_two_items_in_the_middle_of_a_screen_keeps_their_order() {
    let post = DemoPost::new();
    let scratch = Scratch::new();
    let studio = StudioLocal::new(&scratch, Arc::new(SyntheticDecoderFactory), AudioFormat::new(8000, 2));
    // Son arrete : en AUTO la premiere ligne part, mais aucune n'enchaine pendant le test.
    let _frozen = studio.freeze();
    let playlist = studio.engine.playlist();
    playlist.append_range(lines());

    let main = post.main();
    mirror(&main, playlist);
    let air = LocalAirController::new(studio.session.clone());
    air.set_entry_factory(Arc::new(Library));
    main.set_air(Some(air));

    drop_in_the_screen(&main);
    assert_eq!(order(playlist), ["A", "S1", "S2", "S3", "X", "Y", "B"]);
    assert!(
        main.last_info.get().contains("placé après l'écran « Écran »"),
        "{}",
        main.last_info.get()
    );
}

/// Demonstration (aucun controleur d'antenne), en AUTO, l'element a l'antenne a `left` de la fin.
fn demo(left: TimeSpan) -> DemoPost {
    let post = DemoPost::new();
    let main = post.main();
    assert!(main.air().is_none(), "demonstration : aucun controleur d'antenne");
    assert_eq!(main.mode.get(), PlayoutMode::Auto);
    assert!(main.current.get().is_some());
    on_air_left(&post, left);
    post.tick(26);
    post
}

/// Le deck a l'antenne avance jusqu'a `left` de la fin (le reste se recalcule a chaque image).
fn on_air_left(post: &DemoPost, left: TimeSpan) {
    let main = post.main();
    let deck = main.decks.iter().find(|d| d.is_on_air() && d.has_item()).unwrap();
    deck.position.set(deck.item.get().unwrap().duration - left);
    post.tick(2);
}

/// Copie d'une ligne sous un autre titre.
fn like(main: &MainViewModel, sample: &Line, title: &str) -> Line {
    PlaylistItemViewModel::of(PlaylistItemFacts {
        id: main.next_local_id(),
        artist: "Artiste".to_owned(),
        title: title.to_owned(),
        ..sample.facts()
    })
}

#[test]
fn demo_insertion_and_recycling_go_after_the_line_leaving_within_20_s() {
    let post = demo(seconds(10));
    let main = post.main();
    let next = first_queued(&main);
    let sample = line(&main, |p| p.is_queued() && p.type_ == ItemType::Music);

    main.insert_local(like(&main, &sample, "Insérée"), false);
    let at = index(&main, &line(&main, |p| p.title == "Insérée"));
    assert!(main.playlist.get(at - 1).unwrap() == next, "jamais devant la ligne qui part");
    let said = main.last_info.get();
    assert!(
        said.contains("ajouté, placé après") && said.contains(&next.title) && said.contains("moins de 20 secondes"),
        "{said}"
    );

    let played = like(&main, &sample, "Ancien");
    played.status.set(ItemStatus::Played);
    main.playlist.insert(0, played.clone());
    main.selected_item.set(Some(played));
    assert!(run(&main.recycle_selected_command));
    let titles = titles(&main);
    let copy = titles.iter().rposition(|title| title == "Ancien").unwrap();
    assert_eq!(copy, index(&main, &next) + 1, "la copie passe juste apres la ligne qui part");
    let said = main.last_info.get();
    assert!(said.contains("recyclé, placé après") && said.contains(&next.title), "{said}");
}

#[test]
fn demo_gestures_are_judged_again_when_made_not_on_the_verdict_of_the_last_pass() {
    let post = demo(seconds(120));
    let main = post.main();
    let queued: Vec<_> = main.playlist.to_vec().into_iter().filter(|p| p.is_queued()).collect();
    let (next, later) = (&queued[0], &queued[2]);

    // « Jouer ensuite » : permis a la derniere passe, mais le suivant part maintenant dans 10 s.
    main.selected_item.set(Some(later.clone()));
    post.tick(2);
    assert!(can(&main.play_selected_next_command));
    main.remaining.set(seconds(10));
    run(&main.play_selected_next_command);
    assert!(index(&main, later) > index(&main, next), "rien ne passe devant la ligne qui part");
    let said = main.last_info.get();
    assert!(
        said.contains(&next.title) && said.contains("plus rien ne peut passer avant lui"),
        "{said}"
    );

    // Retrait : la confirmation est ouverte pendant que l'antenne avance ; le suivant part alors dans 10 s.
    on_air_left(&post, seconds(120));
    main.selected_item.set(Some(next.clone()));
    post.tick(2);
    assert!(run(&main.remove_selected_command));
    main.remaining.set(seconds(10));
    assert!(post.answer(true).starts_with("Retirer "));
    post.tick(2);
    assert!(
        main.playlist.index_of(next).is_some(),
        "rejugee apres la confirmation : elle part dans moins de 20 s"
    );
    let said = main.last_info.get();
    assert!(said.contains(&next.title) && said.contains("ne peut plus être retiré"), "{said}");
}
