//! Verrou de transport en AUTO (complement ADR-0008 du 2026-10) : la regle partagee par le serveur et le studio local refuse les gestes de transport publics en AUTO seulement ; le
//! moteur, lui, n'a pas de verrou : la securite d'antenne (reprise de secours), les heures fixes, le bouche-trou et les listes d'actions qui l'appellent directement continuent de tenir
//! l'antenne en AUTO.

use radio_audio::TimeSpan;
use radio_automation::PlayoutMode::{Assist, Auto, Live};
use radio_automation::auto_transport_lock::{REFUSAL, blocks, is_transport};

use crate::common::{Studio, ms, options, wait_until};

#[test]
fn transport_commands_are_refused_in_auto_only() {
    let transport = [
        "PlayNext",
        "Fade",
        "Stop",
        "StopEntry",
        "FadeEntry",
        "Pause",
        "Unpause",
        "Resume",
        "PlayNow",
    ];
    for kind in transport.map(Some) {
        assert!(is_transport(kind));
        assert!(blocks(Auto, kind), "{kind:?} interromprait l'automation");
        assert!(!blocks(Assist, kind), "{kind:?} permis en ASSIST");
        assert!(!blocks(Live, kind), "{kind:?} permis en LIVE");
    }
}

#[test]
fn modes_and_playlist_editing_stay_allowed_in_auto() {
    let allowed = [
        "SetMode",
        "MakeNext",
        "Remove",
        "Move",
        "Insert",
        "Recycle",
        "SetCues",
        "SkipNext",
        "ClearPlayed",
        "ClearPending",
        "LoadNextHour",
        "playnext",
    ];
    for kind in allowed.map(Some).into_iter().chain([None]) {
        assert!(
            !blocks(Auto, kind),
            "{kind:?} n'interrompt pas l'antenne (ou n'est pas une commande connue)"
        );
    }
}

#[test]
fn the_refusal_tells_what_to_do() {
    assert_eq!(REFUSAL, "Refusé en AUTO (sécurité) : passez en ASSIST ou LIVE");
}

/// Les chemins internes (reprise de secours, listes d'actions, reprise du serveur) appellent le moteur, jamais l'API : en AUTO, le moteur obeit.
#[test]
fn the_engine_has_no_lock_so_the_internal_automation_still_drives_the_air_in_auto() {
    let studio = Studio::new();
    let a = studio.add(3.0).id();
    let b = studio.add(3.0).id();
    let engine = studio.engine(Auto, options(3));
    assert!(
        blocks(engine.mode(), Some("PlayNext")),
        "le meme geste venu d'un poste serait refuse"
    );
    engine.start().unwrap();
    engine.resume_at_current_time(Some(TimeSpan::ZERO), false); // reprise de secours / reprise du serveur
    wait_until(
        || engine.current_id() == Some(a),
        3.0,
        "la reprise met le premier element a l'antenne",
    );
    engine.play_next(); // escalade de la securite d'antenne en cas de silence
    wait_until(|| engine.current_id() == Some(b), 3.0, "PlayNext interne : le suivant part en AUTO");
    engine.fade_current(Some(ms(100))); // action programmee « Fade »
    wait_until(|| studio.all_done(), 3.0, "le fondu interne termine l'element");
}
