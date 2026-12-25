//! Les lignes d'un ecran sont groupees sous un en-tete « ÉCRAN PUB H15 · 1:35 » ; un serveur plus ancien (sans `screen`) : pas de groupe.

use radio_audio::TimeSpan;
use radio_client_presentation::{local_time::to_local, view_models::time_text};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, PlaylistEntryDto, StationStateDto, UserRole, screen_group_text};

use super::support::{Linked, server_state};

#[test]
fn screen_header_text_is_the_name_in_capitals_and_the_air_time_of_the_group() {
    assert_eq!(screen_group_text::header("Ecran pub H15", 95_000), "ECRAN PUB H15 · 1:35");
    assert_eq!(
        screen_group_text::header("Écran pub H45", 79_600),
        "ÉCRAN PUB H45 · 1:20",
        "arrondi a la seconde"
    );
    assert_eq!(screen_group_text::header("", 5_000), "ÉCRAN · 0:05");
}

/// Heure de log 10:00 UTC (12:00 a Paris) : titre a l'antenne a 12:10, deux titres, l'ecran H15 a venir (heure fixe), la suite.
fn on_air(screen: Option<&str>) -> Linked {
    use ItemKind::{Ad, Jingle, Music};

    let hour = DateTime::utc(2026, 9, 30, 10, 0, 0);
    let minute = |minutes: i64| hour.add_ms(minutes * 60_000);
    let linked = Linked::new(UserRole::Host);
    linked.bench.clock.advance_to(TimeSpan::ZERO, to_local(minute(10)));
    let line = |(id, kind, artist, title, ms, in_screen): (i64, ItemKind, &str, &str, i32, bool)| PlaylistEntryDto {
        id,
        media_item_id: Some(100 + id),
        kind,
        title: title.to_owned(),
        artist: artist.to_owned(),
        file_path: format!("/media/{id}.mp3"),
        duration_ms: ms,
        cues: CuePointsDto {
            cue_out_ms: Some(ms),
            ..CuePointsDto::default()
        },
        note: in_screen.then(|| "PUB15".to_owned()),
        origin: 1,
        log_hour_utc: Some(hour),
        screen: screen.filter(|_| in_screen).map(str::to_owned),
        ..PlaylistEntryDto::default()
    };
    let mut list: Vec<_> = [
        (1, Music, "Dua Lipa", "Houdini", 185_000, false),
        (2, Music, "Stromae", "Alors on danse", 173_000, false),
        (4, Jingle, "", "DECRO PUB BIP", 3_000, true),
        (5, Ad, "", "Garage du centre — révision", 30_000, true),
        (6, Ad, "", "Festival de l'été", 25_000, true),
        (7, Jingle, "", "Promo Ma Radio", 20_000, true),
        (8, Ad, "", "Medley comblage", 14_000, true),
        (9, Jingle, "", "RACCRO PUB BIP", 3_000, true),
        (10, Jingle, "", "Jingle court", 4_000, false),
        (3, Music, "Angèle", "Bruxelles je t'aime", 203_000, false),
        (11, Music, "Daft Punk", "Get Lucky", 248_000, false),
        (12, Music, "The Weeknd", "Blinding Lights", 200_000, false),
    ]
    .map(line)
    .into();
    (list[0].status, list[0].started_at_utc) = (2, Some(minute(9)));
    (list[2].timing, list[2].fixed_time_utc) = (1, Some(minute(15)));
    linked.apply(StationStateDto {
        playlist: list,
        current_entry_id: Some(1),
        current_remaining_ms: 125_000,
        current_position_ms: 60_000,
        offset_ms: 4000,
        ..server_state()
    });
    linked
}

#[test]
fn playlist_groups_an_upcoming_screen_under_a_header_and_an_older_server_shows_plain_lines() {
    let linked = on_air(Some("Ecran pub H15"));
    let lines = linked.bench.vm.playlist.to_vec();
    let decro = lines.iter().find(|p| p.title == "DECRO PUB BIP").unwrap();
    assert_eq!(
        decro.screen_header_text.get().as_deref(),
        Some("ECRAN PUB H15 · 1:35"),
        "sur sa premiere ligne, temps d'antenne des six lignes"
    );
    assert!(decro.has_screen_header());
    assert_eq!(lines.iter().filter(|p| p.is_in_screen()).count(), 6);
    assert!(lines.iter().filter(|p| *p != decro).all(|p| p.screen_header_text.get().is_none()));
    let fixed = to_local(DateTime::utc(2026, 9, 30, 10, 15, 0));
    assert_eq!(
        decro.time_text(),
        time_text::time_of_day(fixed),
        "l'ecran part a 15:00 (heure fixe)"
    );

    // Serveur sans le champ screen (contrat 1.4) : lignes affichees sans groupe, sans erreur.
    let old = on_air(None).bench.vm.playlist.to_vec();
    assert_eq!(old.len(), 12);
    assert!(old.iter().all(|p| !p.is_in_screen() && p.screen_header_text.get().is_none()));
}
