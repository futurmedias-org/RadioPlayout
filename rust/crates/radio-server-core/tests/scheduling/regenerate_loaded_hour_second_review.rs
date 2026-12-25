//! « Régénérer la suite » : cas de la seconde relecture (sondes P1 a P7). Principe : l'antenne d'abord. La suite tiree tombe juste avant la ligne gardee qui l'arrete, sinon
//! rien n'est remplace et le refus dit quoi faire. Ligne d'une autre heure ou ligne deja passee au milieu de l'heure : la suite s'arrete devant la premiere ligne a venir
//! qui suit. Spot ou info : jamais perdu, jamais diffuse deux fois. Heure qui joue avant son heure (chargee « en suivant ») : refus.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use radio_automation::{DateTimeSpans as _, EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{ClockSlotDto, DateTime, ItemKind, loaded_hour_regeneration as rules};
use radio_server_core::scheduling::log_generator::{HourRequest, LogGenerator, ResumePoint};
use radio_server_core::scheduling::log_loader::{LoaderPlaylist as _, RegenerateRequest, studio_holds_the_air};
use radio_server_core::scheduling::screen_reservation::{ScreenBreak, ScreenPlacement};

use super::data::{context, rules as rotation, src, standard_clock, t0};
use super::loaded_hour::{
    OnAir, add_item, add_screen, add_screen_event, add_spots, close, confirm, confirm_preview, cut_log, fill, held_by, index_of, item,
    line_ids, manual, marker, mins, pick, preview, refused, secs, t1, use_clock, with_default,
};
use super::loaded_hour_tail::{JINGLE, with_jingle};
use super::station::FreeHourStation;

/// Heures T0 et T0+1 generees avec cette horloge (elle recoit le spot « Spot Garage » de 30 s) et chargees dans la playlist du serveur.
async fn on_clock(slots: impl FnOnce(&FreeHourStation, i64) -> Vec<ClockSlotDto>) -> (OnAir, i64) {
    let st = FreeHourStation::new().await;
    let spot = add_item(&st, ItemKind::Ad, None, "Spot Garage", 30_000).await;
    let slots = slots(&st, spot);
    use_clock(&st, "TEST", 0, slots).await;
    (OnAir::load(st, 2, 1, false).await.and_next(10).await, spot)
}

fn state(s: &OnAir) -> Vec<(i64, EntryStatus)> {
    s.list().iter().map(|e| (e.id, e.status)).collect()
}

/// L'antenne joue la ligne prevue a :07 depuis quelques secondes.
fn at_seven(s: &OnAir) -> DateTime {
    s.air_at(t0() + mins(7), secs(0));
    t0() + mins(7) + secs(5)
}

fn passes(s: &OnAir, media_id: i64) -> usize {
    s.of(t0()).iter().filter(|e| e.media_item_id == Some(media_id)).count()
}

// ---------------------------------------------------------------- P1 : creneaux « Tirage » sans remplissage : jamais de debordement sur la ligne gardee

/// Horloge de quinze creneaux « Tirage » puis un remplissage : la suite ne peut pas s'ajuster au temps qui la separe de la ligne gardee. Ou bien elle tombe juste (la ligne
/// gardee garde son heure a 15 s pres), ou bien rien n'est remplace et le refus le dit.
#[tokio::test]
async fn pick_slots_never_push_the_kept_line_the_rest_fits_before_it_or_nothing_is_replaced() {
    for seed in 1..=4 {
        let slots = |st: &FreeHourStation, _| {
            let mut slots = vec![marker(0, 1), item("Jingle", st.top_id)];
            slots.extend((0..15).map(|_| pick("Hit", st.music)));
            slots.push(fill(st.music, None));
            slots
        };
        let (s, _) = on_clock(slots).await;
        let now = at_seven(&s);
        let stop = s.pending(t0()).swap_remove(5);
        s.retouch(&stop);
        let stop_at = s.start_of(stop.id, now);
        let before = state(&s);
        let res = s.regen(t0(), now, confirm(Some(seed))).await;
        if res.applied {
            assert_eq!(res.until_utc, Some(stop_at), "graine {seed}");
            close(
                s.start_of(stop.id, now),
                stop_at,
                secs(15),
                &format!("graine {seed} : la ligne gardée garde son heure"),
            );
        } else {
            refused(&res.refusal, &["rien n'a été remplacé", &stop.title]);
            assert_eq!(state(&s), before, "graine {seed} : un refus ne touche à rien");
        }
    }
}

// ---------------------------------------------------------------- P2 : une ligne de l'heure suivante deplacee au milieu de l'heure

/// Un titre de l'heure suivante glisse au milieu de l'heure : la suite s'arrete devant lui, la fin de l'heure et ses reperes ne bougent pas.
#[tokio::test]
async fn a_line_of_the_next_hour_moved_into_the_middle_stops_the_rest_and_the_hour_keeps_its_end() {
    let s = OnAir::two_hours(1).await;
    let now = at_seven(&s);
    let guest = s.of(t1()).into_iter().find(|e| e.kind == ItemKind::Music).unwrap().id;
    let to = index_of(&s.list(), s.pending(t0())[6].id);
    assert!(s.store.playlist().move_to(guest, to));
    let jingles = || s.pending(t0()).iter().filter(|e| e.kind == ItemKind::Jingle).count();
    let (end, jingles_before, guest_at) = (s.projected_end(t0(), now), jingles(), s.start_of(guest, now));

    let res = s.regenerated(t0(), now, confirm(None)).await;
    assert_eq!(
        res.until_utc,
        Some(guest_at),
        "la suite s'arrête devant le titre de l'heure suivante"
    );
    close(s.projected_end(t0(), now), end, secs(15), "la fin de l'heure ne bouge pas");
    assert_eq!(jingles(), jingles_before, "pas de repère tiré deux fois");
}

// ---------------------------------------------------------------- P3 : une ligne deja passee au milieu des lignes a venir

/// Une commande a heure fixe executee a son heure alors que les lignes devant elle attendaient encore : la suite s'arrete a la premiere ligne a venir apres elle ; la fin de
/// l'heure ne bouge pas.
#[tokio::test]
async fn a_line_already_done_in_the_middle_stops_the_rest_and_the_hour_keeps_its_end() {
    let s = OnAir::two_hours(1).await;
    let now = at_seven(&s);
    let stop = s.pending(t0()).swap_remove(6).id;
    let command = PlaylistEntry {
        id: 77_777,
        kind: ItemKind::Command,
        title: "Commande".into(),
        file_path: "command:SET X".into(),
        status: EntryStatus::Played,
        origin: EntryOrigin::Log,
        log_hour_utc: Some(t0()),
        started_at_utc: Some(now),
        ended_at_utc: Some(now),
        timing: EntryTiming::Hard,
        fixed_time_utc: Some(now),
        ..manual("", 0)
    };
    let at = index_of(&s.list(), stop);
    s.store.edit(|list| list.insert(at, command.into()));
    let (end, stop_at) = (s.projected_end(t0(), now), s.start_of(stop, now));

    let res = s.regenerated(t0(), now, confirm(None)).await;
    assert_eq!(
        res.until_utc,
        Some(stop_at),
        "la suite s'arrête à la première ligne à venir après la ligne déjà passée"
    );
    close(s.projected_end(t0(), now), end, secs(15), "la fin de l'heure ne bouge pas");
    assert_eq!(s.entry(77_777).status, EntryStatus::Played, "la ligne déjà passée reste");
}

// ---------------------------------------------------------------- P4 : spot remplace, ligne gardee juste apres lui, heure en avance

/// L'heure a 70 s d'avance, une annonce est ajoutee a la main juste apres le spot : le spot fait partie de la suite remplacee ; il est replace avant l'annonce, une seule
/// fois, ou bien rien n'est remplace.
#[tokio::test]
async fn a_replaced_spot_followed_by_a_kept_line_airs_once_or_nothing_is_replaced() {
    for seed in 1..=5 {
        let slots = |st: &FreeHourStation, spot| {
            vec![
                marker(0, 1),
                item("Jingle", st.top_id),
                fill(st.music, None),
                item("Pub", spot),
                marker(20, 2),
                item("Jingle", st.top_id),
                fill(st.music, None),
            ]
        };
        let (s, spot) = on_clock(slots).await;
        s.air_at(t0() + mins(10), secs(70));
        let now = t0() + mins(10) + secs(5);
        let spot_line = s.pending(t0()).into_iter().find(|e| e.media_item_id == Some(spot)).unwrap().id;
        let announce = s.insert(index_of(&s.list(), spot_line) + 1, manual("Annonce", 15)).id;
        let announce_at = s.start_of(announce, now);
        let before = state(&s);

        let res = s.regen(t0(), now, confirm(Some(seed))).await;
        if res.applied {
            assert!(
                line_ids(&res.replaced).contains(&spot_line),
                "graine {seed} : le spot fait partie de la suite remplacée"
            );
            assert_eq!(passes(&s, spot), 1, "graine {seed} : le spot réservé passe une fois");
            close(
                s.start_of(announce, now),
                announce_at,
                secs(15),
                &format!("graine {seed} : l'annonce garde son heure"),
            );
        } else {
            refused(&res.refusal, &["rien n'a été remplacé"]);
            assert_eq!(state(&s), before, "graine {seed}");
        }
    }
}

// ---------------------------------------------------------------- P5 : heure en avance, spot deja diffuse avant son heure prevue

/// L'heure a 6 minutes d'avance : le spot est deja passe, son heure prevue est apres la reprise ; il ne revient pas dans la suite.
#[tokio::test]
async fn a_spot_aired_ahead_of_its_planned_time_is_never_drawn_again() {
    for seed in [1, 2] {
        let slots = |st: &FreeHourStation, spot| {
            vec![
                marker(0, 1),
                item("Jingle", st.top_id),
                fill(st.music, Some(15 * 60_000)),
                item("Pub", spot),
                fill(st.music, None),
            ]
        };
        let (s, spot) = on_clock(slots).await;
        let spot_line = s.of(t0()).into_iter().find(|e| e.media_item_id == Some(spot)).unwrap();
        let after_spot = spot_line.scheduled_at_utc.unwrap().plus(spot_line.air_length()) + secs(1);
        let playing = s.air_at(after_spot, mins(6));
        assert_eq!(s.entry(spot_line.id).status, EntryStatus::Played);

        s.regenerated(t0(), playing.started_at_utc.unwrap() + secs(5), confirm(Some(seed)))
            .await;
        assert_eq!(passes(&s, spot), 1, "graine {seed} : le spot déjà diffusé ne repasse pas");
    }
}

// ---------------------------------------------------------------- P7 : heure chargee « en suivant » et deja a l'antenne, avant son heure

/// A 10:14, l'heure de 13:00 chargee « en suivant » (sans ses heures fixes) joue deja : la regenerer la ramenerait a son top a heure fixe et a ses reperes (l'antenne
/// attendrait 13:00). Refus clair, rien ne bouge.
#[tokio::test]
async fn an_hour_playing_ahead_of_its_time_is_refused_and_nothing_moves() {
    let s = OnAir::load(super::loaded_hour::default_station().await, 4, 1, false).await;
    s.air_at(t0() + mins(7), secs(0));
    let later = t0() + mins(180);
    let store = s.live_store();
    let load = s
        .loader
        .load_hour(s.st.station_id, &store, later, t0() + mins(7), false)
        .await
        .unwrap();
    assert!(load.ok, "{:?}", load.refusal);
    let now = t0() + mins(10) + secs(30);
    s.store.edit(|list| {
        for e in list.iter().filter(|e| e.status() == EntryStatus::Playing) {
            e.update(|e| {
                e.status = EntryStatus::Played;
                e.ended_at_utc = Some(now - secs(20));
            });
        }
        let first = list.iter().find(|e| e.log_hour_utc() == Some(later) && e.is_pending()).unwrap();
        first.update(|e| {
            e.status = EntryStatus::Playing;
            e.started_at_utc = Some(now - secs(20));
        });
    });
    let before = state(&s);

    let shown = s.regen(later, now, preview()).await;
    refused(&shown.refusal, &["avant son heure", "rien n'a été remplacé"]);
    let res = s.regen(later, now, confirm(None)).await;
    assert!(!res.applied);
    assert_eq!(res.refusal, shown.refusal);
    assert_eq!(state(&s), before, "un refus ne touche à rien");
    assert!(s.pending(later).iter().all(|e| e.timing == EntryTiming::Normal));
}

// ---------------------------------------------------------------- points mineurs de la seconde relecture

/// L'horloge est enregistree entre l'apercu et la confirmation : l'apercu n'est plus le bon, rien n'est tire.
#[tokio::test]
async fn a_clock_saved_between_the_preview_and_the_confirmation_makes_the_preview_stale() {
    let s = OnAir::two_hours(1).await;
    let now = at_seven(&s);
    let shown = s.regen_preview(t0(), now).await;
    assert!(shown.preview_token.is_some());
    for clock in s.svc.clocks(s.st.station_id).await.unwrap() {
        s.svc.save_clock(&clock, None).await.unwrap(); // memes creneaux, enregistres a nouveau
    }
    let before = state(&s);
    let res = s.regen(t0(), now, confirm_preview(&shown, None)).await;
    assert!(!res.applied);
    assert_eq!(res.refusal.as_deref(), Some(rules::PREVIEW_CHANGED));
    assert_eq!(state(&s), before);
}

/// Un abonne de la playlist qui panique juste apres le remplacement n'empeche ni l'ecriture du log ni la reponse.
#[tokio::test]
async fn a_playlist_subscriber_that_throws_after_the_replacement_does_not_stop_the_log() {
    let s = OnAir::two_hours(1).await;
    let now = at_seven(&s);
    let version = s.hour(t0()).await.version;
    s.store.playlist().changed.subscribe(|()| panic!("abonné en panne"));
    let res = s.regenerated(t0(), now, confirm(None)).await;
    assert!(!res.message.unwrap().contains("pas pu être enregistré"));
    assert_eq!(s.hour(t0()).await.version, version + 1);
}

/// Propre au Rust : le LOG ne s'ecrit pas et celui qui recoit l'incident panique ; la playlist a sa suite et la reponse le dit.
#[tokio::test]
async fn an_incident_that_cannot_be_raised_does_not_fail_the_regeneration() {
    let mut s = OnAir::two_hours(1).await;
    s.loader = s.st.loader().with_incidents(Arc::new(|_| panic!("exploitation injoignable")));
    let now = at_seven(&s);
    cut_log(s.st.db()).await;
    let res = s.regenerated(t0(), now, confirm(None)).await;
    assert!(res.message.unwrap().contains("n'a pas pu être enregistré"));
}

/// Un studio local prend l'antenne pendant le tirage : le remplacement est refuse, rien ne bouge.
#[tokio::test]
async fn a_studio_taking_the_air_during_the_draw_is_seen_at_the_replacement() {
    let s = OnAir::two_hours(1).await;
    let now = at_seven(&s);
    let before = state(&s);
    let calls = Arc::new(AtomicUsize::new(0));
    let asked = calls.clone();
    let request = RegenerateRequest {
        air_held_by: held_by(move || {
            let first = asked.fetch_add(1, Ordering::Relaxed) == 0;
            async move { (!first).then_some("Studio 1") }
        }),
        ..confirm(None)
    };
    let res = s.regen(t0(), now, request).await;
    assert_eq!(calls.load(Ordering::Relaxed), 2, "avant le tirage, puis au remplacement");
    assert!(!res.applied);
    assert_eq!(res.refusal, Some(studio_holds_the_air("Studio 1")));
    assert_eq!(state(&s), before);
}

// ---------------------------------------------------------------- P6 : ecran insere par son evenement (`RegenerateLoadedHourEventScreenTests`)

/// Ecran insere par son evenement, pas encore parti, entre la reprise et la ligne gardee. L'arret est une projection de la playlist qui ne compte pas encore l'ecran : la
/// suite tiree remplit ce temps-la, sans retirer l'ecran une seconde fois.
#[tokio::test]
async fn an_event_screen_still_to_come_inside_the_rest_is_not_taken_off_twice() {
    for (playing, seed) in [(2, 3), (3, 3), (3, 4), (3, 5), (2, 6)] {
        let st = with_default(FreeHourStation::with_library(300, 40, 3000).await).await;
        let spots = add_spots(&st).await;
        add_screen(&st, spots, 15, 95_000).await;
        add_screen_event(&st, 15).await;
        let s = OnAir::load(st, 2, 3, true).await;
        assert!(
            s.list().iter().all(|e| e.screen.is_none()),
            "écran inséré par son événement, pas encore parti"
        );
        let (now, _) = s.air(playing, secs(5));
        // Ligne gardee vers :19 (avant le jingle souple de :20) : l'ecran de :15 tombe dans la suite.
        let before_20 = |e: &&PlaylistEntry| e.scheduled_at_utc < Some(t0() + mins(20));
        let pending = s.pending(t0());
        s.retouch(pending.iter().rfind(before_20).unwrap());

        let res = s.regenerated(t0(), now, confirm(Some(seed))).await;
        let gap = (res.until_utc.unwrap() - res.from_utc.unwrap()).num_milliseconds();
        let fresh: i64 = res.added.iter().map(|a| i64::from(a.air_length_ms)).sum();
        assert!(
            (gap - fresh).abs() < 15_000,
            "ligne {playing}, graine {seed} : la suite remplit le temps jusqu'à l'arrêt, que la projection compte sans l'écran ({fresh} ms pour {gap})"
        );
    }
}

// ---------------------------------------------------------------- generateur (`RegenerateLoadedHourStopGeneratorTests`)

/// Meme tirage avec et sans l'ecran a venir de :15 (graine fixe) : avant un arret, l'ecran ne change rien au temps a remplir. (Sans titre assez court pour finir pres de
/// l'arret, le tirage s'arrete avant lui ; le chargeur refuse alors le remplacement.)
#[test]
fn before_a_stop_a_screen_to_come_is_not_taken_off_the_time_to_fill() {
    let until_ms = 17 * 60_000 + 5_000;
    for (placement, minute) in [
        (ScreenPlacement::AfterNext, 12),
        (ScreenPlacement::AfterNext, 13),
        (ScreenPlacement::AtTime, 12),
        (ScreenPlacement::AtTime, 8),
    ] {
        let at_ms = minute * 60_000;
        let draw = |screens: &[ScreenBreak]| {
            let plan = LogGenerator::new(context(with_jingle(), rotation())).generate_hour(HourRequest {
                hour_start_utc: t0(),
                clock: Some(standard_clock(JINGLE, &src(1))),
                screens,
                resume: Some(ResumePoint {
                    at_ms,
                    until_ms: Some(until_ms),
                    ..Default::default()
                }),
                ..Default::default()
            });
            let lines = plan.entries.iter().map(|e| (e.media_item_id, e.air_length_ms));
            lines.collect::<Vec<_>>()
        };
        let screen = ScreenBreak {
            log_list_id: 7,
            code: "PUB15".into(),
            name: "Écran".into(),
            offset_ms: 15 * 60_000,
            length_ms: 93_000,
            placement,
            estimated: false,
        };
        let with_screen = draw(&[screen]);
        assert_eq!(
            with_screen,
            draw(&[]),
            "{placement:?} reprise {minute}:00 : l'arrêt est une projection de la playlist, sans l'écran à venir"
        );
        let drawn: i32 = with_screen.iter().map(|e| e.1).sum();
        assert!(
            drawn <= until_ms - at_ms + 10_000,
            "{placement:?} reprise {minute}:00 : rien ne déborde l'arrêt de plus de 10 s"
        );
    }
}
