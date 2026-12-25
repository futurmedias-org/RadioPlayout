//! Voix preparees a l'avance (`VoiceSlotServiceTests`, complement ADR-0014 du 2026-11-02) : generation des emplacements, remplissage a la meme place avec revision du
//! precedent, reenregistrement (precedent restaure, ancienne prise purgeable), vidage, refus, retrait d'un emplacement vide au chargement de l'heure (incident, heure fixe
//! reportee, sans trou), conservation a la regeneration, lecture des voix a preparer.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{NaiveDate, TimeDelta};
use radio_automation::{EntryTiming, PlaylistEntry};
use radio_contracts::{
    ClockDto, ClockSlotDto, ClockSlotKind, ConflictSeverity, CuePointsDto, DateTime, IncidentDto, ItemKind, LogEntryDto, LogHourDto,
    LogListDto, RegisterVoiceTrackRequest, ScheduleConflictDto, ScheduleConflictKind, VoiceDuckDto, VoiceOverlayDto,
    VoiceTrackScheduleKind, VoiceTrackScheduleState, voice_slot_rules,
};
use radio_server_core::scheduling::log_generator::{HourRequest, LogGenerator};
use radio_server_core::scheduling::log_loader::{LoadedLine, drop_empty_voice_slots};
use radio_server_core::scheduling::scheduling_service::{Author, GenerationOptions};
use radio_server_core::scheduling::{LogLoader, scheduling_mapping};
use radio_server_core::voice_tracking::VoiceTrackScheduleService;
use radio_server_data::{ClockSlot, LogEntryRow, params};

use crate::common::{invalid, refused};
use crate::data::{OPENING_LABEL, OPENING_MS, Voices, cues, departures, line, only, update_hour, wav};
use crate::scheduling_data as synthetic;

/// Mardi 1er decembre 2026, 11 h a Paris ; « maintenant » est la veille.
fn t0() -> DateTime {
    DateTime::utc(2026, 12, 1, 10, 0, 0)
}

fn now() -> DateTime {
    t0() - TimeDelta::days(1)
}

const NOMINAL_MS: i32 = voice_slot_rules::DEFAULT_NOMINAL_MS;
const PROG: Author<'static> = Author {
    by: Some("prog"),
    from: None,
};

/// La voix commence `segue_ms` dans le jingle, qui fond en `fade_ms`.
fn over_jingle(segue_ms: i32, fade_ms: i32) -> CuePointsDto {
    cues(0, 8_000, Some(segue_ms), Some(fade_ms))
}

fn opening(h: &LogHourDto) -> &LogEntryDto {
    only(h.entries.iter().filter(|e| e.voice_slot_ms == Some(OPENING_MS)))
}

fn half_past(h: &LogHourDto) -> &LogEntryDto {
    only(h.entries.iter().filter(|e| e.voice_slot_ms == Some(NOMINAL_MS)))
}

fn in_slot(v: &Voices, ms: i32, slot: i64) -> RegisterVoiceTrackRequest {
    RegisterVoiceTrackRequest {
        log_entry_id_slot: Some(slot),
        ..v.take(ms, now())
    }
}

// ------------------------------------------------------------------ generation

#[tokio::test]
async fn generation_places_empty_slots_with_their_label_nominal_duration_and_timing_counted_in_the_hour() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 1, 7).await;

    let e = &hour.entries;
    assert_eq!((&*e[0].title, e[0].timing), ("Jingle station", EntryTiming::Hard.value()));
    let slot = opening(&hour);
    assert_eq!(slot.position, 1, "juste après le jingle, comme dans l'horloge");
    assert_eq!((slot.kind, slot.media_item_id), (ItemKind::Voicetrack, None));
    assert_eq!(slot.file_path, "");
    assert!(slot.is_empty_voice_slot());
    assert_eq!(slot.title, OPENING_LABEL);
    assert_eq!(slot.source_label.as_deref(), Some(OPENING_LABEL));
    assert_eq!(slot.note.as_deref(), Some(voice_slot_rules::PENDING_NOTE));
    assert_eq!(slot.duration_ms, OPENING_MS);
    assert_eq!(slot.air_length_ms, OPENING_MS, "sa durée nominale compte dans le minutage");
    assert_eq!(slot.scheduled_at_utc, t0().add_ms(e[0].air_length_ms.into()));
    assert_eq!(
        e[2].scheduled_at_utc,
        slot.scheduled_at_utc.add_ms(OPENING_MS.into()),
        "le titre suivant part après la voix prévue"
    );

    let half = half_past(&hour);
    assert_eq!(half.title, voice_slot_rules::PENDING_TITLE, "sans libellé");
    assert_eq!(half.source_label, None);
    assert_eq!(
        half.timing,
        EntryTiming::Soft.value(),
        "l'emplacement prend le repère souple de :30 comme un élément"
    );
    assert_eq!(half.fixed_time_utc, Some(t0() + TimeDelta::minutes(30)));

    let total: i32 = e.iter().map(|e| e.air_length_ms).sum();
    assert!((total - hour.planned_ms).abs() <= 120_000);
    let short = |c: &&ScheduleConflictDto| c.kind == ScheduleConflictKind::HourUnderrun && c.severity == ConflictSeverity::Error;
    assert_eq!(hour.conflicts.iter().find(short), None, "les remplissages tiennent compte des voix");
    assert!(!hour.is_manually_edited);

    // Le creneau garde sa duree et son libelle ; une duree hors bornes est refusee, un emplacement dans une horloge d'ecran aussi.
    let sched = v.scheduling();
    let clock = only(sched.clocks(v.station_id).await.unwrap().into_iter().filter(|c| c.code == "VT"));
    let labelled = only(clock.slots.iter().filter(|s| s.label.as_deref() == Some(OPENING_LABEL)));
    assert_eq!(labelled.duration_ms, Some(OPENING_MS));
    let mut too_long = clock.clone();
    for slot in too_long.slots.iter_mut().filter(|s| s.kind == ClockSlotKind::VoiceTrack) {
        slot.duration_ms = Some(3_600_000);
    }
    assert!(invalid(sched.save_clock(&too_long, None).await).contains("voice track"));
    let list = LogListDto {
        station_id: v.station_id,
        code: "ECRAN15".into(),
        name: "Écran H15".into(),
        insert_offset_min: Some(15),
        sort_order: 1,
        ..Default::default()
    };
    let in_screen = ClockDto {
        station_id: v.station_id,
        code: "ECR".into(),
        name: "Écran".into(),
        slots: vec![ClockSlotDto {
            kind: ClockSlotKind::VoiceTrack,
            ..Default::default()
        }],
        log_list_id: sched.save_list(&list).await.unwrap().id,
        ..Default::default()
    };
    assert!(invalid(sched.save_clock(&in_screen, None).await).contains("liste principale"));
}

#[test]
fn generator_alone_counts_the_slot_before_the_end_of_the_hour_and_ignores_it_in_a_screen_list() {
    let context = || synthetic::context(synthetic::library(300, 40), synthetic::rules());
    let voice = ClockSlot {
        id: 102,
        position: 2,
        kind: ClockSlotKind::VoiceTrack,
        label: Some("Fin d'heure".into()),
        duration_ms: Some(30_000),
        ..Default::default()
    };
    let slots = vec![synthetic::marker(0, 0, 1), synthetic::fill(1, synthetic::src(1)), voice];
    let clock = synthetic::clock("VT", slots);
    let plan = synthetic::generate(&mut LogGenerator::new(context()), synthetic::t0(), &clock);
    let last = plan.entries.last().unwrap();
    assert_eq!((last.voice_slot_ms, last.kind), (Some(30_000), ItemKind::Voicetrack));
    assert_eq!(last.title, "Fin d'heure");
    assert!(
        plan.delta_ms.abs() <= 30_000,
        "le remplissage réserve la voix de fin d'heure : l'heure, voix comprise, tient dans sa tolérance"
    );

    let screen = LogGenerator::new(context()).generate_hour(HourRequest {
        hour_start_utc: synthetic::t0(),
        clock: Some(clock),
        log_list_id: 3,
        target_ms: Some(120_000),
        ..Default::default()
    });
    assert!(screen.entries.iter().all(|e| e.voice_slot_ms.is_none()));
    assert!(screen.conflicts.iter().any(|c| c.message.contains("liste principale")));
}

// ------------------------------------------------------------------ remplissage, reenregistrement, vidage

#[tokio::test]
async fn filling_a_slot_puts_the_voice_at_the_same_place_revises_the_previous_and_notes_who_recorded() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 1, 7).await;
    let slot = opening(&hour);
    let jingle = &hour.entries[0];
    assert_eq!(jingle.cues.segue_ms, None);

    // Prise de 12 s, en un appel (depot + remplissage) ; la voix commence 6 s dans le jingle, qui fond en 2 s.
    let take = RegisterVoiceTrackRequest {
        previous_cues: Some(over_jingle(6_000, 2_000)),
        ..in_slot(&v, 12_000, slot.id)
    };
    let (placed, after) = v.place(&v.service_at(now()), &take).await;

    assert_eq!(
        after.entries.len(),
        hour.entries.len(),
        "la voix prend la place de l'emplacement, rien n'est inséré"
    );
    let filled = line(&after, slot.id);
    assert_eq!(filled.position, slot.position);
    assert_eq!(filled.voice_slot_ms, Some(OPENING_MS), "c'est toujours l'emplacement prévu");
    assert!(!filled.is_empty_voice_slot());
    assert_eq!(filled.media_item_id, Some(placed.track.media_item_id));
    assert_eq!(filled.file_path, placed.track.file_path);
    assert_eq!(filled.source_label.as_deref(), Some(OPENING_LABEL));
    assert_eq!(filled.cues.segue_ms, Some(10_500));
    assert_eq!(filled.air_length_ms, 10_350, "du cue-in au départ du suivant");
    let note = filled.note.as_deref().unwrap();
    assert!(
        note.starts_with("voice track enregistré le ") && !note.contains("Julie"),
        "le nom reste sur le voice track (la note part aussi chez l'agent)"
    );
    let revised = line(&after, jingle.id);
    assert_eq!((revised.cues.segue_ms, revised.cues.fade_out_ms), (Some(6_000), Some(2_000)));
    assert_eq!(revised.air_length_ms, 6_000);
    assert_eq!(
        after.entries[2].scheduled_at_utc,
        t0().add_ms(6_000 + 10_350),
        "l'heure est recalculée"
    );
    assert!(!after.is_manually_edited, "la structure de l'heure reste celle de l'horloge");
    assert_eq!(after.version, hour.version + 1);
    assert_eq!(after.edited_by.as_deref(), Some("julie"));
    assert_eq!(after.edited_from.as_deref(), Some("10.0.0.5"));
}

#[tokio::test]
async fn recording_again_restores_the_previous_before_revising_it_and_leaves_the_old_take_to_the_purge_then_clearing_returns_to_record() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 1, 7).await;
    let (slot, jingle, station) = (opening(&hour).id, hour.entries[0].id, v.station_id);
    let svc = v.service_at(now());
    let first = RegisterVoiceTrackRequest {
        title: "Première prise".into(),
        ..v.take(12_000, now() - TimeDelta::days(40))
    };
    let first = v.register(&first).await;
    let cues = over_jingle(6_000, 2_000);
    svc.fill_slot(station, slot, first.media_item_id, Some(&cues), None, None, None)
        .await
        .unwrap();

    // Nouvelle prise : le jingle repart de ses marqueurs d'origine, puis prend la revision de la nouvelle prise.
    let second = RegisterVoiceTrackRequest {
        title: "Seconde prise".into(),
        ..v.take(9_000, now())
    };
    let second = v.register(&second).await;
    let duck = VoiceDuckDto {
        duck_db: -9.0,
        down_ms: 300,
        up_ms: 600,
    };
    let cues = over_jingle(7_000, 1_000);
    let retaken = svc.fill_slot(station, slot, second.media_item_id, Some(&cues), Some(&duck), Some("marc"), None);
    let retaken = retaken.await.unwrap();
    let filled = line(&retaken, slot);
    assert_eq!(filled.media_item_id, Some(second.media_item_id));
    assert_eq!(filled.title, "Seconde prise");
    assert_eq!(filled.duck, Some(duck));
    assert!(filled.note.as_ref().unwrap().starts_with("voice track enregistré le "));
    assert_eq!(line(&retaken, jingle).cues.segue_ms, Some(7_000));
    let row = row(&v, slot).await;
    assert_eq!(row.voice_slot_prev_entry_id, Some(jingle));
    assert_eq!(
        row.voice_slot_prev_segue_ms, None,
        "le segue d'origine du jingle, pas celui de la première prise"
    );
    assert_eq!(row.voice_slot_prev_fade_out_ms, Some(3_000));

    // L'ancienne prise n'est plus référencée : la purge la retire (fichier compris), la nouvelle reste.
    assert_eq!(svc.purge(station, TimeDelta::days(30)).await.unwrap(), 1);
    assert!(!std::fs::exists(&first.file_path).unwrap());
    assert!(std::fs::exists(&second.file_path).unwrap());

    // Vider : l'emplacement redevient « à enregistrer », le jingle retrouve ses marqueurs d'origine.
    let clear = async || svc.clear_slot(station, slot, Some("marc"), Some("10.0.0.6")).await.unwrap();
    let cleared = clear().await;
    assert_eq!(line(&cleared, slot), line(&hour, slot), "comme à la génération");
    let restored = line(&cleared, jingle);
    assert_eq!((restored.cues.segue_ms, restored.cues.fade_out_ms), (None, Some(3_000)));
    assert_eq!(restored.air_length_ms, 8_000);
    let places = |h: &LogHourDto| h.entries.iter().map(|e| (e.id, e.position)).collect::<Vec<_>>();
    assert_eq!(places(&cleared), places(&hour));
    assert_eq!(departures(&cleared), departures(&hour), "l'heure revient à son minutage généré");
    // Vider deux fois ne fait rien de plus ; la seconde prise, détachée, redevient purgeable.
    assert_eq!(clear().await.version, cleared.version);
    let of_second = "`MediaItemId` = ?";
    let mut db = v.context();
    let lines = db.query::<LogEntryRow>().filter(of_second, params![second.media_item_id]);
    assert!(lines.first().await.unwrap().is_none());
}

async fn row(v: &Voices, id: i64) -> LogEntryRow {
    let mut db = v.context();
    let row = db.query::<LogEntryRow>().filter("`Id` = ?", params![id]).first().await;
    row.unwrap().unwrap()
}

#[tokio::test]
async fn filling_is_refused_outside_an_editable_slot_and_never_leaves_an_orphan_take() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 1, 7).await;
    let (slot, station) = (opening(&hour).id, v.station_id);
    let music = hour.entries.iter().find(|e| e.kind == ItemKind::Music).unwrap().id;
    let svc = v.service_at(now());
    let vt = v.register(&v.take(5_000, now())).await.media_item_id;

    let fill = async |station, line, voice| svc.fill_slot(station, line, voice, None, None, None, None).await;
    assert!(invalid(fill(station, music, vt).await).contains("pas un emplacement"));
    assert!(invalid(fill(station, slot, v.jingle_id).await).contains("pas un voice track"));
    assert!(invalid(fill(station + 99, slot, vt).await).contains("inconnue"));
    let both = RegisterVoiceTrackRequest {
        log_entry_id_before: Some(music),
        ..in_slot(&v, 5_000, slot)
    };
    let bytes = wav(5_000);
    invalid(svc.register_and_insert(&both, bytes.as_slice(), false, None, None).await);

    // Heure commencee : refusee, et la prise visant l'emplacement n'est pas ecrite.
    let started = v.service_at(t0() + TimeDelta::minutes(1));
    let files = v.files();
    let late = in_slot(&v, 5_000, slot);
    let late = started.register_and_insert(&late, bytes.as_slice(), false, None, None).await;
    assert!(refused(late).contains("commencée"));
    assert_eq!(v.files(), files, "aucun fichier orphelin");

    v.update_hour(t0(), "`State` = 1").await;
    let loaded = svc.clear_slot(station, slot, None, None).await;
    assert!(refused(loaded).contains("déjà chargée"));
    // Une voix libre ne se cale pas sur un emplacement vide.
    v.update_hour(t0(), "`State` = 0").await;
    let anchored = svc.insert_into_log(station, slot, vt, None, None, None, None).await;
    assert!(invalid(anchored).contains("emplacement"));
}

/// L'heure change entre la lecture et l'ecriture (le C# ecrasait alors l'autre poste, ou remplissait une heure deja prise par le chargeur).
#[tokio::test]
async fn a_slot_is_neither_filled_nor_cleared_when_its_hour_changed_since_it_was_read() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 1, 7).await;
    let (slot, station) = (opening(&hour).id, v.station_id);
    let vt = v.register(&v.take(5_000, now())).await.media_item_id;
    let recorded = half_past(&hour).id;
    let svc = v.service_at(now());
    svc.fill_slot(station, recorded, vt, None, None, None, None).await.unwrap();
    for (change, why) in [
        ("`Version` = `Version` + 1", "a été modifiée entre-temps"),
        ("`State` = 1", "chargée dans la playlist"),
    ] {
        for clears in [false, true] {
            v.update_hour(t0(), "`State` = 0").await;
            let before = v.hour(t0()).await;
            let mut other = v.context();
            other.begin_transaction().await.unwrap();
            update_hour(&mut other, t0(), change).await;
            let svc = svc.clone();
            let edit = tokio::spawn(async move {
                match clears {
                    true => svc.clear_slot(station, recorded, None, None).await,
                    false => svc.fill_slot(station, slot, vt, None, None, None, None).await,
                }
            });
            tokio::time::sleep(Duration::from_millis(500)).await;
            other.commit().await.unwrap();
            let refusal = refused(edit.await.unwrap());
            assert!(refusal.contains(why), "{change}, vidage {clears} : {refusal}");
            assert_eq!(v.hour(t0()).await.entries, before.entries, "{change}, vidage {clears}");
        }
    }
}

#[tokio::test]
async fn removing_or_replacing_a_filled_slot_gives_the_previous_its_cues_back() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 2, 7).await;
    let next = v.hour(t0() + TimeDelta::hours(1)).await;
    let slots = [opening(&hour).id, opening(&next).id];
    for slot in slots {
        let take = RegisterVoiceTrackRequest {
            previous_cues: Some(over_jingle(6_000, 2_000)),
            ..in_slot(&v, 9_000, slot)
        };
        v.place(&v.service_at(now()), &take).await;
    }

    let sched = v.scheduling();
    let removed = sched.remove_entry(v.station_id, slots[0], PROG, None).await.unwrap();
    assert!(removed.entries.iter().all(|e| e.id != slots[0]));
    let jingle = &removed.entries[0].cues;
    assert_eq!(
        (jingle.segue_ms, jingle.fade_out_ms),
        (None, Some(3_000)),
        "le jingle n'est plus suivi de la voix : il retrouve sa fin"
    );

    let replaced = sched.replace_entry(v.station_id, slots[1], Some(v.jingle_id), None, PROG, None);
    let replaced = replaced.await.unwrap();
    assert_eq!(
        replaced.entries[1].voice_slot_ms, None,
        "remplacé par un élément : ce n'est plus un emplacement"
    );
    assert_eq!(replaced.entries[0].cues.segue_ms, None);
}

// ------------------------------------------------------------------ chargement

#[tokio::test]
async fn loading_drops_empty_slots_from_the_playlist_without_a_gap_and_raises_a_readable_incident() {
    let v = Voices::with_slots().await;
    let hour = v.generate(t0(), 1, 7).await;
    let (placed, hour) = v.place(&v.service_at(now()), &in_slot(&v, 12_000, opening(&hour).id)).await;
    let half = half_past(&hour);
    let previous = &hour.entries[half.position as usize - 1];
    let following = &hour.entries[half.position as usize + 1];

    let incidents: Arc<Mutex<Vec<IncidentDto>>> = Arc::default();
    let raised = incidents.clone();
    // Un incident qui echoue ne fait pas echouer le chargement.
    let loader = LogLoader::new(v.db().clone()).with_incidents(Arc::new(move |i| {
        raised.lock().unwrap().push(i);
        panic!("poste injoignable");
    }));
    let (store, writer) = v.playlist().await;
    let early = t0() - TimeDelta::minutes(10);
    let port = store.clone() as _;
    let added = loader.load_due_hours(v.station_id, &port, early, TimeDelta::minutes(15));
    assert_eq!(
        added.await.unwrap(),
        hour.entries.len() - 1,
        "l'emplacement vide n'entre pas dans la playlist"
    );

    let list = store.playlist().snapshot();
    let voice = only(list.iter().filter(|e| e.kind == ItemKind::Voicetrack));
    assert_eq!(
        voice.media_item_id,
        Some(placed.track.media_item_id),
        "la voix enregistrée part à l'antenne"
    );
    let same = |e: &&PlaylistEntry| e.title == following.title && e.artist == following.artist;
    let next = only(list.iter().filter(same));
    assert_eq!(
        next.timing,
        EntryTiming::Soft,
        "le titre suivant reprend le repère de :30 de l'emplacement retiré"
    );
    assert_eq!(next.fixed_time_utc, Some(t0() + TimeDelta::minutes(30)));
    assert_eq!(
        next.scheduled_at_utc,
        Some(following.scheduled_at_utc.add_ms(-i64::from(NOMINAL_MS))),
        "il avance de la durée prévue de la voix : pas de trou"
    );

    let incident = only(incidents.lock().unwrap().clone());
    assert_eq!(incident.kind, "voicetrack");
    let at = half.scheduled_at_utc.in_zone(synthetic::paris());
    assert_eq!(
        incident.message,
        format!(
            "voice track non enregistrée : {}, après « {} »",
            at.naive().format("%H:%M"),
            previous.title
        )
    );
    let dropped = row(&v, half.id).await;
    assert_eq!((dropped.state, dropped.playlist_entry_id), (3, None));
    assert!(dropped.note.unwrap().contains("non enregistrée"));
    assert_eq!(v.hour(t0()).await.state, 1);
    writer.dispose().await;
}

#[test]
fn an_empty_slot_opening_the_hour_hands_the_top_of_the_hour_to_the_next_line() {
    let row = |position: i32, kind, title: &str, ms: i32, slot: bool| LogEntryRow {
        id: i64::from(position) + 1,
        position,
        kind,
        title: title.into(),
        file_path: if slot { String::new() } else { format!("/m/{position}.flac") },
        duration_ms: ms,
        cue_out_ms: Some(ms),
        segue_ms: Some(ms),
        air_length_ms: ms,
        scheduled_at_utc: t0().add_ms(if position == 0 {
            0
        } else {
            20_000 + (i64::from(position) - 1) * 200_000
        }),
        voice_slot_ms: slot.then_some(ms),
        source_label: slot.then(|| "Bonjour".into()),
        ..Default::default()
    };
    let mut rows = [
        row(0, ItemKind::Voicetrack, "Bonjour", 20_000, true),
        row(1, ItemKind::Music, "Titre A", 200_000, false),
        row(2, ItemKind::Music, "Titre B", 200_000, false),
    ];
    let lines = rows.iter().enumerate().map(|(row, r)| LoadedLine {
        row,
        entry: scheduling_mapping::to_hour_playlist_entry(r, t0(), 0),
    });
    let lines = lines.collect();
    let mut incidents = Vec::new();
    let mut loaded: Vec<&mut LogEntryRow> = rows.iter_mut().collect();
    let quarter_to = t0() - TimeDelta::minutes(15);
    let kept = drop_empty_voice_slots(&mut loaded, lines, synthetic::paris(), quarter_to, &mut incidents);

    assert!(kept.iter().map(|l| l.row).eq([1, 2]));
    let top = &kept[0].entry;
    assert_eq!(top.timing, EntryTiming::Hard, "une heure commence toujours à son top");
    assert_eq!((top.fixed_time_utc, top.scheduled_at_utc), (Some(t0()), Some(t0())));
    assert_eq!(kept[1].entry.scheduled_at_utc, Some(t0().add_ms(200_000)));
    let expected = "voice track non enregistrée : 11:00, avant « Titre A » (Bonjour)";
    assert_eq!(only(incidents).message, expected);
    assert_eq!(rows[0].state, 3);
}

// ------------------------------------------------------------------ regeneration

#[tokio::test]
async fn regeneration_keeps_hours_with_a_recorded_voice_and_says_why_but_regenerates_hours_with_only_empty_slots() {
    let v = Voices::with_slots().await;
    let station = v.station_id;
    let first = v.generate(t0(), 3, 7).await;
    let [h1, h2] = [1, 2].map(|n| t0() + TimeDelta::hours(n));
    let (second, third) = (v.hour(h1).await, v.hour(h2).await);
    v.place(&v.service_at(now()), &in_slot(&v, 8_000, opening(&first).id)).await;
    // Voix libre posee apres une ligne (comportement d'avant : l'heure n'etait gardee qu'avec l'option « conserver les heures modifiées »).
    let free = RegisterVoiceTrackRequest {
        log_entry_id_before: Some(second.entries[3].id),
        ..v.take(6_000, now())
    };
    v.place(&v.service_at(now()), &free).await;

    let sched = v.scheduling();
    let options = GenerationOptions {
        overwrite: true,
        seed: Some(99),
        keep_manual: false,
        ..Default::default()
    };
    let report = sched.generate(station, t0(), t0() + TimeDelta::hours(3), &options).await.unwrap();

    assert_eq!(
        (report.hours_generated, report.hours_skipped),
        (1, 2),
        "seule l'heure aux emplacements vides est regénérée"
    );
    let locked = |c: &&ScheduleConflictDto| c.kind == ScheduleConflictKind::HourLocked;
    let kept: Vec<_> = report.conflicts.iter().filter(locked).collect();
    assert_eq!(kept.len(), 2);
    let explained = |m: &str| m.contains("voix enregistrée") && m.contains("conservée");
    assert!(kept.iter().all(|c| c.severity == ConflictSeverity::Info && explained(&c.message)));
    for (hour, count) in [(t0(), "1 emplacement rempli"), (h1, "1 voix libre")] {
        let why = only(kept.iter().filter(|c| c.hour_start_utc == hour));
        assert!(why.message.contains(count), "{}", why.message);
    }
    let ids = |h: &LogHourDto| h.entries.iter().map(|e| e.id).collect::<Vec<_>>();
    assert_eq!(ids(&v.hour(t0()).await), ids(&first), "lignes inchangées");
    let regenerated = v.hour(h2).await;
    assert_eq!(regenerated.version, third.version + 1);
    let empty = regenerated.entries.iter().filter(|e| e.is_empty_voice_slot());
    assert_eq!(empty.count(), 2, "ses emplacements sont reposés, vides");

    // Regenerer une heure precise : meme protection, meme explication.
    let one = sched.regenerate_hour(station, t0(), None, 0, None).await.unwrap();
    assert_eq!(one.hours_generated, 0);
    let why = only(one.conflicts.iter().filter(locked));
    assert!(why.advice.as_ref().unwrap().contains("videz"));

    // Une fois l'emplacement vide, l'heure se regenere normalement.
    let svc = v.service_at(now());
    svc.clear_slot(station, opening(&first).id, None, None).await.unwrap();
    let again = sched.regenerate_hour(station, t0(), None, 0, None).await.unwrap();
    assert_eq!(again.hours_generated, 1);
}

// ------------------------------------------------------------------ lecture des voix a preparer

#[tokio::test]
async fn schedule_lists_empty_and_filled_slots_free_voices_and_overlays_hour_by_hour_with_context_and_totals() {
    let v = Voices::with_slots().await;
    let station = v.station_id;
    let first = v.generate(t0(), 2, 7).await;
    let (slot, jingle) = (opening(&first).id, first.entries[0].id);
    let recorded_at = now() - TimeDelta::hours(3);
    let take = RegisterVoiceTrackRequest {
        recorded_at_utc: recorded_at,
        previous_cues: Some(over_jingle(6_000, 2_000)),
        ..in_slot(&v, 12_000, slot)
    };
    let (placed, _) = v.place(&v.service_at(now()), &take).await;
    let next = t0() + TimeDelta::hours(1);
    let free = RegisterVoiceTrackRequest {
        recorded_by: "Marc".into(),
        title: "VT libre".into(),
        log_entry_id_before: Some(v.hour(next).await.entries[4].id),
        ..v.take(6_000, now())
    };
    let (_, second) = v.place(&v.service_at(now()), &free).await;
    let host = &second.entries[8];
    let overlay = VoiceOverlayDto {
        media_item_id: Some(v.register(&v.take(5_000, now())).await.media_item_id),
        offset_ms: 30_000,
        ..Default::default()
    };
    let svc = v.service_at(now());
    svc.set_overlay(station, host.id, Some(&overlay), None, None).await.unwrap();

    let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
    let read = async |to, now| {
        VoiceTrackScheduleService::new(v.db().clone())
            .get(station, day(1), day(to), now)
            .await
    };
    let schedule = read(2, Some(now())).await.unwrap();

    assert_eq!((&*schedule.station_code, &*schedule.time_zone), ("RADIO", "Europe/Paris"));
    assert!(schedule.days.iter().map(|d| d.date).eq([day(1), day(2)]));
    assert_eq!((schedule.days[1].hours.len(), schedule.days[1].generated_hours), (0, 0));
    let today = &schedule.days[0];
    assert_eq!(today.generated_hours, 2);
    assert!(today.hours.iter().map(|h| h.hour).eq([11, 12]));
    assert_eq!(
        today.to_record, 3,
        "l'emplacement de :30 de la première heure et les deux de la seconde"
    );
    assert_eq!(today.recorded, 3);
    assert_eq!(today.to_record_ms, NOMINAL_MS + OPENING_MS + NOMINAL_MS);
    assert_eq!(schedule.to_record, 3);

    let h11 = &today.hours[0];
    assert_eq!((h11.editable, &h11.read_only_reason), (true, &None));
    assert_eq!((h11.to_record, h11.recorded, h11.recorded_ms), (1, 1, 12_000 - 400));
    let filled = &h11.items[0];
    assert_eq!(filled.kind, VoiceTrackScheduleKind::Slot);
    assert_eq!(filled.state, VoiceTrackScheduleState::Recorded);
    assert_eq!((filled.log_entry_id, filled.position), (slot, 1));
    assert_eq!(filled.label.as_deref(), Some(OPENING_LABEL));
    assert_eq!(filled.nominal_ms, Some(OPENING_MS));
    assert_eq!(filled.media_item_id, Some(placed.track.media_item_id));
    assert_eq!(filled.recorded_by.as_deref(), Some("Julie"));
    assert_eq!(filled.recorded_at_utc, Some(recorded_at));
    assert_eq!((filled.offset_ms, filled.scheduled_at_utc), (6_000, t0().add_ms(6_000)));
    let before = filled.previous.as_ref().unwrap();
    assert_eq!(before.log_entry_id, jingle);
    assert_eq!(
        (before.cues.segue_ms, before.cues.fade_out_ms),
        (None, Some(3_000)),
        "marqueurs d'avant la prise : la nouvelle prise se cale sur eux"
    );
    assert_eq!(before.air_length_ms, 8_000);
    let after = filled.next.as_ref().unwrap();
    assert_eq!(after.kind, ItemKind::Music);
    assert!(after.media_item_id.is_some());
    assert_eq!((after.intro_ms(), after.outro_ms()), (Some(12_000), Some(9_000)));
    let empty = &h11.items[1];
    assert_eq!(empty.state, VoiceTrackScheduleState::ToRecord);
    assert_eq!((&empty.label, empty.duration_ms), (&None, NOMINAL_MS));
    assert_eq!((empty.media_item_id, &empty.recorded_by), (None, &None));
    let around = [&empty.previous, &empty.next].map(|c| c.as_ref().unwrap());
    assert_eq!(around.map(|c| c.kind), [ItemKind::Music; 2]);
    assert_ne!(around[0].log_entry_id, around[1].log_entry_id);

    let h12 = &today.hours[1];
    use VoiceTrackScheduleKind::{Free, Overlay, Slot};
    assert!(h12.items.iter().map(|i| i.kind).eq([Slot, Free, Overlay, Slot]));
    let free = &h12.items[1];
    assert_eq!(
        (free.title.as_deref(), free.recorded_by.as_deref()),
        (Some("VT libre"), Some("Marc"))
    );
    assert_eq!(free.label, None);
    let overlay = &h12.items[2];
    assert_eq!(overlay.host.as_ref().unwrap().log_entry_id, host.id);
    assert_eq!(overlay.overlay_offset_ms, Some(30_000));
    assert_eq!(overlay.scheduled_at_utc, host.scheduled_at_utc.add_ms(30_000));
    assert_eq!(overlay.previous.as_ref().unwrap().log_entry_id, second.entries[7].id);
    // Emplacement en tete d'une heure (apres le jingle) : son precedent est le jingle de l'heure ; le premier jingle de l'heure suit la fin de l'heure d'avant.
    assert_eq!(h12.items[0].previous.as_ref().unwrap().hour_start_utc, next);

    // Heure chargee ou commencee : non modifiable, dit pourquoi ; plus de 14 jours : refuse.
    v.update_hour(t0(), "`State` = 1").await;
    let later = read(1, Some(t0() + TimeDelta::minutes(70))).await.unwrap();
    let [h11, h12] = &later.days[0].hours[..] else {
        panic!("deux heures attendues");
    };
    assert!(!h11.editable && h11.items.iter().all(|i| !i.editable));
    assert!(h11.read_only_reason.as_ref().unwrap().contains("chargée"));
    assert_eq!(h12.read_only_reason.as_deref(), Some("heure commencée"));
    assert!(invalid(read(15, None).await).contains("14"));
}
