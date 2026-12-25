//! La liaison serveur -> fenetre, sans reseau : des etats fabriques, appliques directement.

use std::{cell::Cell, rc::Rc};

use radio_audio::TimeSpan;
use radio_client_presentation::{
    local_time::{machine_zone, plus, to_local, zone_to_utc},
    messaging::AlertKind,
    services::sync_lines,
    view_models::{ItemStatus, ItemType, PlaylistItemViewModel, PlayoutMode},
};
use radio_contracts::{AirLockDto, CuePointsDto, DateTime, ItemKind, LockHolderKind, PlaylistEntryDto, StationStateDto, UserRole};
use radio_ui::model::{ListChange, ObservableList};

use super::{
    harness::{ms, seconds},
    support::{Linked, can, server_state},
};

fn entry(id: i64, title: &str) -> PlaylistEntryDto {
    PlaylistEntryDto {
        id,
        media_item_id: Some(100 + id),
        kind: ItemKind::Music,
        title: title.to_owned(),
        artist: format!("Artiste {id}"),
        file_path: format!("/media/{id}.mp3"),
        duration_ms: 180_000,
        cues: CuePointsDto {
            cue_out_ms: Some(180_000),
            segue_ms: Some(177_000),
            ..CuePointsDto::default()
        },
        ..PlaylistEntryDto::default()
    }
}

fn playing(id: i64, title: &str) -> PlaylistEntryDto {
    PlaylistEntryDto {
        status: 2,
        ..entry(id, title)
    }
}

fn state(playlist: Vec<PlaylistEntryDto>, current: Option<i64>) -> StationStateDto {
    StationStateDto {
        playlist,
        current_entry_id: current,
        current_remaining_ms: 60_000,
        current_position_ms: 120_000,
        offset_ms: 4000,
        ..server_state()
    }
}

fn ids(linked: &Linked) -> Vec<i64> {
    linked.bench.vm.playlist.with(|lines| lines.iter().map(|p| p.id).collect())
}

fn intro(mut entry: PlaylistEntryDto, end_ms: i32) -> PlaylistEntryDto {
    entry.cues.intro_end_ms = Some(end_ms);
    entry
}

#[test]
fn state_is_projected_on_playlist_decks_and_counters() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    let ago = |minutes: i64| Some(DateTime::utc_now().add_ms(-minutes * 60_000));
    let list = vec![
        PlaylistEntryDto {
            status: 3,
            started_at_utc: ago(4),
            ..entry(1, "Déjà passé")
        },
        PlaylistEntryDto {
            started_at_utc: ago(2),
            ..intro(playing(2, "À l'antenne"), 12_000)
        },
        intro(entry(3, "Suivant"), 8000),
        PlaylistEntryDto {
            kind: ItemKind::Jingle,
            ..entry(4, "Après")
        },
    ];
    linked.apply(StationStateDto {
        mode: 1,
        ..state(list, Some(2))
    });

    assert_eq!(vm.station_name.get(), "MA RADIO");
    assert_eq!(vm.mode.get(), PlayoutMode::Assist);
    assert_eq!(ids(&linked), [1, 2, 3, 4]);
    let lines = vm.playlist.to_vec();
    assert_eq!(lines[0].status.get(), ItemStatus::Played);
    assert!(lines[0].time_is_real(), "un element joue affiche son heure reelle");
    assert_eq!(lines[1].status.get(), ItemStatus::Playing);
    assert_eq!(lines[1].intro, seconds(12));
    assert_eq!(lines[1].media_item_id, Some(102));
    assert_eq!(lines[3].type_, ItemType::Jingle);
    assert_eq!(vm.current.get().as_ref(), Some(&lines[1]));
    assert_eq!(vm.next.get().as_ref(), Some(&lines[2]));
    assert_eq!(vm.remaining.get(), seconds(60));
    assert_eq!(vm.offset.get(), seconds(4));
    let on_air: Vec<_> = vm.decks.iter().filter(|d| d.is_on_air()).collect();
    assert_eq!(on_air.len(), 1);
    assert_eq!(on_air[0].item.get(), vm.current.get());
    assert_eq!(on_air[0].position.get(), seconds(120));
    let ready: Vec<_> = vm.decks.iter().filter(|d| d.is_ready()).collect();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0].item.get(), vm.next.get());
    assert!(vm.has_control.get(), "un animateur telecommande le serveur");
    assert!(vm.control_label().contains("télécommande"));
}

#[test]
fn rows_are_reconciled_by_id_and_selection_survives_a_reorder() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    linked.apply(state(vec![playing(1, "A"), entry(2, "B"), entry(3, "C"), entry(4, "D")], Some(1)));
    let row = vm.playlist.get(2);
    vm.selected_item.set(row.clone());

    // Le serveur a fait passer C en suivant, retire D et ajoute E.
    linked.apply(state(vec![playing(1, "A"), entry(3, "C"), entry(2, "B"), entry(5, "E")], Some(1)));

    assert_eq!(ids(&linked), [1, 3, 2, 5]);
    assert_eq!(vm.playlist.get(1), row, "la ligne existante est reutilisee, pas recreee");
    assert_eq!(vm.selected_item.get(), row);
    assert_eq!(vm.next.get(), row);
}

#[test]
fn observer_is_read_only_and_another_studio_holding_air_locks_the_remote() {
    let observer = Linked::new(UserRole::Observer);
    observer.apply(state(vec![playing(1, "A")], Some(1)));
    let vm = &observer.bench.vm;
    assert!(!vm.has_control.get());
    let label = vm.control_label();
    assert!(label.contains("lecture seule") && !label.contains("observateur"), "{label}");
    assert!(!can(&vm.play_next_command));

    let host = Linked::new(UserRole::Host);
    let vm = &host.bench.vm;
    let held_until = |ms: i64| StationStateDto {
        lock: AirLockDto {
            station_id: 1,
            holder_kind: LockHolderKind::Client,
            holder_id: Some("studio-b".to_owned()),
            holder_name: Some("Studio B".to_owned()),
            lease_until_utc: Some(DateTime::utc_now().add_ms(ms)),
            forced: false,
        },
        ..state(vec![playing(1, "A")], Some(1))
    };
    host.apply(held_until(600_000));
    assert!(!vm.has_control.get());
    assert!(vm.control_label().contains("Studio B"));

    // Bail expire : la telecommande redevient possible.
    host.apply(held_until(-1_000));
    assert!(vm.has_control.get());
}

#[test]
fn linked_window_smooths_counters_between_states_but_never_simulates_segues() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    linked.apply(StationStateDto {
        current_remaining_ms: 2000,
        current_position_ms: 178_000,
        ..state(vec![playing(1, "A"), entry(2, "B")], Some(1))
    });
    linked.bench.clock.advance(seconds(5));
    assert_eq!(vm.remaining.get(), TimeSpan::ZERO);
    assert!(vm.current.get().is_some(), "seul le serveur decide de la fin d'un element");
    assert_eq!(vm.decks.iter().find(|d| d.is_on_air()).unwrap().item.get().unwrap().id, 1);
    assert_eq!(
        vm.playlist.get(1).unwrap().status.get(),
        ItemStatus::Queued,
        "aucun enchainement simule cote client"
    );
}

#[test]
fn nothing_on_air_clears_current_and_decks() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    linked.apply(state(vec![playing(1, "A"), entry(2, "B")], Some(1)));
    let played = PlaylistEntryDto {
        status: 3,
        ..entry(1, "A")
    };
    linked.apply(StationStateDto {
        current_remaining_ms: 0,
        current_position_ms: 0,
        ..state(vec![played, entry(2, "B")], None)
    });
    assert_eq!(vm.current.get(), None);
    assert!(!vm.has_current());
    assert!(vm.decks.iter().all(|d| !d.is_on_air()));
    assert_eq!(vm.next.get().unwrap().id, 2);
    assert_eq!(vm.decks.iter().find(|d| d.is_ready()).unwrap().item.get().unwrap().id, 2);
}

#[test]
fn alerts_are_labelled_and_toggled_once() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    vm.set_alert(AlertKind::Silence, "SILENCE", true);
    vm.set_alert(AlertKind::Silence, "SILENCE", true);
    assert_eq!(vm.active_alerts.to_vec(), ["SILENCE"]);
    assert!(vm.has_alerts());
    vm.set_alert(AlertKind::Silence, "SILENCE", false);
    assert!(vm.active_alerts.is_empty());
}

#[test]
fn sync_moves_existing_rows_instead_of_recreating_them() {
    let line = |id, title| PlaylistItemViewModel::new(id, ItemType::Music, "", title, seconds(1), TimeSpan::ZERO, TimeSpan::ZERO, "");
    let (a, b, c) = (line(1, "a"), line(2, "b"), line(3, "c"));
    let target = ObservableList::new();
    target.extend([a.clone(), b, c.clone()]);
    let resets: Rc<Cell<u32>> = Rc::default();
    let seen = resets.clone();
    let _changes = target.subscribe(move |change| {
        if matches!(change, ListChange::Reset) {
            seen.set(seen.get() + 1);
        }
    });
    sync_lines(&target, &[c.clone(), a.clone()]);
    assert_eq!(target.to_vec(), [c, a]);
    assert_eq!(resets.get(), 0);
}

#[test]
fn projection_counts_each_line_to_its_segue_and_waits_for_soft_markers_like_the_engine() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    let line = |id: i64, duration_ms: i32, segue_ms: Option<i32>| PlaylistEntryDto {
        title: format!("Ligne {id}"),
        duration_ms,
        cues: CuePointsDto {
            cue_out_ms: Some(duration_ms),
            segue_ms,
            ..CuePointsDto::default()
        },
        fade_out_ms: 3000,
        ..entry(id, "")
    };
    let known = || {
        vec![
            PlaylistEntryDto {
                status: 2,
                ..line(1, 200_000, Some(190_000))
            },
            line(2, 200_000, Some(188_000)), // le suivant part 12 s avant la fin
            line(3, 180_000, None),          // sans segue : le suivant part a la fin, pas 3 s avant
        ]
    };
    linked.apply(state(known(), Some(1)));
    let lines = vm.playlist.to_vec();
    let start = lines[1].scheduled_at.get().unwrap();
    assert_eq!(lines[2].scheduled_at.get(), Some(plus(start, ms(188_000))));
    assert_eq!(lines[1].air_length.get(), ms(188_000));
    assert_eq!(lines[2].air_length.get(), ms(180_000));

    let soft = zone_to_utc(start, machine_zone()).add_ms(188_000 + 180_000 + 30_000);
    let timed = |id, timing, at| PlaylistEntryDto {
        timing,
        fixed_time_utc: Some(at),
        ..line(id, 8_000, None)
    };
    let mut list = known();
    list.extend([timed(4, 2, soft), timed(5, 1, soft.add_ms(8_000 + 20_000))]);
    linked.apply(state(list, Some(1)));
    assert_eq!(
        vm.playlist.get(3).unwrap().scheduled_at.get(),
        Some(to_local(soft)),
        "un repere souple attend son heure"
    );
    let balance = vm.hour_balance.get().unwrap();
    assert_eq!(
        balance,
        seconds(-20),
        "trou de 20 s avant l'heure fixe, au temps d'antenne du moteur"
    );
}

/// Le client C# laisse la liste ou elle est.
#[test]
fn after_a_resume_the_title_on_air_is_shown_once() {
    let linked = Linked::new(UserRole::Host);
    let vm = &linked.bench.vm;
    let shown = || vm.line_to_show.get().map(|line| line.id);
    linked.apply(state(vec![entry(1, "A"), entry(2, "B")], None));
    assert_eq!(shown(), None, "rien a l'antenne : la demande attend");
    linked.apply(state(vec![playing(1, "A"), entry(2, "B")], Some(1)));
    assert_eq!(shown(), Some(1));
    vm.line_to_show.set(None);
    linked.apply(state(vec![playing(2, "B"), entry(3, "C")], Some(2)));
    assert_eq!(shown(), None, "un enchainement ne deplace pas la liste de l'operateur");
}
