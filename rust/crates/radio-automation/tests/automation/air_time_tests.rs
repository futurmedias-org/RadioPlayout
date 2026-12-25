//! Duree d'antenne effective (complement ADR-0011 du 2026-09-29) : la regle unique du depart du suivant.

use radio_audio::TimeSpan;
use radio_automation::air_time::{effective, line_ms, next_start_at, next_start_at_ms, next_start_ms};
use radio_automation::mix_transition::MixTransition;
use radio_automation::*;
use radio_contracts::{CuePointsDto, DateTime, ItemKind};

use crate::common::{at, cues, secs};

fn h() -> DateTime {
    DateTime::utc(2026, 9, 28, 6, 0, 0)
}

#[test]
fn next_starts_at_the_segue_otherwise_at_the_cue_out_otherwise_at_the_end_of_the_file_never_at_a_default_mix_point() {
    assert_eq!(next_start_ms(&cues(500, 200_000, 195_000), 210_000), 195_000);
    assert_eq!(
        next_start_ms(&cues(500, 200_000, None), 210_000),
        200_000,
        "sans segue, le suivant part au cue-out : aucun chevauchement par defaut"
    );
    assert_eq!(
        next_start_ms(&cues(500, None, None), 210_000),
        210_000,
        "sans marqueur, a la fin du fichier"
    );
    assert_eq!(
        next_start_ms(&cues(1_000, 200_000, 250_000), 210_000),
        200_000,
        "un segue apres le cue-out est ramene au cue-out"
    );
    assert_eq!(
        next_start_ms(&cues(1_000, 200_000, 400), 210_000),
        1_000,
        "un segue avant le cue-in est ramene au cue-in"
    );

    let faded = CuePointsDto {
        fade_out_ms: Some(6_000),
        ..cues(500, 200_000, 195_000)
    };
    assert_eq!(
        line_ms(ItemKind::Music, Some("/m/a.flac"), &faded, 210_000),
        194_500,
        "le fondu de sortie commence au segue et ne decale rien"
    );
    assert_eq!(
        line_ms(ItemKind::Jingle, Some("/j/sur-intro.wav"), &cues(0, 7_700, 300), 7_700),
        300,
        "jingle « sur intro » : le titre suivant part sous lui"
    );
}

#[test]
fn command_line_takes_no_air_time() {
    let five = cues(0, 5_000, None);
    assert_eq!(line_ms(ItemKind::Command, Some("command:PlayNext"), &five, 5_000), 0);
    assert_eq!(line_ms(ItemKind::Music, Some("command:InsertList list=PUB15"), &five, 5_000), 0);
    assert_eq!(PlaylistEntry::command_entry("PlayNext", None).air_length(), TimeSpan::ZERO);
}

#[test]
fn next_line_timing_decides_where_it_starts_after_a_line() {
    let next = |timing, at| next_start_at_ms(100_000, 180_000, timing, at);
    assert_eq!(next(EntryTiming::Normal, None), 280_000);
    assert_eq!(next(EntryTiming::Hard, Some(270_000)), 270_000, "heure fixe : la ligne est coupee");
    assert_eq!(next(EntryTiming::Hard, Some(300_000)), 300_000, "heure fixe : trou avant elle");
    assert_eq!(
        next(EntryTiming::Soft, Some(270_000)),
        280_000,
        "heure souple passee : au segue de la ligne"
    );
    assert_eq!(
        next(EntryTiming::Soft, Some(300_000)),
        300_000,
        "heure souple : jamais avant son heure"
    );
    assert_eq!(next(EntryTiming::Hard, None), 280_000, "sans heure, une ligne s'enchaine");

    let soft = |after| next_start_at(h(), secs(60.0), EntryTiming::Soft, Some(h().plus(secs(after))));
    assert_eq!(soft(65.0), h().plus(secs(65.0)));
    assert_eq!(soft(30.0), h().plus(secs(60.0)));
}

#[test]
fn effective_air_time_of_a_line_is_the_start_of_the_next_minus_its_own_start() {
    let line = |title: &str, duration_ms, cues| PlaylistEntry {
        title: title.to_owned(),
        duration_ms,
        cues,
        ..Default::default()
    };
    let four = h().plus(secs(240.0));
    let song = line("Titre", 200_000, cues(0, 200_000, 194_000));
    let normal = line("Suite", 180_000, cues(0, 180_000, None));
    let anchored = CuePointsDto {
        anchor_ms: Some(3_000),
        ..cues(0, 8_000, None)
    };
    let top = at(line("Top", 8_000, anchored), EntryTiming::Hard, four);
    let soft = at(line("Souple", 8_000, cues(0, 8_000, None)), EntryTiming::Soft, four);

    assert_eq!(effective(&song, h(), None), secs(194.0));
    assert_eq!(effective(&song, h(), Some(&normal)), secs(194.0));
    assert_eq!(
        effective(&song, h(), Some(&top)),
        secs(240.0 - 3.0),
        "le top part a son heure, ancre comprise : la ligne est coupee"
    );
    assert_eq!(effective(&song, h(), Some(&soft)), secs(240.0), "le repere souple attend son heure");
    assert_eq!(song.air_length(), secs(194.0), "PlaylistEntry mesure comme air_time");
}

#[test]
fn mix_editor_transition_starts_the_next_where_the_engine_will() {
    let prev = CuePointsDto {
        fade_out_ms: Some(3_000),
        ..cues(0, 200_000, None)
    };
    let mix = MixTransition::from_cues(&prev, 210_000, 3_000, &cues(0, 180_000, None), 180_000);
    assert_eq!(mix.prev_segue_ms, next_start_ms(&prev, 210_000));
}
