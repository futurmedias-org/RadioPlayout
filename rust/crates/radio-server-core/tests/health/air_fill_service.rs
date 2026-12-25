//! Porte de `AirFillServiceTests.cs` : bouche-trous et reprise de secours (complements ADR-0011 / ADR-0015 du 2026-09-29), avec une mediatheque qui reproduit une station en
//! exploitation : « Bed » instrumentaux, emissions parlees d'une heure, comblages de nature Pub, musique de l'heure, categories hors antenne « Z_ » et « > ». Les elements
//! jamais diffuses (beds, emissions) sont en tete de l'ordre « moins recemment diffuse » : c'est ce qui les faisait choisir.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, EntryTiming, GapFill, GapFillRequest, Playlist, PlaylistEntry};
use radio_contracts::{ClockSlotKind, DateTime, ItemKind};
use radio_server_core::PlaylistStore;
use radio_server_core::health::{AirFillOptions, AirFillService, AirFillSettings};
use radio_server_data::{
    AsRunEntry, Category, Clock, ClockSlot, GridAssignment, LogEntryRow, LogHourRow, MediaItem, MediaItemCategory, PickSource, RadioDb,
    RotationRules, ServerSettingsStore, Station,
};

use crate::common::{TestDatabase, item};

/// Lundi 28/09/2026, 18:00 a Paris ; l'heure fixe est a 19:00.
fn hour() -> DateTime {
    DateTime::utc(2026, 9, 28, 16, 0, 0)
}

fn minutes(count: i64) -> TimeSpan {
    TimeSpan::from_secs(count * 60)
}

fn after(count: i64) -> DateTime {
    hour().plus(minutes(count))
}

struct Fixture {
    database: TestDatabase,
    station: i32,
    categories: HashMap<&'static str, i32>,
    items: Vec<MediaItem>,
    playlist: Arc<Playlist>,
}

impl Fixture {
    async fn new() -> Self {
        let database = TestDatabase::new().await;
        let mut db = database.db.context();
        let mut station = Station {
            code: "RADIO".into(),
            name: "Ma radio".into(),
            time_zone: "Europe/Paris".into(),
            ..Default::default()
        };
        db.add(&mut station).await.unwrap();
        let mut categories = HashMap::new();
        for (code, name, kind) in [
            ("SUPERHIT", "2 Superhit", ItemKind::Music),
            ("CLASSIQUES", "5 Classiques", ItemKind::Music),
            ("HOUSE", "HOUSE", ItemKind::Music),
            ("HABILLAGE_VT", "2 HABILLAGE POUR VT", ItemKind::Jingle),
            ("EMISSIONS", "EMISSIONS", ItemKind::Other),
            ("COMBLAGES", "COMBLAGES", ItemKind::Ad),
            ("Z_HORS_DIFFUSION_COMBLAGE", "Z_HORS_DIFFUSION_COMBLAGE", ItemKind::Music),
            ("ARCHIVES", "> ARCHIVES", ItemKind::Music),
        ] {
            let mut category = Category {
                station_id: station.id,
                code: code.into(),
                name: name.into(),
                kind,
                ..Default::default()
            };
            db.add(&mut category).await.unwrap();
            categories.insert(code, category.id);
        }
        let mut items = Vec::new();
        let mut add = |category, kind, title: String, seconds: i32, last_played_at| {
            let n = items.len();
            items.push(MediaItem {
                category_id: Some(categories[category]),
                kind,
                duration_ms: seconds * 1000,
                last_played_at,
                ..item(
                    station.id,
                    &format!("Artiste {:04}", n + 1),
                    &title,
                    &format!("/srv/audio/{n:04}.mp3"),
                )
            });
        };
        // Jamais diffuses : en tete de l'ordre « moins recemment diffuse ».
        for i in 0..12 {
            add(
                "HABILLAGE_VT",
                ItemKind::Bed,
                format!("Bed - CUT {i:03} CAGE (reggaeton) -15db"),
                20 + i * 4,
                None,
            );
        }
        for (title, minutes) in [("LA VOYANCE EM01P2", 58), ("LA VOYANCE EM03P1", 60), ("CHRONIQUE", 5)] {
            add("EMISSIONS", ItemKind::Other, title.into(), minutes * 60, None);
        }
        for i in 0..40 {
            add("COMBLAGES", ItemKind::Ad, format!("COMBLAGE {i:02}"), 35 + i % 13, None);
        }
        // Musique : deja diffusee il y a plus de 4 h (hors de toutes les separations).
        let old = |i: i32| Some(after(-600 + i64::from(i)));
        for i in 0..30 {
            add("SUPERHIT", ItemKind::Music, format!("Superhit {i:02}"), 180 + i * 2, old(i));
        }
        add("SUPERHIT", ItemKind::Music, "Superhit extended mix".into(), 9 * 60, old(0));
        for i in 0..20 {
            add("CLASSIQUES", ItemKind::Music, format!("Classiques {i:02}"), 200 + i * 2, old(i));
        }
        for i in 0..15 {
            add("HOUSE", ItemKind::Music, format!("House {i:02}"), 240 + i * 4, old(i));
        }
        for i in 0..30 {
            add(
                "Z_HORS_DIFFUSION_COMBLAGE",
                ItemKind::Music,
                format!("Hors diffusion {i:02}"),
                150 + i * 2,
                None,
            );
        }
        for i in 0..5 {
            add("ARCHIVES", ItemKind::Music, format!("Archive {i}"), 180, None);
        }
        db.add_range(&mut items).await.unwrap();
        drop(db);
        Fixture {
            station: station.id,
            database,
            categories,
            items,
            playlist: Arc::new(Playlist::new()),
        }
    }

    fn db(&self) -> &RadioDb {
        &self.database.db
    }

    /// Identifiants des elements d'une categorie, dans l'ordre d'ajout.
    fn of(&self, category: &str) -> Vec<i64> {
        let id = Some(self.categories[category]);
        self.items.iter().filter(|m| m.category_id == id).map(|m| m.id).collect()
    }

    fn category_of(&self, entry: &PlaylistEntry) -> &'static str {
        let item = self
            .items
            .iter()
            .find(|m| Some(m.id) == entry.media_item_id)
            .expect("element de la mediatheque");
        let found = self.categories.iter().find(|(_, id)| Some(**id) == item.category_id);
        found.unwrap().0
    }

    fn service(&self) -> AirFillService {
        self.service_with(None, 7)
    }

    fn service_with(&self, emergency_category_id: Option<i32>, seed: i32) -> AirFillService {
        let options = AirFillOptions {
            emergency_category_id,
            seed: Some(seed),
            utc_now: Arc::new(|| after(33)),
            ..Default::default()
        };
        AirFillService::new(self.station, "RADIO", Arc::clone(&self.playlist), self.db(), options)
    }

    async fn set(&self, key: fn(&str) -> String, value: &str) {
        ServerSettingsStore::new(self.db()).set(&key("RADIO"), value).await.unwrap();
    }

    /// Log de l'heure 18:00 (Paris) : six Superhit et un bed, comme une heure generee puis chargee.
    async fn log_hour_of_power_rotation(&self) {
        let line = |position: usize, id: i64, kind, minute: i64, seconds: i32| LogEntryRow {
            station_id: self.station,
            position: position as i32,
            media_item_id: Some(id),
            kind,
            title: "Ligne".into(),
            file_path: "/x".into(),
            scheduled_at_utc: after(minute),
            air_length_ms: seconds * 1000,
            ..Default::default()
        };
        let titles = self.of("SUPERHIT").into_iter().take(6).enumerate();
        let mut entries: Vec<_> = titles.map(|(i, id)| line(i, id, ItemKind::Music, 3 * i as i64, 180)).collect();
        entries.push(line(6, self.of("HABILLAGE_VT")[0], ItemKind::Bed, 19, 20));
        let mut hour = LogHourRow {
            station_id: self.station,
            hour_start_utc: hour(),
            state: 1,
            clock_name: Some("RADIO".into()),
            entries,
            ..Default::default()
        };
        self.db().context().add(&mut hour).await.unwrap();
    }

    fn picked(&self) -> Vec<PlaylistEntry> {
        self.playlist.snapshot()
    }
}

fn gap(gap: TimeSpan) -> GapFillRequest {
    GapFillRequest {
        gap,
        gap_start_utc: after(60).minus(gap),
        hard_time_utc: after(60),
    }
}

async fn pick(service: &AirFillService, seconds: i64) -> GapFill {
    let fill = service.pick_gap_filler(&gap(TimeSpan::from_secs(seconds))).await.unwrap();
    fill.expect("un bouche-trou")
}

fn total(entries: &[PlaylistEntry]) -> TimeSpan {
    TimeSpan::from_ticks(entries.iter().map(|e| e.air_length().ticks()).sum())
}

fn ids(entries: &[PlaylistEntry]) -> Vec<i64> {
    entries.iter().map(|e| e.media_item_id.unwrap()).collect()
}

fn all_different(entries: &[PlaylistEntry]) -> bool {
    ids(entries).into_iter().collect::<HashSet<_>>().len() == entries.len()
}

/// Que de la musique, jamais un bed, un jingle, une emission ni un element long.
#[track_caller]
fn assert_music_only(entries: &[PlaylistEntry]) {
    for e in entries {
        assert_eq!(e.kind, ItemKind::Music, "« {} »", e.title);
        assert!(e.air_length() <= minutes(7), "« {} »", e.title);
    }
}

#[tokio::test]
async fn staging_case_1_a_bed_is_never_a_filler_even_when_it_was_never_played() {
    let fixture = Fixture::new().await;
    fixture.log_hour_of_power_rotation().await;
    for seconds in [5, 20, 45, 90] {
        let fill = pick(&fixture.service_with(None, seconds), i64::from(seconds)).await;
        assert_music_only(&fill.entries);
        assert!(
            total(&fill.entries) >= TimeSpan::from_secs(i64::from(seconds)),
            "le trou est couvert"
        );
    }
}

#[tokio::test]
async fn staging_cases_2_and_3_a_39_minute_gap_gets_several_titles_of_the_hour_music_and_never_a_long_show() {
    let fixture = Fixture::new().await;
    fixture.log_hour_of_power_rotation().await;
    let seconds = 39 * 60 + 40;
    let fill = pick(&fixture.service(), seconds).await;
    let entries = &fill.entries;
    assert_music_only(entries);
    assert!(entries.len() >= 10, "39:40 de titres de 3 a 4 min");
    assert!(all_different(entries), "rotation : jamais deux fois le meme titre");
    assert!(
        entries.iter().all(|e| fixture.category_of(e) == "SUPERHIT"),
        "par defaut, la musique de l'heure (categories des lignes Music du log)"
    );
    let logged = &fixture.of("SUPERHIT")[..6];
    let picked = ids(entries);
    assert!(
        logged.iter().all(|id| !picked.contains(id)),
        "les titres deja au log de l'heure respectent la separation"
    );
    assert!(
        entries.iter().all(|e| e.title != "Superhit extended mix"),
        "9 min : trop long pour combler"
    );
    let (gap, total) = (TimeSpan::from_secs(seconds), total(entries));
    assert!(total >= gap, "le trou est couvert jusqu'au top");
    let last = entries.last().unwrap().air_length();
    assert!(
        total - last < gap,
        "seul le dernier titre passe le top : il sera coupe en fondu par l'heure fixe"
    );
    assert_eq!(fill.source.as_deref(), Some("musique de l'heure : 2 Superhit"));
}

#[tokio::test]
async fn a_short_gap_takes_the_configured_short_filler_category_at_the_closest_length() {
    let fixture = Fixture::new().await;
    let mut rules = RotationRules {
        station_id: fixture.station,
        random_window_percent: 100,
        ..Default::default()
    };
    fixture.db().context().add(&mut rules).await.unwrap();
    fixture.set(ServerSettingsStore::filler_short_key, "comblages").await;
    let service = fixture.service();
    let fill = pick(&service, 20).await;
    assert_eq!(fill.entries.len(), 1);
    // Sa nature (Pub) est acceptee parce que la categorie est configuree ; au plus juste : le plus court qui couvre les 20 s.
    assert_eq!(fixture.category_of(&fill.entries[0]), "COMBLAGES");
    assert_eq!(fill.entries[0].air_length(), TimeSpan::from_secs(35));
    assert_eq!(fill.source.as_deref(), Some("catégorie COMBLAGES"));

    // 50 s : aucun comblage ne couvre seul le trou (35 a 47 s) : deux enchaines, le second au plus juste.
    let two = pick(&service, 50).await;
    assert_eq!(two.entries.len(), 2);
    assert!(two.entries.iter().all(|e| fixture.category_of(e) == "COMBLAGES"));
    assert!(total(&two.entries) >= TimeSpan::from_secs(50));

    // Un trou de plus de 60 s prend la musique, ici toute la musique : l'heure n'a ni log ni horloge.
    let longer = pick(&service, 150).await;
    assert_eq!(longer.entries.len(), 1);
    assert_music_only(&longer.entries);
    assert_eq!(longer.source.as_deref(), Some("toute la musique"));
}

#[tokio::test]
async fn without_a_log_the_hour_music_comes_from_the_clock_of_the_hour() {
    let fixture = Fixture::new().await;
    let pick_in = |position, category| ClockSlot {
        position,
        kind: ClockSlotKind::Pick,
        source: PickSource {
            category_id: Some(fixture.categories[category]),
            ..Default::default()
        },
        ..Default::default()
    };
    let bed = ClockSlot {
        kind: ClockSlotKind::Item,
        media_item_id: Some(fixture.of("HABILLAGE_VT")[0]),
        ..Default::default()
    };
    let mut clock = Clock {
        station_id: fixture.station,
        code: "FLUX".into(),
        name: "Flux electro".into(),
        slots: vec![bed, pick_in(1, "HOUSE"), pick_in(2, "HABILLAGE_VT")],
        ..Default::default()
    };
    fixture.db().context().add(&mut clock).await.unwrap();
    let cell = |i: i32| GridAssignment {
        station_id: fixture.station,
        day_of_week: i / 24,
        hour: i % 24,
        clock_id: clock.id,
        ..Default::default()
    };
    let mut grid: Vec<_> = (0..7 * 24).map(cell).collect();
    fixture.db().context().add_range(&mut grid).await.unwrap();

    let fill = pick(&fixture.service(), 12 * 60).await;
    // La categorie musicale des creneaux de l'horloge ; l'habillage n'en est pas une.
    assert!(fill.entries.iter().all(|e| fixture.category_of(e) == "HOUSE"));
    assert_eq!(fill.source.as_deref(), Some("musique de l'heure : HOUSE"));
}

#[tokio::test]
async fn rotation_is_respected_titles_played_recently_are_not_taken_and_the_next_source_completes() {
    let fixture = Fixture::new().await;
    fixture.set(ServerSettingsStore::filler_long_key, "CLASSIQUES").await;
    let classics = fixture.of("CLASSIQUES");
    // 18 Classiques sur 20 passes dans les deux dernieres heures : seuls deux restent dans les regles (separation 3 h par defaut).
    let played = |(i, id): (usize, &i64)| AsRunEntry {
        station_id: fixture.station,
        media_item_id: Some(*id),
        title: format!("Classiques {i:02}"),
        started_at_utc: after(-100 + i as i64 * 5),
        client_key: format!("k{i}"),
        ..Default::default()
    };
    let mut as_run: Vec<_> = classics[..18].iter().enumerate().map(played).collect();
    fixture.db().context().add_range(&mut as_run).await.unwrap();

    let fill = pick(&fixture.service(), 12 * 60).await;
    let picked = ids(&fill.entries);
    assert!(
        classics[..18].iter().all(|id| !picked.contains(id)),
        "un titre passe il y a moins de 3 h ne revient pas"
    );
    assert!(picked.contains(&classics[18]) && picked.contains(&classics[19]));
    assert!(all_different(&fill.entries));
    assert_music_only(&fill.entries);
    // La categorie configuree epuisee, la suite vient de la musique.
    assert_eq!(fill.source.as_deref(), Some("catégorie 5 Classiques + toute la musique"));
}

#[tokio::test]
async fn settings_are_read_on_each_request_without_restarting() {
    let fixture = Fixture::new().await;
    fixture.log_hour_of_power_rotation().await;
    let service = fixture.service();
    let category = async || fixture.category_of(&pick(&service, 180).await.entries[0]);

    assert_eq!(category().await, "SUPERHIT", "defaut : musique de l'heure");
    fixture.set(ServerSettingsStore::filler_long_key, "CLASSIQUES").await;
    assert_eq!(category().await, "CLASSIQUES", "reglage pris a chaud");
    fixture.set(ServerSettingsStore::filler_long_key, "Z_HORS_DIFFUSION_COMBLAGE").await;
    assert_eq!(
        category().await,
        "Z_HORS_DIFFUSION_COMBLAGE",
        "une categorie « Z_ » configuree explicitement est tiree"
    );
    let settings = ServerSettingsStore::new(fixture.db());
    assert!(settings.remove(&ServerSettingsStore::filler_long_key("RADIO")).await.unwrap());
    assert_eq!(category().await, "SUPERHIT", "retour au defaut");
}

#[tokio::test]
async fn pending_playlist_lines_are_never_picked_again() {
    let fixture = Fixture::new().await;
    fixture.set(ServerSettingsStore::filler_long_key, "CLASSIQUES").await;
    let classics = fixture.of("CLASSIQUES");
    for item in fixture.items.iter().filter(|m| classics[..19].contains(&m.id)) {
        fixture.playlist.append(PlaylistStore::from_media(item, EntryTiming::Normal, None));
    }
    let fill = pick(&fixture.service(), 180).await;
    let first = fill.entries[0].media_item_id;
    assert_eq!(
        first,
        Some(classics[19]),
        "les 19 autres Classiques attendent deja dans la playlist"
    );
}

#[tokio::test]
async fn emergency_fill_after_a_silence_is_music_only_and_never_a_bed_a_show_or_an_off_air_category() {
    let fixture = Fixture::new().await;
    assert_eq!(fixture.service().emergency_fill(5).await.unwrap(), 5);
    let entries = fixture.picked();
    assert_eq!(entries.len(), 5);
    assert_music_only(&entries);
    let off_air = ["Z_HORS_DIFFUSION_COMBLAGE", "ARCHIVES"];
    // « Z_ » et « > » ne sont jamais tires par defaut, meme jamais diffuses.
    assert!(entries.iter().all(|e| !off_air.contains(&fixture.category_of(e))));
    assert!(entries.iter().all(|e| e.note.as_deref() == Some("secours : toute la musique")));
    assert!(all_different(&entries));
}

#[tokio::test]
async fn emergency_fill_uses_the_emergency_category_and_the_launch_option_wins_over_the_setting() {
    let fixture = Fixture::new().await;
    fixture.set(ServerSettingsStore::emergency_category_key, "CLASSIQUES").await;
    assert_eq!(fixture.service().emergency_fill(3).await.unwrap(), 3);
    assert!(fixture.picked().iter().all(|e| fixture.category_of(e) == "CLASSIQUES"));
    let note = Some("secours : catégorie de secours 5 Classiques");
    assert_eq!(fixture.picked()[0].note.as_deref(), note);

    fixture.playlist.clear();
    let house = fixture.service_with(Some(fixture.categories["HOUSE"]), 7);
    assert_eq!(house.emergency_fill(3).await.unwrap(), 3);
    let picked = fixture.picked();
    assert!(
        picked.iter().all(|e| fixture.category_of(e) == "HOUSE"),
        "--emergency-category l'emporte sur le reglage"
    );

    // Secours configure sur une categorie d'emissions : jamais d'emission, la suite vient de la musique.
    fixture.playlist.clear();
    fixture.set(ServerSettingsStore::emergency_category_key, "EMISSIONS").await;
    assert_eq!(fixture.service().emergency_fill(2).await.unwrap(), 2);
    assert_music_only(&fixture.picked());
}

#[tokio::test]
async fn emergency_fill_takes_titles_that_are_also_in_the_emergency_category_but_never_one_filed_off_air() {
    let fixture = Fixture::new().await;
    let classics = fixture.of("CLASSIQUES");
    let house = fixture.of("HOUSE")[..5].to_vec();
    let off_air = fixture.of("Z_HORS_DIFFUSION_COMBLAGE")[..5].to_vec();
    let link = |id: &i64| MediaItemCategory {
        media_item_id: *id,
        category_id: fixture.categories["CLASSIQUES"],
        ..Default::default()
    };
    let mut links: Vec<_> = house.iter().chain(&off_air).map(link).collect();
    fixture.db().context().add_range(&mut links).await.unwrap();
    fixture.set(ServerSettingsStore::emergency_category_key, "CLASSIQUES").await;
    assert_eq!(fixture.service().emergency_fill(25).await.unwrap(), 25);
    let picked = ids(&fixture.picked());
    assert!(
        picked.iter().all(|id| !off_air.contains(id)),
        "un titre range hors antenne n'en ressort pas par une categorie secondaire"
    );
    assert!(
        picked.iter().any(|id| house.contains(id)),
        "un titre aussi dans la categorie de secours en fait partie"
    );
    assert!(picked.iter().all(|id| classics.contains(id) || house.contains(id)));
    let note = Some("secours : catégorie de secours 5 Classiques");
    assert!(fixture.picked().iter().all(|e| e.note.as_deref() == note));
}

#[test]
fn off_air_category_names_follow_the_mairlist_convention() {
    for (name, off_air) in [
        ("Z_HORS_DIFFUSION_COMBLAGE", true),
        ("Z HORS DIFFUSION", true),
        ("ZZ Archives", true),
        ("> CORBEILLE", true),
        (">Archives", true),
        ("Zouk", false),
        ("ZOUK", false),
        ("2 Superhit", false),
        ("", false),
    ] {
        assert_eq!(AirFillSettings::is_off_air_name(Some(name)), off_air, "{name}");
    }
}
