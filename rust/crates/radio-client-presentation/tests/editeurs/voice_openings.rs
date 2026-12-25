//! Ouvertures d'une voix depuis la playlist d'antenne : fin de `VoiceTrackViewModelTests.cs` et de `FreeVoiceTrackTests.cs`.

use std::{cell::RefCell, rc::Rc};

use radio_client_presentation::view_models::{ItemStatus, ItemType, PlaylistItemViewModel, PlayoutMode};
use radio_contracts::VoiceOverlayDto;

use crate::{
    antenne::{Bench, line},
    harness::{seconds, wait},
    support::{can, run},
};

/// Les lignes voisines d'une voix demandee.
type Pair = (Option<i64>, Option<i64>);

fn voice(duration_ms: i32, offset_ms: i32) -> VoiceOverlayDto {
    VoiceOverlayDto {
        media_item_id: Some(7),
        file_path: "/vt/v.wav".to_owned(),
        title: "VT".to_owned(),
        duration_ms,
        cue_in_ms: 0,
        cue_out_ms: duration_ms,
        offset_ms,
        ..VoiceOverlayDto::default()
    }
}

#[test]
fn the_three_openings_raise_the_request_with_the_right_pair_and_ctrl_t_falls_back_to_after_a() {
    let vm = Bench::demo(PlayoutMode::Assist).vm;
    let requests: Rc<RefCell<Vec<Pair>>> = Rc::default();
    let asked = requests.clone();
    let id = |line: &Option<Rc<PlaylistItemViewModel>>| line.as_ref().map(|line| line.id);
    vm.voice_track_requested
        .subscribe(move |(previous, next)| asked.borrow_mut().push((id(previous), id(next))))
        .forever();
    let last = || *requests.borrow().last().unwrap();
    let mut queued = vm.playlist.to_vec();
    queued.retain(|line| line.status.get() == ItemStatus::Queued);
    assert!(queued.len() > 2);
    let (a, b) = (queued[0].id, queued[1].id);

    vm.selected_item.set(Some(queued[0].clone()));
    assert!(run(&vm.open_voice_track_command));
    assert_eq!(last(), (Some(a), Some(b)), "Ctrl+T : entre A et le suivant en attente");
    run(&vm.open_voice_track_between_command);
    assert_eq!(last(), (Some(a), Some(b)));
    run(&vm.open_voice_track_before_command);
    assert_eq!(last(), (None, Some(a)));
    run(&vm.open_voice_track_after_command);
    assert_eq!(last(), (Some(a), None));
    assert_eq!(requests.borrow().len(), 4);

    let end = queued.pop().unwrap();
    vm.selected_item.set(Some(end.clone()));
    assert!(!can(&vm.open_voice_track_between_command), "dernier element : pas de suivant");
    run(&vm.open_voice_track_command);
    assert_eq!(last(), (Some(end.id), None), "Ctrl+T sans suivant ouvre « apres A »");

    vm.selected_item
        .set(Some(line(&vm, |line| line.status.get() == ItemStatus::Played)));
    assert!(!can(&vm.open_voice_track_command), "un element deja joue ne se voice-tracke pas");
    assert!(!can(&vm.open_voice_track_before_command));
}

#[test]
fn playlist_voice_over_opens_on_a_queued_audio_line_and_the_placed_voice_shows_under_it() {
    let vm = Bench::demo(PlayoutMode::Assist).vm;
    let requests: Rc<RefCell<Vec<i64>>> = Rc::default();
    let asked = requests.clone();
    vm.voice_over_requested
        .subscribe(move |line| asked.borrow_mut().push(line.id))
        .forever();
    let host = line(&vm, |line| line.status.get() == ItemStatus::Queued && line.type_ == ItemType::Music);
    vm.selected_item.set(Some(host.clone()));
    assert!(run(&vm.open_voice_over_command));
    assert_eq!(*requests.borrow(), [host.id]);

    vm.selected_item
        .set(Some(line(&vm, |line| line.status.get() == ItemStatus::Played)));
    assert!(!can(&vm.open_voice_over_command), "un element passe ne recoit plus de voix");

    let place = |overlay| {
        let (vm, id) = (vm.clone(), host.id);
        wait(async move { vm.apply_line_overlay(id, overlay, None).await })
    };
    assert_eq!(place(Some(voice(8000, 20_000))), None);
    assert!(host.has_overlay());
    assert_eq!(host.overlay_text(), "🎙 voix 0:08 à 0:20 · −12 dB");
    assert_eq!(vm.last_info.get(), format!("Voix posée pendant {}", host.item_quoted()));

    assert_eq!(place(None), None);
    assert!(!host.has_overlay());
    assert_eq!(vm.last_info.get(), format!("Voix retirée de {}", host.item_quoted()));
}

#[test]
fn live_binder_carries_the_voice_of_a_playlist_line() {
    let line = |type_, title: &str| PlaylistItemViewModel::new(1, type_, "Dua Lipa", title, seconds(180), seconds(0), seconds(0), "");
    let host = line(ItemType::Music, "Houdini");
    host.air_length.set(seconds(100));
    host.overlay.set(Some(voice(12_000, 95_000)));
    let detail = host.overlay_detail();
    assert!(detail.contains("la voix dépasse la fin de l'élément de 7 s"), "{detail}");
    assert!(detail.contains("qui n'est pas baissé"), "{detail}");
    assert!(host.can_host_voice());
    assert!(!line(ItemType::Voicetrack, "VT").can_host_voice());
}
