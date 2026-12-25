//! Log de demonstration : memes regles et memes phrases que le serveur.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{NaiveDate, TimeDelta};
use radio_client_core::generation_tracking::GenerationProgress;
use radio_client_core::log_store::LogStore;
use radio_client_core::{Error, Progress, block_on};
use radio_client_presentation::services::demo_log_store::{DemoLogOptions, DemoLogStore};
use radio_client_presentation::services::demo_media_store::DemoMediaStore;
use radio_contracts::*;

const FUTURE: (i32, u32, u32) = (2031, 3, 3);

fn store() -> DemoLogStore {
    DemoLogStore::with_options(
        7,
        DemoLogOptions {
            time_zone: TimeZone::UTC,
            ..Default::default()
        },
    )
}

fn today() -> NaiveDate {
    DateTime::utc_now().date()
}

fn tomorrow() -> NaiveDate {
    today() + TimeDelta::days(1)
}

/// Une heure de demain, deja generee par la demonstration.
fn hour(n: i64) -> DateTime {
    let now = DateTime::utc_now();
    DateTime::from_ticks(now.ticks() - now.time_of_day_ticks(), now.kind()) + TimeDelta::hours(24 + n)
}

async fn read(s: &DemoLogStore, at: DateTime) -> LogHourDto {
    s.get_hours(1, at, at + TimeDelta::hours(1)).await.unwrap().remove(0)
}

fn items(schedule: &VoiceTrackScheduleDto) -> Vec<VoiceTrackScheduleItemDto> {
    schedule.days.iter().flat_map(|d| &d.hours).flat_map(|h| h.items.clone()).collect()
}

fn slots(schedule: &VoiceTrackScheduleDto) -> Vec<VoiceTrackScheduleItemDto> {
    items(schedule)
        .into_iter()
        .filter(|i| i.kind == VoiceTrackScheduleKind::Slot)
        .collect()
}

fn to_record(i: &VoiceTrackScheduleItemDto) -> bool {
    i.state == VoiceTrackScheduleState::ToRecord
}

fn segue_of(hour: &LogHourDto, id: i64) -> Option<i32> {
    hour.entries.iter().find(|e| e.id == id).unwrap().cues.segue_ms
}

fn fill(media_item_id: i64, previous_cues: Option<CuePointsDto>) -> VoiceSlotFillRequest {
    VoiceSlotFillRequest {
        media_item_id,
        previous_cues,
        duck: None,
    }
}

// ------------------------------------------------------------------ voix preparees

#[test]
fn demo_schedule_lists_tomorrows_slots_with_their_context_and_totals() {
    block_on(async {
        let store = store();
        let s = store.get_voice_track_schedule(1, tomorrow(), 1).await.unwrap();
        assert_eq!(s.days.len(), 1);
        assert_eq!(s.days[0].generated_hours, 24, "la demonstration genere le lendemain en entier");
        let slots = slots(&s);
        assert_eq!(slots.len(), 24, "deux emplacements par heure, de 7 h a 18 h");
        assert_eq!(
            slots.iter().filter(|i| !to_record(i)).count(),
            4,
            "9 h, 12 h, 15 h et 18 h ont deja leur voix d'ouverture"
        );
        assert_eq!((s.to_record, s.to_record_ms), (20, 340_000));
        assert!(
            slots
                .iter()
                .all(|i| i.editable && i.previous.is_some() && i.next.is_some() && i.nominal_ms.is_some())
        );
        let first = slots.iter().find(|i| to_record(i)).unwrap();
        assert_eq!((first.label.as_deref(), first.duration_ms), (Some("VT après l'ouverture"), 20_000));
        assert_eq!(first.previous.as_ref().unwrap().kind, ItemKind::Music);
        assert_eq!(first.next.as_ref().unwrap().kind, ItemKind::Music);
        let done = slots.iter().find(|i| !to_record(i)).unwrap();
        assert_eq!(done.recorded_by.as_deref(), Some("julie"));
        assert!(done.title.as_ref().unwrap().starts_with("VT : après "));
        let refused = store.get_voice_track_schedule(1, tomorrow(), 15).await;
        assert!(
            matches!(refused, Err(Error::InvalidArgument(_))),
            "14 jours au plus, comme le serveur"
        );
    });
}

#[test]
fn demo_fill_revises_the_previous_line_and_a_retake_starts_again_from_the_cues_before_the_take() {
    block_on(async {
        let store = store();
        store.configure(|o| o.current_user = "admin".to_owned());
        let schedule = store.get_voice_track_schedule(1, tomorrow(), 1).await.unwrap();
        let slot = slots(&schedule).into_iter().find(to_record).unwrap();
        let id = slot.log_entry_id;
        let previous = slot.previous.unwrap();
        let before = previous.cues.clone();
        let segue = before.segue_ms.unwrap() - 2_000;
        let revised = |segue_ms, fade_out_ms| {
            Some(CuePointsDto {
                segue_ms: Some(segue_ms),
                fade_out_ms,
                ..before.clone()
            })
        };

        let hour = store.fill_voice_slot(1, id, &fill(77, revised(segue, Some(1_500)))).await.unwrap();
        let line = hour.entries.iter().find(|e| e.id == id).unwrap();
        assert!(line.is_voice_slot() && !line.is_empty_voice_slot());
        assert_eq!((line.media_item_id, line.voice_slot_ms), (Some(77), Some(20_000)));
        assert_eq!(
            segue_of(&hour, previous.log_entry_id),
            Some(segue),
            "le precedent enchaine a l'instant ou la voix commence"
        );
        assert!(!hour.is_manually_edited, "la structure de l'heure reste celle de l'horloge");

        let schedule = store.get_voice_track_schedule(1, tomorrow(), 1).await.unwrap();
        let listed = items(&schedule).into_iter().find(|i| i.log_entry_id == id).unwrap();
        assert!(!to_record(&listed));
        assert_eq!(listed.recorded_by.as_deref(), Some("admin"));
        assert_eq!(
            listed.previous.unwrap().cues.segue_ms,
            before.segue_ms,
            "ses marqueurs d'avant la prise"
        );

        let hour = store
            .fill_voice_slot(1, id, &fill(78, revised(segue - 1_000, before.fade_out_ms)))
            .await
            .unwrap();
        assert_eq!(
            segue_of(&hour, previous.log_entry_id),
            Some(segue - 1_000),
            "la reprise part des marqueurs d'avant"
        );

        let hour = store.clear_voice_slot(1, id).await.unwrap();
        let line = hour.entries.iter().find(|e| e.id == id).unwrap();
        assert!(line.is_empty_voice_slot());
        assert_eq!(
            (line.title.as_str(), line.air_length_ms, line.file_path.as_str()),
            ("VT après l'ouverture", 20_000, "")
        );
        assert_eq!(
            segue_of(&hour, previous.log_entry_id),
            before.segue_ms,
            "vider rend au precedent sa fin"
        );
        assert_eq!(
            store.clear_voice_slot(1, id).await.unwrap(),
            hour,
            "vider un emplacement vide ne fait rien"
        );
    });
}

#[test]
fn demo_refuses_like_the_server_a_line_that_is_not_a_slot_and_a_loaded_hour() {
    block_on(async {
        let store = store();
        let yesterday = store.get_voice_track_schedule(1, today() - TimeDelta::days(1), 1).await.unwrap();
        if let Some(past) = slots(&yesterday).into_iter().find(|i| !i.editable) {
            let filled = store.fill_voice_slot(1, past.log_entry_id, &fill(1, None)).await;
            assert!(matches!(filled, Err(Error::InvalidOperation(_))), "heure chargee ou passee : 409");
            assert!(matches!(
                store.clear_voice_slot(1, past.log_entry_id).await,
                Err(Error::InvalidOperation(_))
            ));
        }
        let hour = read(&store, hour(0)).await;
        let music = hour.entries.iter().find(|e| e.kind == ItemKind::Music).unwrap();
        let refused = store.fill_voice_slot(1, music.id, &fill(1, None)).await.unwrap_err();
        assert!(matches!(refused, Error::InvalidArgument(_)));
        assert!(refused.to_string().contains("n'est pas un emplacement voice track"));
    });
}

#[test]
fn demo_regeneration_keeps_an_hour_whose_slot_holds_a_recorded_voice() {
    block_on(async {
        let store = store();
        let schedule = store.get_voice_track_schedule(1, tomorrow(), 1).await.unwrap();
        let slot = slots(&schedule).into_iter().find(to_record).unwrap();
        store.fill_voice_slot(1, slot.log_entry_id, &fill(77, None)).await.unwrap();
        let report = store.regenerate_hour(1, slot.hour_start_utc).await.unwrap();
        assert_eq!(report.hours_generated, 0);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].kind, ScheduleConflictKind::HourLocked);
        assert!(report.conflicts[0].message.contains("voix enregistrée"));
        let hour = read(&store, slot.hour_start_utc).await;
        assert!(
            hour.entries
                .iter()
                .any(|e| e.id == slot.log_entry_id && e.media_item_id == Some(77))
        );
    });
}

#[test]
fn a_filled_slot_takes_the_voice_the_local_store_knows() {
    block_on(async {
        let store = store();
        store.configure(|o| {
            o.voice_lookup = Some(Arc::new(|id| {
                Some(VoiceTrackDto {
                    media_item_id: id,
                    file_path: "/vt/5.wav".to_owned(),
                    duration_ms: 7_000,
                    cues: CuePointsDto {
                        cue_out_ms: Some(7_000),
                        segue_ms: Some(6_500),
                        ..Default::default()
                    },
                    title: "Bonjour".to_owned(),
                    ..Default::default()
                })
            }));
        });
        let schedule = store.get_voice_track_schedule(1, tomorrow(), 1).await.unwrap();
        let slot = slots(&schedule).into_iter().find(to_record).unwrap();
        let hour = store.fill_voice_slot(1, slot.log_entry_id, &fill(5, None)).await.unwrap();
        let line = hour.entries.iter().find(|e| e.id == slot.log_entry_id).unwrap();
        assert_eq!(
            (line.title.as_str(), line.file_path.as_str(), line.duration_ms, line.air_length_ms),
            ("Bonjour", "/vt/5.wav", 7_000, 6_500)
        );
    });
}

// ------------------------------------------------------------------ sequences

fn none() -> PickSourceDto {
    PickSourceDto::default()
}

#[test]
fn the_demo_store_applies_the_server_rule_with_the_server_sentences() {
    block_on(async {
        let demo = store();
        let free = demo
            .save_template(&MusicTemplateDto {
                station_id: 1,
                code: "libre".to_owned(),
                name: "Libre".to_owned(),
                slots: vec![MusicTemplateSlotDto {
                    source: PickSourceDto {
                        category_id: Some(4),
                        ..none()
                    },
                    ..Default::default()
                }],
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(
            (free.code.as_str(), free.delete_blockers),
            ("LIBRE", Some(Vec::new())),
            "l'enregistrement dit deja qu'elle peut partir"
        );
        let id = free.id;

        // Chaque usage est nomme, dans l'ordre du serveur : horloges (codes tries), cases de grille (toutes listes et rotations), exceptions de date.
        let clocks = demo.get_clocks(1).await.unwrap();
        for code in ["WEEKEND", "MATIN"] {
            let mut clock = clocks.iter().find(|c| c.code == code).unwrap().clone();
            clock.slots.push(ClockSlotDto {
                position: 99,
                kind: ClockSlotKind::Template,
                label: Some("Bloc".to_owned()),
                music_template_id: Some(id),
                ..Default::default()
            });
            demo.save_clock(&clock).await.unwrap();
        }
        let cell = |day_of_week, hour, clock_id, rotation: &str, log_list_id, music_template_id| GridAssignmentDto {
            day_of_week,
            hour,
            clock_id,
            rotation: rotation.to_owned(),
            log_list_id,
            music_template_id,
        };
        let used = [
            cell(2, 3, 3, grid_rotation::DEFAULT, 0, Some(id)),
            cell(2, 3, 3, "w1of2", 0, Some(id)),
            cell(1, 7, 5, grid_rotation::DEFAULT, 1, Some(id)),
        ];
        demo.set_grid(1, &used).await.unwrap();
        let exception = GridExceptionDto {
            date: NaiveDate::from_ymd_opt(2020, 1, 1).unwrap(),
            clock_id: 3,
            note: Some("Passée".to_owned()),
            music_template_id: Some(id),
            ..Default::default()
        };
        let exception = demo.add_exception(1, &exception).await.unwrap();
        let expected = sequence_deletion::blockers("LIBRE", &["MATIN", "WEEKEND"], 3, 1);
        assert_eq!(expected.len(), 3);
        let blockers = |list: Vec<MusicTemplateDto>| list.into_iter().find(|t| t.id == id).unwrap().delete_blockers.unwrap();
        assert_eq!(blockers(demo.get_templates(1).await.unwrap()), expected);

        // Le refus est la premiere raison ; liberee usage par usage, la raison suivante prend la tete, puis elle part.
        let refusal = |result: radio_client_core::Result<MusicTemplateDto>| match result {
            Err(Error::InvalidOperation(message)) => message,
            other => panic!("{other:?}"),
        };
        assert_eq!(refusal(demo.delete_template(1, id).await), expected[0]);
        for mut clock in demo.get_clocks(1).await.unwrap() {
            let before = clock.slots.len();
            clock.slots.retain(|s| s.music_template_id != Some(id));
            if clock.slots.len() < before {
                demo.save_clock(&clock).await.unwrap();
            }
        }
        assert_eq!(refusal(demo.delete_template(1, id).await), expected[1]);
        let freed = [
            cell(2, 3, 3, grid_rotation::DEFAULT, 0, None),
            cell(2, 3, 0, "w1of2", 0, None),
            cell(1, 7, 5, grid_rotation::DEFAULT, 1, None),
        ];
        demo.set_grid(1, &freed).await.unwrap();
        assert_eq!(refusal(demo.delete_template(1, id).await), expected[2]);
        demo.remove_exception(1, exception.id).await.unwrap();
        assert!(blockers(demo.get_templates(1).await.unwrap()).is_empty());
        assert_eq!(demo.delete_template(1, id).await.unwrap().code, "LIBRE");
        assert!(demo.get_templates(1).await.unwrap().iter().all(|t| t.id != id));
        assert!(matches!(demo.delete_template(1, id).await, Err(Error::InvalidArgument(_))));
        assert_eq!(demo.calls().template_deletes, 5);
    });
}

#[test]
fn an_older_server_is_never_asked_to_delete_a_sequence() {
    block_on(async {
        let demo = store();
        demo.configure(|o| o.deletes_sequences = false);
        assert!(!demo.deletes_templates());
        let refused = demo.delete_template(1, 3).await.unwrap_err();
        assert!(matches!(&refused, Error::NotSupported(m) if m == sequence_deletion::TOO_OLD));
        assert_eq!(demo.calls().template_deletes, 0);
        assert!(demo.get_templates(1).await.unwrap().iter().all(|t| t.delete_blockers.is_none()));
    });
}

// ------------------------------------------------------------------ generation suivie

fn period(hours: i64) -> GenerationRequestDto {
    let (y, m, d) = FUTURE;
    let from = DateTime::utc(y, m, d, 0, 0, 0);
    GenerationRequestDto {
        from_utc: from,
        to_utc: from + TimeDelta::hours(hours),
        ..Default::default()
    }
}

#[test]
fn a_demo_generation_that_fails_is_never_left_running() {
    block_on(async {
        let demo = store();
        demo.configure(|o| o.generation_hour_delay = Duration::from_millis(50));
        let request = GenerationRequestDto {
            all_lists: Some(true),
            ..period(6)
        };
        assert!(
            tokio::time::timeout(Duration::from_millis(120), demo.run_generation(1, &request, None))
                .await
                .is_err()
        );
        let last = demo.current_generation(1).await.unwrap().unwrap();
        assert_eq!(last.state, GenerationJobState::Failed, "jamais « en cours » pour toujours");
        assert_eq!(last.error.as_deref(), Some("génération de démonstration abandonnée"));
        assert!(last.finished_utc.is_some());
        demo.run_generation(1, &period(1), None).await.expect("la suivante part");
    });
}

#[test]
fn a_generation_is_followed_hour_by_hour_and_a_second_one_is_refused() {
    block_on(async {
        let demo = store();
        demo.configure(|o| o.generation_hour_delay = Duration::from_millis(10));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let progress: Progress<GenerationProgress> = Arc::new(move |p: GenerationProgress| sink.lock().unwrap().push(p.job));
        let request = GenerationRequestDto {
            hour_from: Some(6),
            hour_to: Some(9),
            ..period(24)
        };
        let run = demo.run_generation(1, &request, Some(&progress));
        let second = async {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let job = demo.current_generation(1).await.unwrap().unwrap();
            assert_eq!(job.state, GenerationJobState::Running);
            let refused = demo.run_generation(1, &period(1), None).await;
            (refused, demo.follow_generation(1, job, None).await.unwrap())
        };
        let (report, (refused, followed)) = futures_util::future::join(run, second).await;
        let report = report.unwrap();
        assert!(matches!(refused, Err(Error::GenerationInProgress(r)) if r.running.is_some() && r.message.contains("déjà en cours")));
        assert_eq!(followed.state, GenerationJobState::Succeeded);
        assert_eq!(followed.report.as_ref(), Some(&report));
        // Ecrans d'abord, la principale ensuite ; le rapport la nomme en premier.
        let lists = report.lists.unwrap();
        assert!(lists.len() > 1 && lists[0].log_list_id == LogListDto::MAIN_ID);
        assert_eq!(lists[0].hours_generated, 4, "de 6 h a 9 h, fin incluse");
        let jobs = seen.lock().unwrap();
        assert_eq!(jobs.len(), 2 + 4 * lists.len());
        assert_eq!(jobs[0].step, GenerationStep::Preparing);
        assert!(
            jobs.windows(2)
                .all(|w| w[0].hours_done <= w[1].hours_done && w[0].list_index <= w[1].list_index)
        );
        let last = jobs.last().unwrap();
        assert_eq!((last.step, last.hours_done), (GenerationStep::Done, last.hours_total));
    });
}

#[test]
fn a_bad_hour_range_is_refused_before_anything_starts() {
    block_on(async {
        let demo = store();
        let request = GenerationRequestDto {
            hour_from: Some(9),
            hour_to: Some(3),
            ..period(24)
        };
        assert!(matches!(
            demo.run_generation(1, &request, None).await,
            Err(Error::InvalidArgument(_))
        ));
        assert!(demo.current_generation(1).await.unwrap().is_none());
    });
}

// ------------------------------------------------------------------ corrections du C#

#[test]
fn a_length_over_one_hour_keeps_its_hours() {
    block_on(async {
        let (y, m, d) = FUTURE;
        let at = DateTime::utc(y, m, d, 5, 0, 0);
        let hour = store().import_hour(1, at, &"a.mp3\n".repeat(20), 0).await.unwrap();
        assert!(hour.planned_ms > 3_600_000);
        let s = hour.planned_ms / 1000;
        let over = hour.conflicts.iter().find(|c| c.kind == ScheduleConflictKind::HourOverrun).unwrap();
        let expected = format!("planifié {}:{:02}:{:02} · cible 60:00 · ", s / 3600, s / 60 % 60, s % 60);
        assert!(over.detail.as_ref().unwrap().starts_with(&expected), "{over:?}");
    });
}

#[test]
fn regenerating_the_rest_of_a_loaded_hour_does_not_say_the_log_was_edited() {
    block_on(async {
        let store = store();
        let at = hour(3);
        store.mark_loaded(at);
        let preview = store.regenerate_loaded_hour(1, at, false, None).await.unwrap();
        assert!(!preview.applied && preview.refusal.is_none());
        let token = preview.preview_token.unwrap();
        let done = store.regenerate_loaded_hour(1, at, true, Some(&token)).await.unwrap();
        assert!(done.applied);
        assert!(!done.added.is_empty() && done.added.len() == done.replaced.len());
        let line = read(&store, at).await;
        assert_eq!((line.version, line.loaded_version), (2, Some(2)));
        assert!(!loaded_hour_reload::changed_since_load(&line), "la playlist suit deja le log");
        assert!(
            line.conflicts
                .iter()
                .any(|c| c.kind == ScheduleConflictKind::ManualEdit && c.message.contains("v2"))
        );
        assert_eq!(
            line.entries.iter().filter(|e| e.note.as_deref() == Some("régénéré")).count(),
            done.added.len()
        );
        // Le jeton de l'apercu ne vaut plus.
        let again = store.regenerate_loaded_hour(1, at, true, Some(&token)).await.unwrap();
        assert_eq!(again.refusal.as_deref(), Some(loaded_hour_regeneration::PREVIEW_CHANGED));
        assert_eq!(
            (store.calls().loaded_regenerations, store.calls().last_preview_token),
            (3, Some(token))
        );

        // Un log retouche depuis son chargement le reste.
        store.remove_entry(1, line.entries[0].id).await.unwrap();
        assert!(store.regenerate_loaded_hour(1, at, true, None).await.unwrap().applied);
        assert!(loaded_hour_reload::changed_since_load(&read(&store, at).await));
    });
}

#[test]
fn a_fixed_time_passed_to_a_line_that_also_leaves_goes_on_to_the_next_one() {
    block_on(async {
        let store = store();
        let at = hour(3);
        let lines = read(&store, at).await.entries;
        assert_eq!(lines[0].timing, 1);
        let answer = store.remove_entries(1, &[lines[1].id, lines[0].id]).await.unwrap();
        assert_eq!(
            answer.removed.iter().map(|r| r.entry_id).collect::<Vec<_>>(),
            [lines[1].id, lines[0].id],
            "dans l'ordre demande"
        );
        let left = &answer.hours[0].entries[0];
        assert_eq!(
            (left.id, left.timing, left.fixed_time_utc),
            (lines[2].id, 1, lines[0].fixed_time_utc)
        );
    });
}

// ------------------------------------------------------------------ retrait groupe, insertion

#[test]
fn a_lost_bulk_answer_is_unknown_whether_the_lines_left_or_not() {
    block_on(async {
        let store = store();
        let at = hour(3);
        let lines = read(&store, at).await.entries;
        for (after, left) in [(false, lines.len()), (true, lines.len() - 1)] {
            store.configure(|o| o.lose_next_bulk_answer = Some(after));
            assert!(matches!(
                store.remove_entries(1, &[lines[1].id]).await,
                Err(Error::LogRemovalUnknown)
            ));
            assert_eq!(read(&store, at).await.entries.len(), left);
        }
        let answer = store.remove_entries(1, &[lines[1].id]).await.unwrap();
        assert_eq!(answer.kept[0].reason.as_deref(), Some(log_bulk_removal::KEPT_UNKNOWN));
        assert_eq!(store.calls().bulk_removals, 3);
        assert_eq!(store.calls().last_bulk_removal, [lines[1].id]);
        // Heure du « serveur » : tout est deja passe.
        store.configure(|o| o.bulk_now = Some(Arc::new(|| DateTime::utc(2099, 1, 1, 0, 0, 0))));
        let answer = store.remove_entries(1, &[lines[0].id]).await.unwrap();
        assert_eq!(answer.kept[0].reason.as_deref(), Some(log_bulk_removal::KEPT_PAST));
    });
}

#[test]
fn an_inserted_item_is_the_one_chosen_in_the_library() {
    block_on(async {
        let store = store();
        store.configure(|o| o.media = Some(Arc::new(DemoMediaStore::default())));
        let at = hour(3);
        read(&store, at).await;
        let edited = store.insert_entry(1, at, -4, 1).await.unwrap();
        assert_eq!(
            (edited.entries[0].title.as_str(), edited.entries[0].media_item_id),
            ("Houdini", Some(1))
        );
        assert!(edited.is_manually_edited);
        assert_eq!(edited.edited_by.as_deref(), Some("démo"));
    });
}

#[test]
fn odd_numbers_are_answered_or_refused_never_a_panic() {
    block_on(async {
        let store = store();
        let at = hour(3);
        let id = read(&store, at).await.entries[1].id;
        store.move_entry(1, id, i32::MIN).await.unwrap();
        store.insert_entry(1, at, i32::MIN, i64::MIN).await.unwrap();
        store
            .move_screen_in_hour(1, at, 1, i32::MIN, None, ScreenMoveTiming::Ask)
            .await
            .unwrap();
        assert!(store.replace_entry(1, i64::MAX).await.is_err());
        assert!(store.export_hour(1, at, "m3u", 99).await.is_err());
        assert!(store.remove_entries(1, &[]).await.is_err());
        assert!(store.get_hours(1, at, at - TimeDelta::hours(1)).await.unwrap().is_empty());
        let far = store
            .get_voice_track_schedule(1, NaiveDate::from_ymd_opt(9999, 12, 31).unwrap(), 14)
            .await
            .unwrap();
        assert_eq!(far.days.len(), 14);
        // Un verrou dont le detenteur a panique reste utilisable.
        let broken = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.configure(|_| panic!("voulu"))));
        assert!(broken.is_err());
        assert_eq!(store.options().current_user, "démo");
    });
}

#[test]
fn a_screen_list_without_a_list_is_a_written_refusal() {
    block_on(async {
        let store = store();
        let cell = GridAssignmentDto {
            day_of_week: 1,
            hour: 0,
            clock_id: 5,
            log_list_id: 77,
            ..Default::default()
        };
        store.set_grid(1, &[cell]).await.unwrap();
        let request = GenerationRequestDto {
            log_list_id: 77,
            all_lists: Some(false),
            ..period(1)
        };
        let refused = store.generate_with(1, &request).await.unwrap_err();
        assert_eq!(refused.to_string(), "Liste n° 77 inconnue.");
    });
}

#[test]
fn the_stores_travel_between_threads_and_show_themselves() {
    fn shared<T: Send + Sync + std::fmt::Debug>(_: &T) {}
    shared(&store());
    shared(&DemoMediaStore::default());
    assert!(format!("{:?}", DemoLogStore::default()).contains("démo"));
}
