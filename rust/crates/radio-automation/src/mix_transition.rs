//! Porte de `MixTransition.cs`.

use radio_contracts::CuePointsDto;
use radio_contracts::text::fixed;

use crate::air_time;

/// Transition entre deux elements consecutifs (editeur de mix) : ce qui se regle sur la ligne, pas sur le titre. Toutes les valeurs sont en millisecondes de fichier.
/// Le suivant demarre a `prev_segue_ms` du precedent ; le precedent s'eteint en `prev_fade_out_ms` a partir de ce point (ou coupe net a son cue-out si aucun fondu) ;
/// le suivant entre a `next_cue_in_ms` avec un fondu d'entree `next_fade_in_ms`. Immuable : chaque reglage rend une nouvelle transition bornee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MixTransition {
    pub prev_cue_in_ms: i32,
    pub prev_cue_out_ms: i32,
    pub prev_segue_ms: i32,
    pub prev_fade_out_ms: i32,
    pub prev_duration_ms: i32,
    pub next_cue_in_ms: i32,
    pub next_cue_out_ms: Option<i32>,
    pub next_fade_in_ms: i32,
    pub next_duration_ms: i32,
}

fn fade(ms: i32) -> i32 {
    ms.clamp(MixTransition::MIN_FADE_MS, MixTransition::MAX_FADE_MS)
}

impl MixTransition {
    pub const MIN_FADE_MS: i32 = 0;
    pub const MAX_FADE_MS: i32 = 30_000;
    /// Avance habituelle d'une pre-ecoute sur le segue.
    pub const PREVIEW_LEAD_MS: i32 = 10_000;

    /// Transition telle que l'automation la jouera avec les marqueurs actuels des deux lignes.
    pub fn from_cues(
        prev: &CuePointsDto,
        prev_duration_ms: i32,
        prev_fade_out_ms: i32,
        next: &CuePointsDto,
        next_duration_ms: i32,
    ) -> Self {
        MixTransition {
            prev_cue_in_ms: prev.cue_in_ms,
            prev_cue_out_ms: prev.cue_out_ms.unwrap_or(prev_duration_ms),
            prev_segue_ms: air_time::next_start_ms(prev, prev_duration_ms), // le point de depart que le moteur utilisera
            prev_fade_out_ms: fade(prev.fade_out_ms.unwrap_or(prev_fade_out_ms)),
            prev_duration_ms,
            next_cue_in_ms: next.cue_in_ms,
            next_cue_out_ms: next.cue_out_ms,
            next_fade_in_ms: fade(next.fade_in_ms.unwrap_or(0)),
            next_duration_ms,
        }
    }

    /// Duree pendant laquelle les deux elements se chevauchent a l'antenne (0 = enchainement sec).
    pub fn overlap_ms(&self) -> i32 {
        (self.prev_cue_out_ms - self.prev_segue_ms).max(0)
    }

    /// Temps d'antenne du precedent jusqu'au depart du suivant.
    pub fn prev_air_length_ms(&self) -> i32 {
        (self.prev_segue_ms - self.prev_cue_in_ms).max(0)
    }

    /// Le fondu de sortie s'arrete de lui-meme avant le cue-out ? (sinon la coupure au cue-out est nette)
    pub fn fade_ends_before_cue_out(&self) -> bool {
        self.prev_fade_out_ms > 0 && self.prev_segue_ms + self.prev_fade_out_ms < self.prev_cue_out_ms
    }

    /// Le segue reste entre le cue-in et le cue-out du precedent. Panique, comme le C#, si le cue-out precede le cue-in (marqueurs incoherents).
    pub fn with_segue(self, ms: i32) -> Self {
        MixTransition {
            prev_segue_ms: ms.clamp(self.prev_cue_in_ms, self.prev_cue_out_ms),
            ..self
        }
    }

    /// Deplace le cue-out du precedent ; le segue ne peut pas le depasser.
    pub fn with_prev_cue_out(self, ms: i32) -> Self {
        let first = self.prev_cue_in_ms + 10;
        let cue_out = ms.clamp(first, self.prev_duration_ms.max(first));
        MixTransition {
            prev_cue_out_ms: cue_out,
            prev_segue_ms: self.prev_segue_ms.min(cue_out),
            ..self
        }
    }

    pub fn with_prev_fade_out(self, ms: i32) -> Self {
        MixTransition {
            prev_fade_out_ms: fade(ms),
            ..self
        }
    }

    /// Fin du fondu de sortie exprimee en position fichier du precedent (poignee sur la forme d'onde).
    pub fn with_prev_fade_end(self, ms: i32) -> Self {
        self.with_prev_fade_out(ms - self.prev_segue_ms)
    }

    pub fn with_next_cue_in(self, ms: i32) -> Self {
        let last = (self.next_cue_out_ms.unwrap_or(self.next_duration_ms) - 10).max(0);
        MixTransition {
            next_cue_in_ms: ms.clamp(0, last),
            ..self
        }
    }

    pub fn with_next_fade_in(self, ms: i32) -> Self {
        MixTransition {
            next_fade_in_ms: fade(ms),
            ..self
        }
    }

    /// Fin du fondu d'entree en position fichier du suivant.
    pub fn with_next_fade_end(self, ms: i32) -> Self {
        self.with_next_fade_in(ms - self.next_cue_in_ms)
    }

    /// Decale le depart du suivant de `delta_ms` (positif = plus tard) sans toucher aux autres reglages.
    pub fn shift(self, delta_ms: i32) -> Self {
        self.with_segue(self.prev_segue_ms + delta_ms)
    }

    /// Marqueurs revises du precedent (les autres marqueurs sont conserves).
    pub fn apply_to_previous(&self, prev: &CuePointsDto) -> CuePointsDto {
        CuePointsDto {
            cue_out_ms: Some(self.prev_cue_out_ms),
            segue_ms: Some(self.prev_segue_ms),
            fade_out_ms: Some(self.prev_fade_out_ms),
            intro_end_ms: prev.intro_end_ms.map(|i| i.min(self.prev_segue_ms)),
            outro_start_ms: prev.outro_start_ms.map(|o| o.min(self.prev_cue_out_ms)),
            ..prev.clone()
        }
    }

    /// Marqueurs revises du suivant.
    pub fn apply_to_next(&self, next: &CuePointsDto) -> CuePointsDto {
        CuePointsDto {
            cue_in_ms: self.next_cue_in_ms,
            fade_in_ms: Some(self.next_fade_in_ms).filter(|f| *f > 0),
            intro_end_ms: next.intro_end_ms.map(|i| i.max(self.next_cue_in_ms)),
            ..next.clone()
        }
    }

    /// Position de depart d'une pre-ecoute de la transition : `lead_ms` avant le segue ([`PREVIEW_LEAD_MS`](Self::PREVIEW_LEAD_MS) d'habitude), jamais avant le cue-in.
    pub fn preview_start_ms(&self, lead_ms: i32) -> i32 {
        self.prev_cue_in_ms.max(self.prev_segue_ms - lead_ms)
    }

    /// Texte lisible pour la regie : « chevauchement 4,2 s · fondu 3,0 s · suivant à 0,5 s ».
    pub fn describe(&self) -> String {
        // Texte d'interface en francais : virgule decimale quelle que soit la langue de la machine (serveur Linux, CI en anglais).
        let s = |ms: i32| fixed(f64::from(ms) / 1000.0, 1).replace('.', ",");
        let overlap = match self.overlap_ms() {
            0 => "enchaînement sec".to_owned(),
            ms => format!("chevauchement {} s", s(ms)),
        };
        let fade = if self.prev_fade_out_ms > 0 {
            format!("fondu sortie {} s", s(self.prev_fade_out_ms))
        } else {
            "sans fondu de sortie".to_owned()
        };
        let fade_in = if self.next_fade_in_ms > 0 {
            format!("fondu entrée {} s", s(self.next_fade_in_ms))
        } else {
            "entrée sèche".to_owned()
        };
        format!("{overlap} · {fade} · {fade_in}")
    }

    pub fn validate(&self) -> Vec<&'static str> {
        let mut errors = Vec::new();
        if self.prev_segue_ms < self.prev_cue_in_ms || self.prev_segue_ms > self.prev_cue_out_ms {
            errors.push("Le départ du suivant doit être entre le cue-in et le cue-out du précédent.");
        }
        if self.prev_cue_out_ms > self.prev_duration_ms && self.prev_duration_ms > 0 {
            errors.push("Le cue-out du précédent dépasse le fichier.");
        }
        if self.next_cue_in_ms < 0 || self.next_cue_out_ms.is_some_and(|out| self.next_cue_in_ms >= out) {
            errors.push("Le cue-in du suivant doit précéder son cue-out.");
        }
        let bad = |ms: i32| !(Self::MIN_FADE_MS..=Self::MAX_FADE_MS).contains(&ms);
        if bad(self.prev_fade_out_ms) || bad(self.next_fade_in_ms) {
            errors.push("Les fondus doivent être entre 0 et 30 s.");
        }
        errors
    }
}
