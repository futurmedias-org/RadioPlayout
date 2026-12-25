//! Micro a l'antenne sur le poste de demonstration : PAUSE en LIVE l'ouvre, REPRENDRE le referme, la touche Ctrl+Maj+M, le refus en AUTO.

use std::rc::Rc;

use radio_client_presentation::view_models::{PlayoutMode, transport_lock};

use super::{
    harness::DemoPost,
    support::{RecordingAir, can, press, run},
};

#[test]
fn pause_in_live_lights_the_red_mic_on_air_with_its_meter_and_resume_turns_it_off() {
    let post = DemoPost::new();
    post.tick(10);
    let main = post.main();

    // AUTO : bouton verrouille, la touche ecrit la phrase du verrou.
    main.mode.set(PlayoutMode::Auto);
    post.tick(2);
    assert!(!can(&main.toggle_mic_command), "refusé en AUTO, comme le transport");
    press(&post, "Ctrl+Shift+M");
    post.tick(2);
    assert_eq!(main.last_info.get(), transport_lock::hint());
    assert!(!main.is_mic_open.get());

    // LIVE puis PAUSE : la musique s'arrete, seul le micro est a l'antenne.
    main.mode.set(PlayoutMode::Live);
    post.tick(2);
    assert!(can(&main.toggle_mic_command));
    assert_eq!(main.mic_hint(), "micro simulé", "en demonstration, l'ecran le dit");
    run(&main.toggle_pause_command);
    post.tick(12);
    assert!(main.is_paused.get());
    assert!(main.is_mic_open.get(), "voyant rouge");
    assert_eq!(main.mic_label(), "MICRO OUVERT");
    assert!(main.mic_level_db.get() > -40.0, "le niveau du micro (simule) s'affiche");
    assert!(main.is_mic_simulated());

    // REPRENDRE : la musique repart, le micro ouvert par la pause se referme.
    run(&main.toggle_pause_command);
    post.tick(2);
    assert!(!main.is_paused.get());
    assert!(!main.is_mic_open.get());

    // Ctrl+Maj+M ouvre le micro a la main ; REPRENDRE ne le referme pas.
    press(&post, "Ctrl+Shift+M");
    post.tick(2);
    assert!(main.is_mic_open.get());
    run(&main.toggle_pause_command);
    run(&main.toggle_pause_command);
    post.tick(2);
    assert!(main.is_mic_open.get(), "ouvert a la main, il reste ouvert");
}

#[test]
fn linked_to_a_server_playing_the_air_the_mic_button_is_greyed_with_the_reason_written() {
    let post = DemoPost::new();
    let main = post.main();
    main.set_microphone(None);
    main.set_air(Some(Rc::new(RecordingAir::default())));
    main.mode.set(PlayoutMode::Live);
    post.tick(4);
    assert!(!can(&main.toggle_mic_command), "antenne générée par le serveur");
    assert_eq!(main.mic_hint(), "par la console");
    assert!(main.show_mic_server_hint());
    assert_eq!(
        main.mic_unavailable_text(),
        "Antenne sur le serveur : le micro passe par la console"
    );
}
