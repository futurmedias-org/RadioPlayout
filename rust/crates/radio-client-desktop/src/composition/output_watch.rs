//! Sorties son qui se taisent : une carte debranchee n'appelle plus le rendu. Le compte des blocs rendus suffit a le voir, quel que soit le pilote.

use std::{collections::HashMap, time::Duration};

/// Silence du pilote au bout duquel la sortie est dite perdue.
const LOST_AFTER: Duration = Duration::from_secs(2);
/// Releve en retard (mise en veille, pilote lent a s'ouvrir) : le temps passe entre-temps ne prouve rien.
const LATE: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct OutputWatch {
    outputs: HashMap<String, Watched>,
    last: Option<Duration>,
}

struct Watched {
    blocks: i64,
    /// Dernier releve ou le compte avait avance.
    moved: Duration,
}

impl OutputWatch {
    /// `blocks` : blocs rendus depuis l'ouverture, par sortie. Rend les sorties perdues, dans le meme ordre.
    pub fn observe<'a>(&mut self, now: Duration, blocks: &[(&'a str, i64)]) -> Vec<&'a str> {
        let elapsed = self.last.replace(now).map_or(Duration::ZERO, |last| now.saturating_sub(last));
        let uncounted = if elapsed > LATE { elapsed } else { Duration::ZERO };
        let mut lost = Vec::new();
        for &(name, blocks) in blocks {
            let watched = self.outputs.entry(name.to_owned()).or_insert(Watched { blocks, moved: now });
            watched.moved += uncounted;
            if watched.blocks != blocks {
                *watched = Watched { blocks, moved: now };
            }
            if now.saturating_sub(watched.moved) >= LOST_AFTER {
                lost.push(name);
            }
        }
        lost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn an_output_whose_card_stops_calling_is_lost_until_it_plays_again() {
        let mut watch = OutputWatch::default();
        for step in 0..10 {
            assert!(
                watch
                    .observe(at(step * 500), &[("PFL", step as i64), ("AIR", step as i64)])
                    .is_empty()
            );
        }
        // La carte de la pre-ecoute disparait a 4,5 s.
        assert!(watch.observe(at(5000), &[("PFL", 9), ("AIR", 10)]).is_empty());
        assert!(watch.observe(at(5500), &[("PFL", 9), ("AIR", 11)]).is_empty());
        assert!(watch.observe(at(6000), &[("PFL", 9), ("AIR", 12)]).is_empty());
        assert_eq!(watch.observe(at(6500), &[("PFL", 9), ("AIR", 13)]), ["PFL"]);
        assert_eq!(watch.observe(at(7000), &[("PFL", 9), ("AIR", 14)]), ["PFL"]);
        assert!(watch.observe(at(7500), &[("PFL", 10), ("AIR", 15)]).is_empty());
    }

    #[test]
    fn a_computer_that_slept_does_not_look_like_a_lost_card() {
        let mut watch = OutputWatch::default();
        assert!(watch.observe(at(0), &[("PFL", 1)]).is_empty());
        assert!(watch.observe(at(3_600_000), &[("PFL", 1)]).is_empty());
        for step in 1..4 {
            assert!(watch.observe(at(3_600_000 + step * 500), &[("PFL", 1)]).is_empty());
        }
        assert_eq!(watch.observe(at(3_602_000), &[("PFL", 1)]), ["PFL"]);
    }
}
