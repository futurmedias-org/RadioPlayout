//! Vumetre stereo (`LevelMeter.cs`) : crete, moyenne et maintien de crete.

use std::time::Duration;

use super::draw::{Instrument, draw_text, faded, fill};
use crate::{
    model::Dispatcher,
    render::Painter,
    tree::{ElementId, Tree},
    value::{Rect, Value},
};

/// Bas de l'echelle, en dBFS.
const FLOOR_DB: f64 = -60.0;

/// Une crete reste marquee ce temps, puis retombe a cette vitesse.
const HOLD_TIME: Duration = Duration::from_millis(1500);
const FALL_DB_PER_SECOND: f64 = 20.0;

/// Crete maintenue d'une voie.
#[derive(Debug, Clone, Copy)]
pub struct Hold {
    peak: f64,
    at: Duration,
    /// Niveau montre au dernier dessin.
    shown: f64,
}

impl Default for Hold {
    fn default() -> Self {
        Self {
            peak: FLOOR_DB,
            at: Duration::ZERO,
            shown: FLOOR_DB,
        }
    }
}

impl Hold {
    /// Une nouvelle crete arrive : la marque la suit si elle monte, et ne descend jamais sous elle.
    fn update(&mut self, peak: f64, now: Duration) {
        let falling = now.saturating_sub(self.at).saturating_sub(HOLD_TIME).as_secs_f64();
        let current = self.peak - falling * FALL_DB_PER_SECOND;
        if peak >= current {
            (self.peak, self.at) = (peak, now);
        }
        self.shown = peak.max(current);
    }
}

/// Niveaux maintenus des deux voies. Le temps n'avance que pour un vrai dessin : chercher ce que la souris touche ne change rien.
fn held(tree: &Tree, painter: &Painter, id: ElementId, peaks: [f64; 2]) -> [f64; 2] {
    let mut holds = tree.behaviours.instruments.holds.borrow_mut();
    let holds = holds.entry(id).or_default();
    if painter.is_measuring() {
        let now = Dispatcher::now();
        for (hold, peak) in holds.iter_mut().zip(peaks) {
            hold.update(peak, now);
        }
    }
    holds.map(|hold| hold.shown)
}

/// Deviation d'un niveau en dBFS, de 0 a 1 (IEC 60268-18, par segments).
fn deflection(db: f64) -> f64 {
    if !db.is_finite() || db <= -60.0 {
        return 0.0;
    }
    let percent = match db {
        db if db < -50.0 => (db + 60.0) * 0.75,
        db if db < -40.0 => (db + 50.0) * 0.75 + 7.5,
        db if db < -30.0 => (db + 40.0) * 1.5 + 15.0,
        db if db < -20.0 => (db + 30.0) * 2.0 + 30.0,
        db if db < 0.0 => (db + 20.0) * 2.5 + 50.0,
        _ => 100.0,
    };
    (percent / 100.0).clamp(0.0, 1.0)
}

/// Zones ambre et rouge du vumetre, en dBFS.
const WARNING_DB: f64 = -9.0;
const HOT_DB: f64 = -3.0;

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const GAP: f64 = 2.0;
    let own = Instrument { tree, id };
    let vertical = matches!(own.value("Orientation"), Value::Enum(1));
    let shows_scale = own.is("ShowScale");
    let room = match (shows_scale, vertical) {
        (true, true) => 22.0,
        (true, false) => 14.0,
        _ => 0.0,
    };
    let (length, across) = if vertical {
        (bounds.height, bounds.width)
    } else {
        (bounds.width, bounds.height)
    };
    let thickness = (across - room - GAP) / 2.0;
    if thickness <= 0.0 || length <= 0.0 {
        return;
    }
    let holds = held(tree, painter, id, [own.number("PeakLeftDb"), own.number("PeakRightDb")]);
    let [track, low, middle, high, hold] = ["Track", "Low", "Mid", "High", "Hold"].map(|zone| own.brush(&format!("Brush.Meter.{zone}")));
    let (warning, hot) = (deflection(WARNING_DB), deflection(HOT_DB));
    for (index, side) in ["Left", "Right"].into_iter().enumerate() {
        let offset = index as f64 * (thickness + GAP);
        let segment = |from: f64, to: f64| {
            if vertical {
                Rect::new(offset, length * (1.0 - to), thickness, length * (to - from))
            } else {
                Rect::new(length * from, offset, length * (to - from), thickness)
            }
        };
        fill(painter, &track, segment(0.0, 1.0), 2.0);
        let peak = deflection(own.number(&format!("Peak{side}Db")));
        let average = deflection(own.number(&format!("Rms{side}Db")));
        for (level, opacity) in [(peak, 0.38), (average.min(peak), 1.0)] {
            faded(painter, opacity, |painter| {
                if level > 0.0 {
                    fill(painter, &low, segment(0.0, level.min(warning)), 0.0);
                }
                if level > warning {
                    fill(painter, &middle, segment(warning, level.min(hot)), 0.0);
                }
                if level > hot {
                    fill(painter, &high, segment(hot, level), 0.0);
                }
            });
        }
        let held = deflection(holds[index]);
        if held > 0.004 {
            let mark = if vertical {
                Rect::new(offset, (length * (1.0 - held) - 1.0).max(0.0), thickness, 2.0)
            } else {
                Rect::new((length * held - 1.0).min(length - 2.0), offset, 2.0, thickness)
            };
            fill(painter, if held >= hot { &high } else { &hold }, mark, 0.0);
        }
    }
    if !shows_scale {
        return;
    }
    let marks: &[i32] = if length > 220.0 {
        &[0, -3, -6, -9, -12, -18, -24, -36, -48]
    } else {
        &[0, -6, -12, -24, -48]
    };
    let end = 2.0 * thickness + GAP;
    for &db in marks {
        let label = db.to_string().replace('-', "−");
        let text = own.text(&label, "Font.Mono", 400, 9.0, own.brush("Brush.Text.Muted"));
        let place = deflection(f64::from(db));
        if vertical {
            let y = (length * (1.0 - place) - text.height / 2.0).min(length - text.height).max(0.0);
            draw_text(painter, &text, end + 3.0, y);
        } else {
            let x = (length * place - text.width / 2.0).min(length - text.width).max(0.0);
            draw_text(painter, &text, x, end + 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_follow_the_iec_scale() {
        assert_eq!(deflection(-90.0), 0.0);
        assert_eq!(deflection(-60.0), 0.0);
        assert_eq!(deflection(-20.0), 0.5);
        assert_eq!(deflection(0.0), 1.0);
        assert_eq!(deflection(f64::NAN), 0.0);
        let rising: Vec<f64> = (-60..=0).map(|db| deflection(f64::from(db))).collect();
        assert!(rising.is_sorted());
    }

    #[test]
    fn a_peak_is_held_then_falls_down_to_the_signal() {
        let mut hold = Hold::default();
        let mut at = |peak, ms| {
            hold.update(peak, Duration::from_millis(ms));
            hold.shown
        };
        assert_eq!(at(-6.0, 1000), -6.0);
        assert_eq!(at(-30.0, 2500), -6.0);
        assert_eq!(at(-30.0, 3000), -16.0);
        assert_eq!(at(-12.0, 3100), -12.0);
        assert_eq!(at(-60.0, 4600), -12.0);
        assert_eq!(at(-40.0, 9000), -40.0);
    }
}
