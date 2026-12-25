//! Porte de `SchedulingServiceTests.cs` : programmation cote service sur SQLite (generation, edition, campagnes) et chargement des heures dans la playlist.

use std::collections::HashSet;
use std::time::Instant;

use chrono::{Datelike, Days, NaiveDate};
use radio_automation::{EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry};
use radio_contracts::{
    AdCampaignDto, AdCampaignSlotDto, CategoryRuleDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, CuePointsDto, DateTime,
    GridAssignmentDto, GridExceptionDto, ItemKind, MusicTemplateDto, PickSourceDto, RotationRulesDto, ScheduleConflictKind,
};
use radio_server_core::MediaLibraryService;
use radio_server_core::scheduling::grid_resolver::local_hour_to_utc;
use radio_server_core::scheduling::log_loader::DEFAULT_HORIZON;
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use radio_server_data::{AsRunEntry, CategoryRule, LogEntryRow, LogHourRow, MediaItem, PlaylistEntryRow, hash_path, params};

use super::data::{paris, t0, with};
use super::library_station::{
    LibraryStation, MAIN, add_songs, cell, clock, core, fill, hours, ids, list_only, messages, minutes, seeded, sequence, slot, source,
    week,
};
use crate::common::{invalid, refused};

const MUSIC: i32 = ItemKind::Music.value();

fn loose(title: &str, origin: EntryOrigin) -> PlaylistEntry {
    PlaylistEntry {
        title: title.into(),
        file_path: format!("/x/{title}.wav"),
        duration_ms: 30_000,
        cues: CuePointsDto {
            cue_out_ms: Some(30_000),
            ..Default::default()
        },
        origin,
        ..Default::default()
    }
}

fn hard(e: &PlaylistEntry) -> bool {
    e.timing == EntryTiming::Hard
}

#[tokio::test(flavor = "multi_thread")]
async fn generation_never_picks_items_in_the_trash() {
    // Corbeille (ADR-0035) : hors diffusion, fichier toujours la. Le catalogue du generateur doit l'ignorer comme un fichier manquant.
    let st = LibraryStation::programmed().await;
    let mut db = st.context();
    let music = db.query::<MediaItem>().filter("`Kind` = ?", params![MUSIC]);
    let music = music.order_by("`Id`").columns::<i64>("`Id`").await.unwrap();
    let library = MediaLibraryService::new(st.db());
    let mut trashed = HashSet::new();
    for id in music.iter().enumerate().filter(|(i, _)| i % 3 != 0).map(|(_, id)| *id) {
        assert!(library.trash(id).await.unwrap());
        trashed.insert(id); // deux titres sur trois a la corbeille
    }
    assert_eq!(st.generate(t0(), 3, &seeded(7)).await.hours_generated, 3);
    let all = st.hours_of(MAIN, t0(), 3).await;
    let picked: Vec<i64> = all
        .iter()
        .flat_map(|h| &h.entries)
        .filter(|e| e.kind == ItemKind::Music)
        .map(|e| e.media_item_id.unwrap())
        .collect();
    assert!(!picked.is_empty());
    assert!(
        picked.iter().all(|id| !trashed.contains(id)),
        "un element a la corbeille n'est jamais tire"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn generated_lines_carry_no_segue_and_no_outro_for_items_marked_none() {
    // (contrat 1.37) : « aucun » enchainement / outro sur la fiche, alors que l'analyse en a trouve un.
    let st = LibraryStation::programmed().await;
    let mut db = st.context();
    let music = db.query::<MediaItem>().filter("`Kind` = ?", params![MUSIC]);
    let none = "`AutoOutroStartMs` = `DurationMs` - 9000, `NoSegue` = 1, `NoOutro` = 1";
    music.update(none, params![]).await.unwrap();
    st.generate(t0(), 1, &seeded(3)).await;
    let hour = st.hour(t0()).await;
    let music: Vec<_> = hour.entries.iter().filter(|e| e.kind == ItemKind::Music).collect();
    assert!(!music.is_empty());
    for e in music {
        assert_eq!(
            (e.cues.segue_ms, e.cues.outro_start_ms),
            (None, None),
            "le generateur lit les memes valeurs effectives que l'editeur"
        );
        assert_eq!(
            Some(e.air_length_ms),
            e.cues.cue_out_ms.map(|out| out - e.cues.cue_in_ms),
            "sans enchainement, la ligne dure jusqu'a sa fin"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn default_programming_generates_a_full_day_and_persists_it() {
    let st = LibraryStation::new().await;
    let svc = st.service();
    let clock = st.default_programming().await;
    assert_eq!(clock.slots.len(), 9);
    assert_eq!(svc.grid(st.id, Some(MAIN)).await.unwrap().len(), 7 * 24);

    let report = st.generate(t0(), 24, &seeded(1)).await;
    assert_eq!((report.hours_generated, report.hours_skipped), (24, 0));
    assert_eq!(report.errors(), 0, "{}", messages(&report));
    assert!(report.entries > 24 * 12);

    let day = st.hours_of(MAIN, t0(), 24).await;
    assert_eq!(day.len(), 24);
    for h in &day {
        assert_eq!((h.clock_name.as_deref(), h.state), (Some(clock.name.as_str()), 0));
        assert!((-30_000..=240_000).contains(&h.delta_ms));
        let first = &h.entries[0];
        assert_eq!(first.kind, ItemKind::Jingle);
        assert_eq!(
            (first.timing, first.fixed_time_utc),
            (EntryTiming::Hard.value(), Some(h.hour_start_utc))
        );
        assert!(h.entries.is_sorted_by_key(|e| e.position));
    }
    assert!(day.iter().flat_map(|h| &h.entries).is_sorted_by_key(|e| e.scheduled_at_utc));

    // Sans ecrasement : rien n'est regenere.
    let keep = GenerationOptions {
        overwrite: false,
        ..Default::default()
    };
    let again = st.generate(t0(), 24, &keep).await;
    assert_eq!((again.hours_generated, again.hours_skipped), (0, 24));

    // Regeneration d'une seule heure : les autres ne bougent pas.
    let before = ids(&st.hour(t0() + hours(5)).await.entries);
    let one = svc.regenerate_hour(st.id, t0() + hours(3), Some(99), MAIN, None).await.unwrap();
    assert_eq!(one.hours_generated, 1);
    assert_eq!(ids(&st.hour(t0() + hours(5)).await.entries), before);
    assert_eq!(st.hours_of(MAIN, t0(), 24).await.len(), 24);
}

#[tokio::test(flavor = "multi_thread")]
async fn grid_exception_overrides_the_weekly_clock_for_that_local_hour() {
    let st = LibraryStation::programmed().await;
    let svc = st.service();
    let special = clock(st.id, "SPECIAL", "Spéciale", vec![fill(0, "Musique non-stop", source(st.music))]);
    let special = svc.save_clock(&special, None).await.unwrap();
    let date = NaiveDate::from_ymd_opt(2026, 9, 21).unwrap();
    let exception = GridExceptionDto {
        date,
        hour: Some(14),
        clock_id: special.id,
        note: Some("test".into()),
        ..Default::default()
    };
    svc.add_exception(st.id, &exception).await.unwrap();
    let known = svc.exceptions(st.id, None, Some(MAIN)).await.unwrap();
    assert_eq!(
        known.iter().map(|e| (e.hour, e.clock_id)).collect::<Vec<_>>(),
        [(Some(14), special.id)]
    );

    let from = local_hour_to_utc(date, 14, paris()) - hours(1);
    assert_eq!(st.generate(from, 3, &seeded(3)).await.hours_generated, 3);
    let around = st.hours_of(MAIN, from, 3).await;
    let names: Vec<_> = around.iter().map(|h| h.clock_name.as_deref().unwrap()).collect();
    assert_eq!(names, ["Standard musique + habillage", "Spéciale", "Standard musique + habillage"]);
    assert!(around[1].entries.iter().all(|e| e.kind == ItemKind::Music));
}

#[tokio::test(flavor = "multi_thread")]
async fn as_run_history_is_respected_by_the_generation() {
    let st = LibraryStation::programmed().await;
    let mut db = st.context();
    let recent = db.query::<MediaItem>().filter("`Artist` = 'Artiste 000'", params![]);
    let mut played = AsRunEntry {
        station_id: st.id,
        media_item_id: recent.column("`Id`").await.unwrap(),
        kind: ItemKind::Music,
        title: "t".into(),
        artist: "Artiste 000".into(),
        started_at_utc: t0() - minutes(10),
        played_ms: 1,
        client_key: "k1".into(),
        ..Default::default()
    };
    db.add(&mut played).await.unwrap();
    st.generate(t0(), 1, &seeded(5)).await;
    let hour = st.hour(t0()).await;
    let mut early = hour.entries.iter().filter(|e| e.scheduled_at_utc < t0() + minutes(50));
    assert!(
        early.all(|e| e.artist != "Artiste 000"),
        "separation artiste 60 min depuis le passage a -10 min"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_loads_due_hours_once_marks_them_and_locks_them_for_regeneration() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 3, &seeded(1)).await;
    let (store, loader) = (st.store(), st.loader());
    let added = st.load_due(&loader, &store, t0(), minutes(95)).await;
    assert!(added > 20);
    let snap = store.playlist().snapshot();
    assert_eq!(snap.len(), added);
    assert_eq!((snap[0].timing, snap[0].fixed_time_utc), (EntryTiming::Hard, Some(t0())));
    assert_eq!(snap.iter().filter(|e| hard(e)).count(), 2, "heures T0 et T0+1 chargees, pas T0+2");

    assert_eq!(
        st.load_due(&loader, &store, t0() + minutes(5), minutes(90)).await,
        0,
        "pas de doublon"
    );
    assert_eq!(st.hour(t0()).await.state, 1);
    assert_eq!(st.hour(t0() + hours(2)).await.state, 0);
    let mut db = st.context();
    let unlinked = db
        .query::<LogEntryRow>()
        .filter("`State` = 1 AND `PlaylistEntryId` IS NULL", params![]);
    assert!(!unlinked.any().await.unwrap());

    let report = st.generate(t0(), 3, &seeded(2)).await;
    assert_eq!((report.hours_generated, report.hours_skipped), (1, 2));
    let locked = report.conflicts.iter().filter(|c| c.kind == ScheduleConflictKind::HourLocked);
    assert_eq!(locked.count(), 2);

    assert!(store.flush(std::time::Duration::from_secs(10)).await);
    assert_eq!(db.query::<PlaylistEntryRow>().count().await.unwrap(), added as i64);
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_cold_start_in_the_middle_of_an_hour_skips_past_lines_and_rejoins_the_schedule() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 2, &seeded(1)).await;
    let planned = st.hour(t0()).await.entries;
    let now = t0() + minutes(25);
    let store = st.store();
    let added = st.load_due(&st.loader(), &store, now, minutes(90)).await;
    let snap = store.playlist().snapshot();
    assert_eq!(snap.len(), added);
    let first = planned.iter().rposition(|e| e.scheduled_at_utc <= now).unwrap();
    assert!(
        (3..=planned.len() - 3).contains(&first),
        "25 minutes de l'heure sont passees : {first}"
    );
    assert_eq!(
        snap[0].title, planned[first].title,
        "reprise sur la ligne en cours a T0+25, pas depuis le debut de l'heure"
    );
    let hards: Vec<_> = snap.iter().filter(|e| hard(e)).map(|e| e.fixed_time_utc).collect();
    assert_eq!(
        hards,
        [Some(t0() + hours(1))],
        "le repere de debut d'heure est passe, seul celui de T0+1 reste"
    );
    let mut db = st.context();
    let skipped = db.query::<LogEntryRow>().filter("`State` = 3", params![]).to_list().await.unwrap();
    assert_eq!(skipped.len(), first, "lignes passees marquees sautees");
    assert!(skipped.iter().all(|e| e.playlist_entry_id.is_none()));
    // Playlist deja garnie (reprise a chaud) : l'heure suivante est chargee entiere, rien n'est saute.
    let more = st.load_due(&st.loader(), &store, t0() + minutes(70), minutes(90)).await;
    assert_eq!(more, 0, "T0+1 deja chargee, T0+2 non generee");
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_leaves_screen_lists_to_their_insert_list_event() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 1, &seeded(1)).await;
    let list = st
        .service()
        .save_list(&st.list("PUB15", "Écran pub H15", 15, Some(80_000)))
        .await
        .unwrap();
    let mut hour = LogHourRow {
        station_id: st.id,
        log_list_id: list.id,
        hour_start_utc: t0(),
        clock_name: Some("Pub".into()),
        entries: vec![LogEntryRow {
            media_item_id: Some(st.jingle),
            source_label: Some("PUB15".into()),
            ..row(st.id, 0, "Spot", 0, None, t0() + minutes(15))
        }],
        ..Default::default()
    };
    st.context().add(&mut hour).await.unwrap();
    let store = st.store();
    st.load_due(&st.loader(), &store, t0(), minutes(90)).await;
    let snap = store.playlist().snapshot();
    assert!(!snap.is_empty());
    assert!(
        snap.iter().all(|e| e.title != "Spot"),
        "l'ecran est insere a H+15 par son evenement, pas charge en bloc"
    );
    assert_eq!(
        st.hour_of(list.id, t0()).await.state,
        0,
        "l'heure de l'ecran reste disponible pour InsertList"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn editor_replaces_removes_inserts_moves_and_refuses_loaded_hours() {
    let st = LibraryStation::programmed().await;
    let svc = st.service();
    st.generate(t0(), 1, &seeded(1)).await;
    let hour = st.hour(t0()).await;
    let n = hour.entries.len();
    let anyone = Author::default;

    // Remplacer par un nouveau tirage : autre element, meme position, meme timing, regles verifiees.
    assert_eq!(hour.version, 1, "audit (ADR-0031) : v1 a la generation");
    assert_eq!(hour.edited_by.as_deref(), Some("génération"));
    let target = &hour.entries[3];
    let after = svc.replace_entry(st.id, target.id, None, Some(11), anyone(), None).await.unwrap();
    assert_eq!(after.version, 2, "chaque edition incremente la version");
    assert_eq!(after.edited_by.as_deref(), Some("opérateur"), "sans identite fournie");
    assert!(after.edited_at_utc.is_some());
    assert_eq!(after.entries.len(), n);
    assert_ne!(after.entries[3].media_item_id, target.media_item_id);
    assert_eq!(after.entries[3].timing, target.timing);
    assert!(after.entries[3].note.as_ref().unwrap().starts_with("remplacé"));
    let artists: Vec<&str> = after
        .entries
        .iter()
        .filter(|e| e.kind == ItemKind::Music)
        .map(|e| e.artist.as_str())
        .collect();
    assert_eq!(
        artists.iter().collect::<HashSet<_>>().len(),
        artists.len(),
        "aucun artiste deux fois dans l'heure (separation 60 min)"
    );
    assert!(after.conflicts.iter().any(|c| c.message.starts_with("Heure modifiée à la main")));

    // Remplacer par un element precis.
    let mut db = st.context();
    let chosen = db.query::<MediaItem>().filter("`Title` = 'Titre 0299'", params![]);
    let chosen = chosen.column::<i64>("`Id`").await.unwrap().unwrap();
    let after = svc
        .replace_entry(st.id, after.entries[4].id, Some(chosen), None, anyone(), None)
        .await
        .unwrap();
    assert_eq!(after.entries[4].media_item_id, Some(chosen));

    // Retirer le jingle d'ouverture : l'heure fixe passe a l'element suivant, la duree est recalculee.
    let before = after.delta_ms;
    let julie = Author::new("julie", Some("studio-1"));
    let after = svc.remove_entry(st.id, after.entries[0].id, julie, None).await.unwrap();
    assert_eq!(
        (after.version, after.edited_by.as_deref(), after.edited_from.as_deref()),
        (4, Some("julie"), Some("studio-1"))
    );
    assert!(after.conflicts.iter().any(|c| c.message.contains("par julie (studio-1) · v4")));
    assert_eq!(after.entries.len(), n - 1);
    let first = &after.entries[0];
    assert_eq!(
        (first.timing, first.fixed_time_utc, first.scheduled_at_utc),
        (EntryTiming::Hard.value(), Some(t0()), t0())
    );
    assert!(
        (before - 8000..=before).contains(&after.delta_ms),
        "8 s de jingle en moins, en partie ou en totalite absorbes par les reperes souples qui attendent leur heure"
    );

    // Inserer a la main en position 1.
    let after = svc.insert_entry(st.id, t0(), 1, chosen, MAIN, anyone(), None).await.unwrap();
    assert_eq!(after.entries.len(), n);
    let inserted = &after.entries[1];
    assert_eq!(
        (inserted.media_item_id, inserted.note.as_deref()),
        (Some(chosen), Some("ajouté à la main"))
    );
    assert_eq!(inserted.scheduled_at_utc, t0().add_ms(after.entries[0].air_length_ms.into()));

    // Deplacer la ligne 1 en position 4 : l'ordre change, les heures projetees suivent.
    let moved = inserted.id;
    let after = svc.move_entry(st.id, moved, 4, anyone(), None).await.unwrap();
    assert_eq!(after.entries[4].id, moved);
    assert!(after.entries.iter().map(|e| e.position).eq(0..n as i32));
    assert!(after.entries.is_sorted_by_key(|e| e.scheduled_at_utc));

    // Masque de diffusion (ADR-0028) : une ligne placee a la main hors de son masque est signalee, jamais refusee ; pas de doublon d'une edition a l'autre.
    let mut mask = "1".repeat(168);
    let monday_noon = 24 + 12; // lundi 12 h Paris = T0
    mask.replace_range(monday_noon..=monday_noon, "0");
    let masked = db.query::<MediaItem>().filter("`Id` = ?", params![chosen]);
    masked.update("`WeekMask` = ?", params![mask]).await.unwrap();
    let out_of_mask = |h: &radio_contracts::LogHourDto| h.conflicts.iter().filter(|c| c.message.contains("hors masque")).count();
    let after = svc.move_entry(st.id, moved, 3, anyone(), None).await.unwrap();
    assert!(after.conflicts.iter().any(|c| c.kind == ScheduleConflictKind::ItemUnavailable
        && c.severity == ConflictSeverity::Warning
        && c.message.contains("hors masque")));
    let count = out_of_mask(&after);
    assert!((1..=2).contains(&count), "une ou deux lignes portent cet element");
    let after = svc.move_entry(st.id, moved, 2, anyone(), None).await.unwrap();
    assert_eq!(out_of_mask(&after), count, "recalcule a chaque edition, jamais cumule");

    // Heure chargee dans la playlist : plus d'edition.
    st.load_due(&st.loader(), &st.store(), t0(), hours(1)).await;
    let late = svc.remove_entry(st.id, after.entries[2].id, anyone(), None).await;
    assert!(refused(core(late)).contains("déjà chargée"));
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_templates_and_clock_validation_round_trip() {
    let st = LibraryStation::new().await;
    let svc = st.service();
    assert_eq!(
        svc.rules(st.id).await.unwrap().artist_separation_min,
        60,
        "valeurs par defaut du metier"
    );
    let rules = RotationRulesDto {
        artist_separation_min: 90,
        title_separation_min: 240,
        album_separation_min: 45,
        no_consecutive_slow: false,
        slow_energy_max: 2,
        random_window_percent: 20,
        hour_tolerance_sec: 45,
        ..Default::default()
    };
    svc.save_rules(st.id, &rules).await.unwrap();
    assert_eq!(svc.rules(st.id).await.unwrap(), rules);
    svc.save_rules(st.id, &with(rules.clone(), |r| r.artist_separation_min = 75))
        .await
        .unwrap();
    assert_eq!(svc.rules(st.id).await.unwrap().artist_separation_min, 75);

    let eighties = with(sequence(st.id, "80S", "Années 80", st.music), |t| {
        t.slots[0].source.year_from = Some(1980);
        t.slots[0].source.year_to = Some(1989);
        t.slots.push(with(t.slots[0].clone(), |s| s.position = 1));
    });
    assert!(svc.save_template(&eighties).await.unwrap().id > 0);
    let back = svc.templates(st.id).await.unwrap();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].slots.len(), 2);
    assert_eq!(back[0].slots[0].source.year_from, Some(1980));
    let shorter: MusicTemplateDto = with(back[0].clone(), |t| t.slots.truncate(1));
    svc.save_template(&shorter).await.unwrap();
    let back = svc.templates(st.id).await.unwrap();
    assert_eq!((back.len(), back[0].slots.len()), (1, 1), "mise a jour par Id, sans doublon");

    let bad = ClockSlotDto {
        kind: ClockSlotKind::Item,
        ..Default::default()
    };
    let bad = svc.save_clock(&clock(st.id, "BAD", "Bad", vec![bad]), None).await;
    assert!(invalid(bad).contains("sans MediaItemId"));
    assert!(invalid(svc.set_grid(st.id, &[cell(1, 12, 9999)]).await).contains("inconnue"));
    let jingles = CategoryRuleDto {
        category_id: st.jingles,
        title_separation_min: Some(5),
        max_per_hour: Some(3),
        ..Default::default()
    };
    svc.save_category_rule(&jingles).await.unwrap();
    let stored = st.context().query::<CategoryRule>().to_list().await.unwrap();
    assert_eq!(stored.iter().map(|r| r.max_per_hour).collect::<Vec<_>>(), [Some(3)]);

    // Penalites (ADR-0027) : valeurs par defaut, aller-retour, surcharges par categorie listees et retirees quand vides
    assert_eq!((rules.track_separation_min, rules.max_penalty, rules.track_penalty), (180, 0, 100));
    let penalties = with(rules, |r| {
        r.track_separation_min = 300;
        r.max_penalty = 25;
        r.artist_penalty = 40;
    });
    svc.save_rules(st.id, &penalties).await.unwrap();
    let read = svc.rules(st.id).await.unwrap();
    assert_eq!(
        (read.track_separation_min, read.max_penalty, read.artist_penalty, read.title_penalty),
        (300, 25, 40, 80)
    );
    invalid(svc.save_rules(st.id, &with(read, |r| r.max_penalty = -1)).await);
    let own = with(jingles, |r| {
        r.artist_separation_min = Some(0);
        r.track_separation_min = Some(5);
        r.max_penalty = Some(10);
    });
    svc.save_category_rule(&own).await.unwrap();
    assert_eq!(svc.category_rules(st.id).await.unwrap(), [own]);
    let empty = |category_id| CategoryRuleDto {
        category_id,
        ..Default::default()
    };
    svc.save_category_rule(&empty(st.jingles)).await.unwrap();
    assert!(
        svc.category_rules(st.id).await.unwrap().is_empty(),
        "une surcharge sans aucune valeur est retiree"
    );
    let unknown = with(empty(999_999), |r| r.title_separation_min = Some(5));
    invalid(svc.save_category_rule(&unknown).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn generating_24_hours_with_20k_titles_stays_under_10_seconds() {
    let st = LibraryStation::new().await;
    add_songs(st.db(), st.id, st.music, 20_000, 2_000, 1000).await;
    st.default_programming().await;
    let start = Instant::now();
    let report = st.generate(t0(), 24, &seeded(1)).await;
    let elapsed = start.elapsed();
    println!(
        "20 300 titres, 24 h : {} elements, generation {:.2} s (total {elapsed:.2?})",
        report.entries, report.elapsed_seconds
    );
    assert_eq!((report.hours_generated, report.errors()), (24, 0));
    // La limite du C# vaut pour du code optimise (`--release`) ; sans optimisation, le meme calcul est environ dix fois plus lent.
    let limit = if cfg!(debug_assertions) { 180 } else { 10 };
    assert!(elapsed.as_secs() < limit, "{elapsed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn grid_sequence_is_used_by_the_generation_and_recorded_on_the_hour() {
    let st = LibraryStation::programmed().await;
    let svc = st.service();
    // Une horloge « structure » : un remplissage sur la sequence de la grille
    let structure = clock(st.id, "STRUCT", "Structure", vec![fill(0, "Musique", PickSourceDto::default())]);
    let structure = svc.save_clock(&structure, None).await.unwrap();
    let seq = svc.save_template(&sequence(st.id, "JOURNEE", "Journée", st.music)).await.unwrap();
    let on = |c: GridAssignmentDto, sequence| GridAssignmentDto {
        music_template_id: Some(sequence),
        ..c
    };
    let cells: Vec<_> = week(structure.id, MAIN).into_iter().map(|c| on(c, seq.id)).collect();
    svc.set_grid(st.id, &cells).await.unwrap();
    let grid = svc.grid(st.id, Some(MAIN)).await.unwrap();
    assert!(grid.iter().all(|g| g.music_template_id == Some(seq.id)));

    let day = DateTime::utc(2026, 10, 5, 0, 0, 0);
    let report = st.generate(day, 3, &seeded(1)).await;
    assert_eq!(report.errors(), 0, "{}", messages(&report));
    let hour = st.hour(day).await;
    assert_eq!(hour.music_template_name.as_deref(), Some("Journée"));
    assert!(!hour.entries.is_empty());

    let preview = svc.preview(st.id, day, day + hours(2), MAIN).await.unwrap();
    assert!(
        preview
            .hours
            .iter()
            .all(|h| h.music_template_id == Some(seq.id) && h.music_template_name.as_deref() == Some("Journée"))
    );
    let unknown = svc.set_grid(st.id, &[on(cell(1, 1, structure.id), 9999)]).await;
    assert!(invalid(unknown).contains("Séquence musicale #9999"));
}

fn passage(day_of_week: i32, hour: i32, log_list_id: i32, count: i32) -> AdCampaignSlotDto {
    AdCampaignSlotDto {
        day_of_week,
        hour,
        log_list_id,
        count,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn campaigns_fill_the_ad_screen_and_the_report_counts_bookings_and_plays() {
    let st = LibraryStation::new().await;
    let svc = st.service();
    let mut spot = MediaItem {
        station_id: st.id,
        category_id: Some(st.jingles),
        kind: ItemKind::Ad,
        file_path: "/a/spot.wav".into(),
        file_path_hash: hash_path("/a/spot.wav"),
        title: "Spot Garage Martin".into(),
        duration_ms: 20_000,
        auto_cue_out_ms: Some(20_000),
        search_text: "x".into(),
        ..Default::default()
    };
    st.context().add(&mut spot).await.unwrap();
    let list = svc.save_list(&st.list("PUB15", "Écran pub H15", 15, Some(80_000))).await.unwrap();
    assert_eq!(list.target_ms, Some(80_000));
    let lists = svc.lists(st.id).await.unwrap();
    assert_eq!(lists.iter().find(|l| l.code == "PUB15").unwrap().target_ms, Some(80_000));
    let screen = with(
        clock(st.id, "PUB", "Écran", vec![slot(0, ClockSlotKind::AdBreak, "Écran")]),
        |c| {
            c.log_list_id = list.id;
        },
    );
    let screen = svc.save_clock(&screen, None).await.unwrap();
    svc.set_grid(st.id, &week(screen.id, list.id)).await.unwrap();

    // Campagne en cours ou a venir quelle que soit la date du jour (la liste masque les campagnes terminees) : le lundi de la semaine prochaine.
    let today = DateTime::utc_now().to_utc().date_naive();
    let to_monday = (7 - today.weekday().num_days_from_monday()) % 7;
    let monday = today + Days::new(u64::from(to_monday) + 7);
    let campaign = AdCampaignDto {
        station_id: st.id,
        name: "Garage Martin".into(),
        advertiser: Some("Garage Martin SARL".into()),
        media_item_id: spot.id,
        start_date: monday,
        end_date: monday + Days::new(13),
        priority: 3,
        is_active: true,
        slots: vec![passage(1, 8, list.id, 1), passage(1, 9, list.id, 2), passage(2, 8, list.id, 1)],
        ..Default::default()
    };
    let c = svc.save_campaign(&campaign).await.unwrap();
    assert!(c.id > 0);
    assert_eq!(
        (c.media_title.as_deref(), c.media_duration_ms),
        (Some("Spot Garage Martin"), Some(20_000))
    );
    assert_eq!(c.weekly_bookings(), 4);
    let known = svc.campaigns(st.id, false).await.unwrap();
    assert_eq!(known.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Garage Martin"]);

    // Generation de l'ecran du lundi 8 h et 9 h (Paris) : 1 puis 2 passages ; 10 h : ecran vide (information)
    let day = local_hour_to_utc(monday, 8, paris());
    let report = st.generate(day, 3, &list_only(1, list.id)).await;
    assert_eq!(report.errors(), 0, "{}", messages(&report));
    let screens = st.hours_of(list.id, day, 3).await;
    let sizes: Vec<usize> = screens.iter().map(|h| h.entries.len()).collect();
    assert_eq!(sizes, [1, 2, 0]);
    assert_eq!(screens[0].entries[0].source_label.as_deref(), Some("PUB · Garage Martin"));
    assert_eq!(
        screens[0].delta_ms,
        20_000 - 80_000,
        "ecart calcule sur la cible de l'ecran, pas sur l'heure"
    );

    // Preuve de passage : 4 reservations la premiere semaine, 1 passage reel dans l'as-run
    let mut play = AsRunEntry {
        station_id: st.id,
        media_item_id: Some(spot.id),
        kind: ItemKind::Ad,
        title: "Spot Garage Martin".into(),
        started_at_utc: day + minutes(15),
        played_ms: 20_000,
        source: "server".into(),
        ..Default::default()
    };
    st.context().add(&mut play).await.unwrap();
    let r = svc.campaign_report(st.id, c.id, day - hours(8), day + hours(7 * 24)).await.unwrap();
    assert_eq!((r.booked, r.played), (4, 1));
    let plays: Vec<_> = r.plays.iter().map(|p| p.started_at_utc).collect();
    assert_eq!(plays, [day + minutes(15)]);
    assert_eq!(r.media_title, "Spot Garage Martin");

    // Validation : spot inconnu, periode inversee, ecran inconnu
    let unknown = with(c.clone(), |c| c.media_item_id = 999_999);
    assert!(invalid(svc.save_campaign(&unknown).await).contains("Spot"));
    let inverted = with(c.clone(), |c| c.end_date = monday - Days::new(1));
    invalid(svc.save_campaign(&inverted).await);
    let elsewhere = with(c.clone(), |c| c.slots = vec![passage(1, 8, 4242, 1)]);
    assert!(invalid(svc.save_campaign(&elsewhere).await).contains("Écran"));

    // Remplacement de la grille de passages et suppression
    let moved = with(c.clone(), |c| c.slots = vec![passage(3, 12, list.id, 1)]);
    assert_eq!(svc.save_campaign(&moved).await.unwrap().slots.len(), 1);
    assert!(svc.delete_campaign(st.id, c.id).await.unwrap());
    assert!(svc.campaigns(st.id, true).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_loads_the_next_planned_hour_on_demand() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 3, &seeded(1)).await;
    let (store, loader) = (st.store(), st.loader());
    st.load_due(&loader, &store, t0(), minutes(5)).await; // T0 seule : horizon court
    let first = loader.load_next_hour(st.id, &store, t0() + minutes(5)).await.unwrap();
    assert_eq!(
        first.hour_start_utc,
        Some(t0() + hours(1)),
        "la prochaine heure planifiee, sans attendre H:55"
    );
    assert!(first.added > 10);
    assert_eq!(st.hour(t0() + hours(2)).await.state, 0, "une seule heure a la fois");
    let second = loader.load_next_hour(st.id, &store, t0() + minutes(6)).await.unwrap();
    assert_eq!(second.hour_start_utc, Some(t0() + hours(2)));
    let none = loader.load_next_hour(st.id, &store, t0() + minutes(7)).await.unwrap();
    assert_eq!((none.added, none.hour_start_utc), (0, None), "plus rien de planifie");
}

/// Heures principales generees avant toute horloge (station creee avant sa grille) : vides, en base.
async fn with_empty_hours(n: i64) -> LibraryStation {
    let st = LibraryStation::new().await;
    st.generate(t0(), n, &seeded(1)).await;
    let mut db = st.context();
    assert_eq!(
        db.query::<LogEntryRow>().count().await.unwrap(),
        0,
        "sans horloge, les heures sont vides"
    );
    assert_eq!(db.query::<LogHourRow>().count().await.unwrap(), n);
    st
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generation_that_keeps_existing_hours_still_refills_empty_untouched_hours_once_the_grid_has_clocks() {
    let st = with_empty_hours(4).await;
    st.set_hour(MAIN, t0() + hours(3), "`IsManuallyEdited` = 1").await;
    let keep = |seed| GenerationOptions {
        overwrite: false,
        ..seeded(seed)
    };
    let none = st.generate(t0(), 4, &keep(2)).await;
    assert_eq!(
        (none.hours_generated, none.errors()),
        (0, 0),
        "toujours sans horloge : rien ne change, et pas d'erreur à chaque nuit"
    );

    st.default_programming().await;
    let report = st.generate(t0(), 4, &keep(2)).await;
    assert_eq!(
        report.hours_generated, 3,
        "les heures vides jamais retouchées comptent comme manquantes"
    );
    assert_eq!(report.hours_skipped, 1, "l'heure vidée à la main reste vide");
    let all = st.hours_of(MAIN, t0(), 4).await;
    assert!(all[..3].iter().all(|h| h.entries.len() > 10));
    assert!(all[3].entries.is_empty());

    let again = st.generate(t0(), 4, &keep(3)).await;
    assert_eq!(again.hours_generated, 0, "une heure remplie n'est plus touchée sans écraser");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_loader_refills_an_empty_hour_from_the_grid_just_before_loading_it_and_the_button_takes_it_instead_of_the_next_one() {
    let st = with_empty_hours(3).await;
    st.default_programming().await;
    let store = st.store();
    assert_eq!(
        st.load_due(&st.loader(), &store, t0() - minutes(10), minutes(15)).await,
        0,
        "sans service de programmation : chargée telle quelle, vide"
    );
    assert_eq!(st.hour(t0()).await.state, 1);

    let loader = st.loader().with_scheduling(st.service());
    let next = loader.load_next_hour(st.id, &store, t0() + minutes(10)).await.unwrap();
    assert_eq!(
        next.hour_start_utc,
        Some(t0() + hours(1)),
        "l'heure suivante, vide en base, est regénérée puis chargée : pas celle d'après"
    );
    assert!(next.added > 10);
    assert_eq!(of_hour(&store.playlist().snapshot(), t0() + hours(1)), next.added);
    assert!(
        st.hour(t0() + hours(2)).await.entries.is_empty(),
        "seule l'heure chargée est regénérée"
    );
}

/// Nombre de lignes de playlist d'une heure de log.
fn of_hour(list: &[PlaylistEntry], hour: DateTime) -> usize {
    list.iter().filter(|e| e.log_hour_utc == Some(hour)).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn load_hour_of_another_hour_goes_next_whole_without_fixed_times_and_replaces_only_its_own_upcoming_lines() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 3, &seeded(1)).await;
    let store = st.store();
    let loader = st.loader().with_scheduling(st.service());
    st.load_due(&loader, &store, t0(), minutes(5)).await;
    let manual = store.playlist().append(loose("inséré à la main", EntryOrigin::Manual)).id();
    let current = of_hour(&store.playlist().snapshot(), t0());

    // Heure d'apres (deux heures plus loin), chargee en entier : en suivant, devant ce qui etait a venir, sans heure fixe.
    let far = t0() + hours(2);
    let later = loader
        .load_hour(st.id, &store, far + minutes(17), t0() + minutes(10), false)
        .await
        .unwrap();
    assert!(later.ok);
    assert_eq!((later.expired, later.replaced), (0, 0));
    let snap = store.playlist().snapshot();
    let first = snap.iter().position(PlaylistEntry::is_pending).unwrap();
    assert!(
        snap[first..first + later.added]
            .iter()
            .all(|e| e.log_hour_utc == Some(far) && e.timing == EntryTiming::Normal && e.fixed_time_utc.is_none()),
        "l'heure part tout de suite, en suivant, sans attendre ni sauter son top"
    );
    assert!(
        snap.iter().position(|e| e.id == manual).unwrap() > first,
        "ce qui était à venir passe après"
    );
    assert_eq!(st.hour(far).await.state, 1);

    // La meme heure une seconde fois : ses propres lignes a venir sont remplacees, le reste ne bouge pas.
    let again = loader.load_hour(st.id, &store, far, t0() + minutes(12), false).await.unwrap();
    assert!(again.ok);
    assert_eq!(again.replaced, later.added, "jamais deux fois la même heure en attente");
    let snap = store.playlist().snapshot();
    assert_eq!(of_hour(&snap, far), later.added);
    assert_eq!(of_hour(&snap, t0()), current, "l'heure en cours n'est pas touchée");
    assert!(snap.iter().any(|e| e.id == manual));
    let missing = loader
        .load_hour(st.id, &store, t0() + hours(5), t0() + minutes(12), false)
        .await
        .unwrap();
    assert!(missing.refusal.unwrap().contains("pas encore générée"));
}

#[tokio::test(flavor = "multi_thread")]
async fn loading_the_current_hour_replaces_everything_upcoming_and_aligns_on_the_moment_the_line_on_air_hands_over() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 2, &seeded(1)).await;
    let rows = st.hour(t0()).await.entries;
    let now = rows[5].scheduled_at_utc.add_ms(10_000);
    let store = st.store();
    let loader = st.loader().with_scheduling(st.service());
    // A l'antenne : une ligne de 3 min qui laisse la place 5 s apres le depart prevu de la huitieme ligne de l'heure.
    let on_air = store.playlist().append(PlaylistEntry {
        title: "à l'antenne".into(),
        artist: "A".into(),
        file_path: "/m/air.flac".into(),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            ..Default::default()
        },
        status: EntryStatus::Playing,
        started_at_utc: Some(rows[7].scheduled_at_utc.add_ms(-175_000)),
        ..Default::default()
    });
    store.playlist().append(loose("inséré à la main", EntryOrigin::Manual));
    let next = loader.load_hour(st.id, &store, t0() + hours(1), now, false).await.unwrap();
    assert!(next.ok, "l'heure suivante, en suivant");
    let pending = || store.playlist().snapshot().iter().filter(|e| e.is_pending()).count();
    let upcoming = pending();

    let res = loader.load_hour(st.id, &store, t0(), now, true).await.unwrap();
    assert!(res.ok, "{:?}", res.refusal);
    assert_eq!(res.replaced, upcoming, "l'heure en cours remplace tout ce qui était à venir");
    assert_eq!(
        res.expired, 7,
        "calée sur l'instant où la ligne à l'antenne laisse la place, pas sur le clic"
    );
    let snap = store.playlist().snapshot();
    assert_eq!(snap[0].id, on_air.id(), "l'élément à l'antenne va au bout");
    assert!(
        snap[1..8]
            .iter()
            .all(|e| e.status == EntryStatus::Skipped && e.note.as_ref().unwrap().contains("expiré")),
        "visibles, jamais jouées"
    );
    assert_eq!(snap[8].status, EntryStatus::Queued);
    assert_eq!(
        snap[8].title, rows[7].title,
        "l'heure reprend à la ligne prévue quand l'antenne se libère"
    );
    assert_eq!(snap[8].timing, EntryTiming::Normal, "elle part tout de suite");
    assert!(
        snap.iter()
            .all(|e| e.log_hour_utc != Some(t0() + hours(1)) && e.title != "inséré à la main")
    );
    assert_eq!(st.hour(t0() + hours(1)).await.state, 0, "l'heure suivante remplacée revient à H:45");
    let hour = st.hour(t0()).await;
    assert_eq!(hour.state, 1);
    assert!(hour.entries[..7].iter().all(|e| e.state == 3));

    let before = pending();
    let late = loader.load_hour(st.id, &store, t0(), t0() + hours(2), true).await.unwrap();
    assert!(
        late.refusal.unwrap().contains("chargez-la en entier"),
        "une heure passée ne se cale pas sur l'heure"
    );
    assert_eq!(pending(), before, "un refus ne retire rien");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_hour_removed_on_purpose_stays_out_of_the_automatic_loader_and_comes_back_with_load_hour() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 2, &seeded(1)).await;
    let store = st.store();
    let loader = st.loader().with_scheduling(st.service());
    st.load_due(&loader, &store, t0(), minutes(5)).await;
    let second = t0() + hours(1);
    let next = loader.load_next_hour(st.id, &store, t0() + minutes(10)).await.unwrap();
    assert_eq!(next.hour_start_utc, Some(second));

    let removed = store.playlist().remove_pending(|e| e.log_hour_utc() == Some(second));
    assert_eq!(removed, next.added);
    assert_eq!(
        st.load_due(&loader, &store, t0() + minutes(50), minutes(15)).await,
        0,
        "le chargement automatique ne ramène pas une heure retirée exprès"
    );
    assert_eq!(of_hour(&store.playlist().snapshot(), second), 0);

    let back = loader.load_hour(st.id, &store, second, t0() + minutes(50), false).await.unwrap();
    assert!(back.ok, "{:?}", back.refusal);
    assert_eq!(back.added, next.added, "« Charger une heure » la remet");
}

#[tokio::test(flavor = "multi_thread")]
async fn clearing_the_playlist_gives_the_removed_upcoming_hours_back_to_the_automatic_loader_but_not_the_current_hour() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 3, &seeded(1)).await;
    let (store, loader) = (st.store(), st.loader());
    st.load_due(&loader, &store, t0(), minutes(5)).await;
    for minute in [10, 11] {
        loader.load_next_hour(st.id, &store, t0() + minutes(minute)).await.unwrap();
    }
    let pending = store.playlist().snapshot();
    let loaded: HashSet<DateTime> = pending.iter().filter(|e| e.is_pending()).filter_map(|e| e.log_hour_utc).collect();
    assert_eq!(loaded.len(), 3);

    store.playlist().clear_pending();
    let released = loader
        .release_removed_hours(st.id, &store, loaded, t0() + minutes(20))
        .await
        .unwrap();
    assert_eq!(released, 2, "les deux heures à venir, pas celle en cours");
    assert_eq!(
        st.hour(t0()).await.state,
        1,
        "l'heure en cours reste chargée : rechargée seulement à la demande"
    );
    assert_eq!(st.hour(t0() + hours(1)).await.state, 0);
    assert!(st.hour(t0() + hours(2)).await.entries.iter().all(|e| e.state == 0));

    let back = st.load_due(&loader, &store, t0() + minutes(46), minutes(15)).await;
    assert!(back > 10, "l'heure suivante revient à H:45 comme si rien n'avait été chargé");
    let snap = store.playlist().snapshot();
    assert_eq!(of_hour(&snap, t0() + hours(1)), snap.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn load_next_hour_never_jumps_to_an_hour_planned_days_later() {
    let st = LibraryStation::programmed().await;
    let far = t0() + hours(3 * 24);
    st.generate(far, 2, &seeded(1)).await; // trou de programmation d'ici la
    let res = st.loader().load_next_hour(st.id, &st.store(), t0() + minutes(20)).await.unwrap();
    assert_eq!(
        (res.added, res.hour_start_utc),
        (0, None),
        "rien de planifie dans les deux prochaines heures : on ne charge pas une heure trois jours plus tot"
    );
    assert_eq!(st.hour(far).await.state, 0, "l'heure lointaine reste a charger a son heure");
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_inserts_the_hour_at_its_place_never_twice_even_when_the_button_and_the_timer_race() {
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 3, &seeded(1)).await;
    let (store, loader) = (st.store(), st.loader());
    st.load_due(&loader, &store, t0(), minutes(5)).await;
    // Deja en fin de playlist : une insertion de l'animateur, et un element a heure imposee prevu apres l'heure suivante.
    let manual = store.playlist().append(loose("inséré à la main", EntryOrigin::Manual)).id();
    let half_past = t0() + minutes(150);
    let flash = store
        .playlist()
        .append(PlaylistEntry {
            timing: EntryTiming::Hard,
            fixed_time_utc: Some(half_past),
            ..loose("flash T0+2:30", EntryOrigin::Other)
        })
        .id();

    let (second, third) = (t0() + hours(1), t0() + hours(2));
    let next = loader.load_next_hour(st.id, &store, t0() + minutes(10)).await.unwrap();
    assert_eq!(next.hour_start_utc, Some(second));
    let snap = store.playlist().snapshot();
    let first = snap.iter().position(|e| e.log_hour_utc == Some(second)).unwrap();
    assert_eq!(
        snap[first - 1].id,
        manual,
        "l'insertion de l'animateur reste devant : elle etait la pour passer avant"
    );
    let block = &snap[first..first + next.added];
    assert!(
        block.iter().all(|e| e.log_hour_utc == Some(second) && e.origin == EntryOrigin::Log),
        "l'heure est d'un seul bloc"
    );
    assert_eq!(of_hour(&snap, second), next.added);
    assert_eq!(
        snap.last().unwrap().id,
        flash,
        "ce qui est prevu plus tard reste apres l'heure chargee, pas derriere elle en fin de liste"
    );
    assert!(
        snap[..first].iter().filter_map(|e| e.log_hour_utc).all(|h| h == t0()),
        "juste apres l'heure precedente"
    );

    // Base remise a « non chargee » (erreur de manipulation) : l'heure deja en playlist n'est pas reinseree.
    st.set_hour(MAIN, second, "`State` = 0").await;
    let mut db = st.context();
    for row in st.rows_of(MAIN, second).await {
        let row = db.query::<LogEntryRow>().filter("`Id` = ?", params![row.id]);
        row.update("`State` = 0", params![]).await.unwrap();
    }
    assert_eq!(st.load_due(&loader, &store, t0() + minutes(50), DEFAULT_HORIZON).await, 0);
    assert_eq!(store.playlist().snapshot().len(), snap.len(), "pas de doublon");

    // Bouton « Charger l'heure suivante » et chargement periodique en meme temps : une seule insertion.
    let now = t0() + minutes(50);
    let (button, timer) = tokio::join!(
        loader.load_next_hour(st.id, &store, now),
        loader.load_due_hours(st.id, &store, now, minutes(75))
    );
    let after = store.playlist().snapshot();
    let loaded = of_hour(&after, third);
    assert!(loaded > 10);
    assert_eq!(button.unwrap().added + timer.unwrap(), loaded, "chargee une seule fois");
    // Le flash de T0+2:30, insere en avance, est range parmi les lignes de T0+2 a son heure (sinon, a 2:30, la regle des restes sauterait toute la demi-heure qui le
    // precederait dans la liste).
    let at = after.iter().position(|e| e.id == flash).unwrap();
    assert_eq!(after[at - 1].log_hour_utc, Some(third));
    assert!(after[at - 1].scheduled_at_utc.unwrap() <= half_past);
    if let Some(next) = after.get(at + 1) {
        assert!(next.scheduled_at_utc.unwrap() > half_past);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn log_loader_default_horizon_brings_the_next_hour_at_quarter_to() {
    assert_eq!(
        DEFAULT_HORIZON,
        minutes(15),
        "le top du debut d'heure doit etre en playlist bien avant ses 30 s de prechargement"
    );
    let st = LibraryStation::programmed().await;
    st.generate(t0(), 2, &seeded(1)).await;
    let (store, loader) = (st.store(), st.loader());
    st.load_due(&loader, &store, t0(), minutes(5)).await;
    assert_eq!(
        st.load_due(&loader, &store, t0() + minutes(44), DEFAULT_HORIZON).await,
        0,
        "a H:44 l'heure suivante n'est pas encore chargee"
    );
    let quarter_to = (t0() + minutes(45)).add_ms(1000);
    assert!(st.load_due(&loader, &store, quarter_to, DEFAULT_HORIZON).await > 10, "vers H:45");
}

/// Une ligne de 12 s d'une heure importee.
fn row(station_id: i32, position: i32, title: &str, timing: i32, fixed_time_utc: Option<DateTime>, at: DateTime) -> LogEntryRow {
    LogEntryRow {
        station_id,
        position,
        kind: ItemKind::Jingle,
        title: title.into(),
        file_path: format!("/j/{position}.wav"),
        duration_ms: 12_000,
        cue_out_ms: Some(12_000),
        air_length_ms: 12_000,
        timing,
        fixed_time_utc,
        scheduled_at_utc: at,
        source_label: Some("TOP HORAIRE AUTO".into()),
        ..Default::default()
    }
}

/// Charge une heure importee dix minutes avant son debut.
async fn load_imported(st: &LibraryStation, hour: DateTime, clock: &str, entries: Vec<LogEntryRow>) -> Vec<PlaylistEntry> {
    let lines = entries.len();
    let mut imported = LogHourRow {
        station_id: st.id,
        hour_start_utc: hour,
        clock_name: Some(clock.into()),
        entries,
        ..Default::default()
    };
    st.context().add(&mut imported).await.unwrap();
    let store = st.store();
    assert_eq!(st.load_due(&st.loader(), &store, hour - minutes(10), DEFAULT_HORIZON).await, lines);
    store.playlist().snapshot()
}

#[tokio::test(flavor = "multi_thread")]
async fn soft_marker_at_the_start_of_the_hour_is_loaded_as_a_hard_time_and_mid_hour_softs_keep_their_meaning() {
    let st = LibraryStation::new().await;
    let h = t0() + hours(3 * 24);
    let at = |minute| h + minutes(minute);
    let entries = vec![
        row(st.id, 0, "TopHoraireReseaux", 2, Some(h), h), // StartOfHour Timing="Soft"
        row(st.id, 1, "titre", 0, None, at(1)),
        row(st.id, 2, "repère souple", 2, Some(at(20)), at(20)), // en cours d'heure : reste souple
        row(st.id, 3, "flash", 1, Some(at(30)), at(30)),
    ];
    let snap = load_imported(&st, h, "Import mAirList", entries).await;
    let timings: Vec<EntryTiming> = snap.iter().map(|e| e.timing).collect();
    assert_eq!(
        timings,
        [EntryTiming::Hard, EntryTiming::Normal, EntryTiming::Soft, EntryTiming::Hard]
    );
    assert_eq!(snap[0].fixed_time_utc, Some(h), "le top part a 00:00 pile");
    assert!(snap.iter().all(|e| e.log_hour_utc == Some(h) && e.origin == EntryOrigin::Log));
    let stored: Vec<i32> = st.rows_of(MAIN, h).await.iter().map(|r| r.timing).collect();
    assert_eq!(stored, [2, 0, 2, 1], "le log et les horloges en base ne changent pas");
}

#[tokio::test(flavor = "multi_thread")]
async fn first_line_of_an_hour_without_start_marker_is_loaded_as_a_hard_time_at_the_top() {
    let st = LibraryStation::new().await;
    let h = t0() + hours(4 * 24);
    // horloge sans repere « Start de l'heure » : le top n'a pas d'heure fixe en base
    let entries = vec![
        row(st.id, 0, "TopHoraireMonde", 0, None, h),
        row(st.id, 1, "titre", 0, None, h + minutes(1)),
    ];
    let snap = load_imported(&st, h, "FLUX - General sans info", entries).await;
    let times: Vec<_> = snap.iter().map(|e| (e.timing, e.fixed_time_utc)).collect();
    assert_eq!(
        times,
        [(EntryTiming::Hard, Some(h)), (EntryTiming::Normal, None)],
        "une heure commence toujours a son top, meme sans repere de debut dans l'horloge"
    );
}
