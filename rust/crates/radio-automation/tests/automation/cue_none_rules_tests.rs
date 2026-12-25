//! `CueNoneRulesTests` : le reste de la classe est porte dans `radio-contracts`.

use radio_automation::air_time;
use radio_automation::mix_transition::MixTransition;
use radio_contracts::{CuePointsDto, ItemKind, ManualCuesDto, cue_rules};

#[test]
fn without_segue_the_engine_plays_to_the_cue_out_with_no_overlap() {
    let auto = CuePointsDto {
        cue_in_ms: 1000,
        cue_out_ms: Some(180_000),
        intro_end_ms: Some(8000),
        outro_start_ms: Some(170_000),
        segue_ms: Some(175_000),
        fade_in_ms: Some(200),
        gain_db: -2.0,
        ..Default::default()
    };
    let no_segue = ManualCuesDto {
        no_segue: Some(true),
        ..ManualCuesDto::empty()
    };
    let none = cue_rules::effective(&auto, &no_segue, 181_000);
    let line = |cues: &CuePointsDto| air_time::line_ms(ItemKind::Music, None, cues, 181_000);
    assert_eq!(line(&none), 180_000 - 1000, "sans enchainement, le suivant part a la fin");
    assert_eq!(line(&cue_rules::effective(&auto, &ManualCuesDto::empty(), 181_000)), 175_000 - 1000);
    let mix = MixTransition::from_cues(&none, 181_000, 3000, &auto, 181_000);
    assert_eq!(
        mix.prev_segue_ms, 180_000,
        "l'editeur de mix part du meme point que le moteur : la fin"
    );
    assert_eq!(mix.overlap_ms(), 0);
}
