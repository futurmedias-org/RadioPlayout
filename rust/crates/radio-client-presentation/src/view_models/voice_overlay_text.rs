//! Textes d'une voix posee pendant un element et de la baisse sous un voice track, les memes dans la Programmation et dans la playlist.

use radio_contracts::{VoiceDuckDto, VoiceOverlayDto, text};

use crate::{
    numbers,
    view_models::time_text::{self, MINUS},
};

/// Badge sous la ligne : duree de la voix, ou elle commence dans l'element, baisse.
pub fn badge(o: &VoiceOverlayDto) -> String {
    format!("🎙 {}", short(o))
}

/// Le badge sans pictogramme : « voix 0:12 à 1:30 · −12 dB ».
pub fn short(o: &VoiceOverlayDto) -> String {
    format!(
        "voix {} à {} · {}",
        time_text::duration_ms(o.voice_ms().into()),
        time_text::duration_ms(o.offset_ms.into()),
        duck(o.duck_db)
    )
}

/// « −12 dB » ; « sans baisse » a 0 dB.
pub fn duck(db: f64) -> String {
    if db > -0.05 {
        "sans baisse".to_owned()
    } else {
        format!("{MINUS}{} dB", text::fixed(db.abs(), 0))
    }
}

/// Infobulle : ou la voix commence et finit, la baisse et ses temps, le gain, et le debordement sur le suivant.
pub fn detail(o: &VoiceOverlayDto, host_air_ms: i32) -> String {
    let gain = if o.gain_db.abs() < 0.05 {
        "0 dB".to_owned()
    } else {
        let sign = if o.gain_db > 0.0 { "+" } else { MINUS };
        format!("{sign}{} dB", numbers::french(o.gain_db.abs(), 1))
    };
    let end = i64::from(o.offset_ms) + i64::from(o.voice_ms());
    let mut text = format!(
        "{} : de {} à {} dans l'élément · élément baissé de {} (descente {}, remontée {}) · gain de la voix {gain}",
        o.title,
        time_text::precise_ms(o.offset_ms.into(), 1),
        time_text::precise_ms(end, 1),
        duck(o.duck_db),
        time_text::seconds_ms(o.duck_down_ms.into(), 1),
        time_text::seconds_ms(o.duck_up_ms.into(), 1),
    );
    let overflow = end - i64::from(host_air_ms);
    if host_air_ms > 0 && overflow > 0 {
        text += &format!(
            " · la voix dépasse la fin de l'élément de {} : elle continue seule sur le suivant, qui n'est pas baissé",
            time_text::seconds_ms(overflow, 1)
        );
    }
    text
}

/// Puce d'une ligne voice track : « dessous −12 dB ».
pub fn duck_chip(d: &VoiceDuckDto) -> String {
    format!("dessous {}", duck(d.duck_db))
}

pub fn duck_chip_detail(d: &VoiceDuckDto) -> String {
    format!(
        "Ce qui joue sous la voix baisse de {} : la fin du précédent descend en {} avant la voix, le suivant lancé dessous remonte en {} après elle.",
        duck(d.duck_db),
        time_text::seconds_ms(d.down_ms.into(), 1),
        time_text::seconds_ms(d.up_ms.into(), 1)
    )
}
