//! Regles et phrases du retrait groupe de lignes du log (contrat 1.32), communes au serveur, au poste et a sa demonstration : chaque
//! ligne jugee seule, dans un ordre fixe (heure chargee, ecran pub, passee, voix enregistree) ; une confirmation qui dit combien, lesquelles, dans
//! quelles heures, et ce qui ne partira pas.

use radio_contracts::log_bulk_removal::*;
use radio_contracts::*;

use crate::utc;

fn now() -> DateTime {
    utc(2026, 11, 17, 13, 30, 0)
}

fn line(kind: ItemKind) -> LogEntryDto {
    LogEntryDto {
        id: 1,
        hour_start_utc: now().add_ms(3_600_000),
        media_item_id: Some(5),
        kind,
        title: "Titre".into(),
        artist: "Artiste".into(),
        file_path: "/m/1.flac".into(),
        duration_ms: 200_000,
        cues: CuePointsDto {
            cue_out_ms: Some(200_000),
            ..Default::default()
        },
        scheduled_at_utc: now().add_ms(3_600_000),
        air_length_ms: 200_000,
        ..Default::default()
    }
}

#[test]
fn each_line_is_judged_alone_in_a_fixed_order() {
    let (music, voice) = (line(ItemKind::Music), line(ItemKind::Voicetrack));
    let judge = |line: &LogEntryDto| line_refusal(line, 0, now());
    let past = now().add_ms(-5 * 60_000);
    assert_eq!(FIRST_CONTRACT_MINOR, 32);
    const { assert!(contract_version::MINOR >= FIRST_CONTRACT_MINOR) };
    assert_eq!(judge(&music), None, "titre à venir d'une heure planifiée");
    assert_eq!(line_refusal(&music, 1, now()), Some(KEPT_LOADED));
    let screen = LogEntryDto {
        screen_list_id: Some(3),
        screen_name: Some("Écran".into()),
        ..music.clone()
    };
    assert_eq!(judge(&screen), Some(KEPT_SCREEN));
    let at = |line: &LogEntryDto, scheduled_at_utc| LogEntryDto {
        scheduled_at_utc,
        ..line.clone()
    };
    assert_eq!(
        judge(&at(&music, now())),
        Some(KEPT_PAST),
        "commencée à l'instant : elle ne part plus"
    );
    assert_eq!(judge(&at(&music, now().add_ms(1000))), None);
    assert_eq!(judge(&voice), Some(KEPT_VOICE));
    let filled = LogEntryDto {
        voice_slot_ms: Some(20_000),
        ..voice.clone()
    };
    assert_eq!(judge(&filled), Some(KEPT_VOICE), "emplacement rempli : la voix est enregistrée");
    assert_eq!(
        judge(&LogEntryDto {
            media_item_id: None,
            ..filled
        }),
        None,
        "emplacement encore vide : rien d'enregistré"
    );
    let overlay = VoiceOverlayDto {
        media_item_id: Some(9),
        file_path: "/vt/v.wav".into(),
        ..Default::default()
    };
    assert_eq!(
        judge(&LogEntryDto {
            overlay: Some(overlay),
            ..music
        }),
        Some(KEPT_VOICE),
        "voix posée pendant la ligne"
    );
    // L'ordre : la raison la plus forte est dite.
    let everything = LogEntryDto {
        screen_list_id: Some(2),
        ..at(&voice, past)
    };
    assert_eq!(line_refusal(&everything, 1, now()), Some(KEPT_LOADED));
    assert_eq!(judge(&at(&voice, past)), Some(KEPT_PAST));
}

fn removed(hour: &str, lines: &[&str]) -> RemovedHour {
    RemovedHour {
        hour: hour.into(),
        lines: lines.iter().map(|l| l.to_string()).collect(),
    }
}

fn kept(hour: &str, line: &str, reason: &str) -> KeptLine {
    KeptLine {
        hour: hour.into(),
        line: line.into(),
        reason: reason.into(),
    }
}

#[test]
fn the_confirmation_says_how_many_which_and_in_which_hours() {
    assert_eq!(question(1, &["14:00"]), "Retirer 1 ligne de l'heure 14:00 ?");
    let short = detail(&[removed("14:00", &["A", "B"])], &[]);
    assert!(
        short.starts_with("Elles quittent le log. Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe")
    );
    assert!(!short.contains("une seule fois"));
    assert_eq!(question(5, &["14:00"]), "Retirer 5 lignes de l'heure 14:00 ?");
    assert_eq!(
        question(7, &["14:00", "15:00", "16:00"]),
        "Retirer 7 lignes des heures 14:00, 15:00 et 16:00 ?"
    );

    assert_eq!(
        detail(
            &[
                removed("14:00", &["A — 1", "B — 2", "C — 3", "D — 4", "E — 5", "F — 6"]),
                removed("15:00", &["G — 7"])
            ],
            &[kept("14:00", "H — 8", KEPT_PAST), kept("15:00", "Voix", KEPT_VOICE)]
        ),
        "Elles quittent le log, une écriture par heure. Dans l'heure, les lignes qui suivent partent plus tôt, jusqu'à la prochaine heure fixe ; une heure fixe portée par une ligne retirée passe à la ligne suivante. \
         14:00 : « A — 1 », « B — 2 », « C — 3 », « D — 4 » et 2 autres ; 15:00 : « G — 7 ». \
         2 lignes ne seront pas retirées. Déjà passée : « H — 8 » (14:00). Voix enregistrée (elle se retire seule) : « Voix » (15:00)."
    );
    assert_eq!(
        kept_sentence(&[kept("", "X", KEPT_UNKNOWN)], true),
        "1 ligne n'a pas été retirée. Introuvable (déjà retirée, ou heure régénérée) : « X »."
    );
    let six: Vec<KeptLine> = (1..=6).map(|i| kept("14:00", &format!("L{i}"), KEPT_PAST)).collect();
    assert_eq!(
        kept_sentence(&six, false),
        "6 lignes ne seront pas retirées. Déjà passée : « L1 » (14:00), « L2 » (14:00), « L3 » (14:00), « L4 » (14:00) et 2 autres."
    );
}
