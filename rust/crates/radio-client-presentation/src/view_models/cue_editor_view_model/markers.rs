//! Les marqueurs d'un element pendant l'edition : valeurs effectives, ce qui est pose a la main, ce qui est supprime. Une copie vaut une entree d'annulation.

use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto};
use radio_ui::instruments::CueMarker;

/// Tous les marqueurs, dans l'ordre du tableau.
pub const ALL_MARKERS: [CueMarker; 12] = [
    CueMarker::CueIn,
    CueMarker::IntroEnd,
    CueMarker::Intro2,
    CueMarker::Intro3,
    CueMarker::HookIn,
    CueMarker::HookOut,
    CueMarker::LoopIn,
    CueMarker::LoopOut,
    CueMarker::OutroStart,
    CueMarker::Segue,
    CueMarker::Anchor,
    CueMarker::CueOut,
];

const DEFAULT_HOOK_FADE_MS: i32 = 1500;

/// Seuls la fin d'intro, l'outro et l'enchainement peuvent valoir « aucun » ; jamais le debut ni la fin.
pub fn can_be_none(marker: CueMarker) -> bool {
    matches!(marker, CueMarker::IntroEnd | CueMarker::OutroStart | CueMarker::Segue)
}

/// Un ensemble de marqueurs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct MarkerSet(u16);

impl MarkerSet {
    fn has(self, marker: CueMarker) -> bool {
        self.0 & (1 << marker as u16) != 0
    }

    fn put(&mut self, marker: CueMarker, is_in: bool) {
        let bit = 1 << marker as u16;
        if is_in {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Markers {
    values: [Option<i32>; 12],
    manual: MarkerSet,
    /// Supprimes pour de bon, meme quand l'analyse en propose un.
    none: MarkerSet,
    /// « Revenir a l'automatique » demande depuis le chargement : le drapeau part a faux. Sans geste il part a `None` (inchange) : un marqueur que personne
    /// n'a touche ne change jamais d'etat.
    back_to_auto: MarkerSet,
    pub fade_in: Option<i32>,
    pub fade_out: Option<i32>,
    pub hook_fade: Option<i32>,
    pub gain_db: f64,
    pub gain_is_manual: bool,
}

/// Bornes tolerantes : quand la haute passe sous la basse (marqueurs croises), la basse gagne.
fn clamp(value: i32, low: i32, high: i32) -> i32 {
    value.min(high).max(low)
}

impl Markers {
    pub fn of(dto: &MediaCueDto) -> Self {
        let (e, m) = (&dto.effective, &dto.manual);
        let mut markers = Self {
            fade_in: e.fade_in_ms,
            fade_out: e.fade_out_ms,
            hook_fade: e.hook_fade_ms,
            gain_db: f64::from(e.gain_db),
            gain_is_manual: m.gain_override_db.is_some(),
            ..Self::default()
        };
        for (marker, value, manual) in [
            (CueMarker::CueIn, Some(e.cue_in_ms), m.cue_in_ms),
            (CueMarker::CueOut, Some(e.cue_out_ms.unwrap_or(dto.duration_ms)), m.cue_out_ms),
            (CueMarker::IntroEnd, e.intro_end_ms, m.intro_end_ms),
            (CueMarker::OutroStart, e.outro_start_ms, m.outro_start_ms),
            (CueMarker::Segue, e.segue_ms, m.segue_ms),
            (CueMarker::Intro2, e.intro2_ms, m.intro2_ms),
            (CueMarker::Intro3, e.intro3_ms, m.intro3_ms),
            (CueMarker::HookIn, e.hook_in_ms, m.hook_in_ms),
            (CueMarker::HookOut, e.hook_out_ms, m.hook_out_ms),
            (CueMarker::LoopIn, e.loop_in_ms, m.loop_in_ms),
            (CueMarker::LoopOut, e.loop_out_ms, m.loop_out_ms),
            (CueMarker::Anchor, e.anchor_ms, m.anchor_ms),
        ] {
            markers.set(marker, value);
            markers.manual.put(marker, manual.is_some());
        }
        for (marker, none, manual) in [
            (CueMarker::IntroEnd, m.no_intro, m.intro_end_ms),
            (CueMarker::OutroStart, m.no_outro, m.outro_start_ms),
            (CueMarker::Segue, m.no_segue, m.segue_ms),
        ] {
            markers.none.put(marker, none == Some(true) && manual.is_none());
        }
        markers
    }

    pub fn get(&self, marker: CueMarker) -> Option<i32> {
        self.values[marker as usize]
    }

    pub fn cue_in(&self) -> i32 {
        self.get(CueMarker::CueIn).unwrap_or(0)
    }

    pub fn cue_out(&self) -> i32 {
        self.get(CueMarker::CueOut).unwrap_or(0)
    }

    pub fn is_manual(&self, marker: CueMarker) -> bool {
        self.manual.has(marker)
    }

    pub fn is_none(&self, marker: CueMarker) -> bool {
        self.none.has(marker)
    }

    /// Le debut et la fin d'un passage, quand les deux sont poses.
    pub fn span(&self, start: CueMarker, end: CueMarker) -> Option<(i32, i32)> {
        self.get(start).zip(self.get(end))
    }

    fn set(&mut self, marker: CueMarker, value: Option<i32>) {
        self.values[marker as usize] = value;
    }

    fn put(&mut self, marker: CueMarker, value: i32) {
        self.set(marker, Some(value));
        self.manual.put(marker, true);
        self.none.put(marker, false);
        self.back_to_auto.put(marker, false);
    }

    /// Pose un marqueur a la main, dans ses bornes ; ses voisins sont pousses, et un extrait ou une boucle recoit son autre bout.
    pub fn place(&mut self, marker: CueMarker, ms: i32) {
        let (cue_in, cue_out) = (self.cue_in(), self.cue_out());
        let intro = self.get(CueMarker::IntroEnd).unwrap_or(cue_in);
        match marker {
            CueMarker::CueIn => {
                let cue_in = ms.min(cue_out - 10);
                self.put(marker, cue_in);
                if self.get(CueMarker::IntroEnd).is_some_and(|intro| intro < cue_in) {
                    self.set(CueMarker::IntroEnd, Some(cue_in));
                }
            }
            CueMarker::CueOut => {
                let cue_out = ms.max(cue_in + 10);
                self.put(marker, cue_out);
                for pushed in [CueMarker::Segue, CueMarker::OutroStart] {
                    if self.get(pushed).is_some_and(|value| value > cue_out) {
                        self.set(pushed, Some(cue_out));
                    }
                }
            }
            CueMarker::IntroEnd => self.put(marker, clamp(ms, cue_in, self.get(CueMarker::Segue).unwrap_or(cue_out))),
            CueMarker::OutroStart | CueMarker::Anchor => self.put(marker, clamp(ms, cue_in, cue_out)),
            CueMarker::Segue => self.put(marker, clamp(ms, cue_in.max(intro), cue_out)),
            CueMarker::Intro2 => {
                let value = clamp(ms, intro, cue_out);
                self.put(marker, value);
                if self.get(CueMarker::Intro3).is_some_and(|third| third < value) {
                    self.set(CueMarker::Intro3, Some(value));
                }
            }
            CueMarker::Intro3 => self.put(marker, clamp(ms, self.get(CueMarker::Intro2).unwrap_or(intro), cue_out)),
            CueMarker::HookIn => {
                let start = clamp(ms, cue_in, cue_in.max(cue_out - 1000));
                self.put(marker, start);
                if self.get(CueMarker::HookOut).is_none_or(|end| end <= start) {
                    self.put(CueMarker::HookOut, cue_out.min(start + 10_000));
                }
                self.hook_fade.get_or_insert(DEFAULT_HOOK_FADE_MS);
            }
            CueMarker::HookOut => {
                let low = cue_out.min(self.get(CueMarker::HookIn).unwrap_or(cue_in) + 100);
                let end = clamp(ms, low, cue_out);
                self.put(marker, end);
                if self.get(CueMarker::HookIn).is_none() {
                    self.put(CueMarker::HookIn, cue_in.max(end - 10_000));
                }
                self.hook_fade.get_or_insert(DEFAULT_HOOK_FADE_MS);
            }
            CueMarker::LoopIn => {
                let start = clamp(ms, cue_in, cue_in.max(cue_out - 200));
                self.put(marker, start);
                if self.get(CueMarker::LoopOut).is_none_or(|end| end <= start + 100) {
                    self.put(CueMarker::LoopOut, cue_out.min(start + 8000));
                }
            }
            CueMarker::LoopOut => {
                let low = cue_out.min(self.get(CueMarker::LoopIn).unwrap_or(cue_in) + 200);
                let end = clamp(ms, low, cue_out);
                self.put(marker, end);
                if self.get(CueMarker::LoopIn).is_none() {
                    self.put(CueMarker::LoopIn, cue_in.max(end - 8000));
                }
            }
        }
    }

    /// La valeur de l'analyse, ou rien. L'extrait et la boucle vont par paire.
    pub fn reset(&mut self, marker: CueMarker, auto: &CuePointsDto, duration_ms: i32) {
        let mut back = |marker: CueMarker, value: Option<i32>| {
            self.set(marker, value);
            self.manual.put(marker, false);
            self.none.put(marker, false);
            self.back_to_auto.put(marker, can_be_none(marker));
        };
        match marker {
            CueMarker::CueIn => back(marker, Some(auto.cue_in_ms)),
            CueMarker::CueOut => back(marker, Some(auto.cue_out_ms.unwrap_or(duration_ms))),
            CueMarker::IntroEnd => back(marker, auto.intro_end_ms),
            CueMarker::OutroStart => back(marker, auto.outro_start_ms),
            CueMarker::Segue => back(marker, auto.segue_ms),
            CueMarker::Intro2 | CueMarker::Intro3 | CueMarker::Anchor => back(marker, None),
            CueMarker::HookIn | CueMarker::HookOut => {
                back(CueMarker::HookIn, auto.hook_in_ms);
                back(CueMarker::HookOut, auto.hook_out_ms);
                self.hook_fade = auto.hook_fade_ms;
            }
            CueMarker::LoopIn | CueMarker::LoopOut => {
                back(CueMarker::LoopIn, None);
                back(CueMarker::LoopOut, None);
            }
        }
    }

    /// « Aucun » : absent pour ce titre, quoi que l'analyse propose.
    pub fn remove(&mut self, marker: CueMarker) {
        self.set(marker, None);
        self.manual.put(marker, false);
        self.none.put(marker, true);
        self.back_to_auto.put(marker, false);
    }

    pub fn effective(&self) -> CuePointsDto {
        CuePointsDto {
            cue_in_ms: self.cue_in(),
            cue_out_ms: Some(self.cue_out()),
            intro_end_ms: self.get(CueMarker::IntroEnd),
            outro_start_ms: self.get(CueMarker::OutroStart),
            segue_ms: self.get(CueMarker::Segue),
            fade_in_ms: self.fade_in,
            fade_out_ms: self.fade_out,
            gain_db: self.gain_db as f32,
            intro2_ms: self.get(CueMarker::Intro2),
            intro3_ms: self.get(CueMarker::Intro3),
            hook_in_ms: self.get(CueMarker::HookIn),
            hook_fade_ms: self.hook_fade,
            hook_out_ms: self.get(CueMarker::HookOut),
            loop_in_ms: self.get(CueMarker::LoopIn),
            loop_out_ms: self.get(CueMarker::LoopOut),
            anchor_ms: self.get(CueMarker::Anchor),
        }
    }

    /// Ce qui s'enregistre : les surcharges seules. Un magasin qui ne sait pas enregistrer « aucun » n'en recoit jamais : « Supprimer » n'y est pas offert.
    pub fn manual(&self, auto: &CuePointsDto) -> ManualCuesDto {
        let manual = |marker| self.get(marker).filter(|_| self.is_manual(marker));
        let changed = |value: Option<i32>, auto: Option<i32>| value.filter(|_| value != auto);
        let none = |marker| {
            if self.is_none(marker) {
                Some(true)
            } else {
                self.back_to_auto.has(marker).then_some(false)
            }
        };
        ManualCuesDto {
            cue_in_ms: manual(CueMarker::CueIn),
            cue_out_ms: manual(CueMarker::CueOut),
            intro_end_ms: manual(CueMarker::IntroEnd),
            outro_start_ms: manual(CueMarker::OutroStart),
            segue_ms: manual(CueMarker::Segue),
            fade_in_ms: changed(self.fade_in, auto.fade_in_ms),
            fade_out_ms: self.fade_out,
            gain_override_db: self.gain_is_manual.then_some(self.gain_db),
            intro2_ms: manual(CueMarker::Intro2),
            intro3_ms: manual(CueMarker::Intro3),
            hook_in_ms: manual(CueMarker::HookIn),
            hook_fade_ms: changed(self.hook_fade, auto.hook_fade_ms),
            hook_out_ms: manual(CueMarker::HookOut),
            loop_in_ms: manual(CueMarker::LoopIn),
            loop_out_ms: manual(CueMarker::LoopOut),
            anchor_ms: manual(CueMarker::Anchor),
            no_intro: none(CueMarker::IntroEnd),
            no_outro: none(CueMarker::OutroStart),
            no_segue: none(CueMarker::Segue),
        }
    }
}
