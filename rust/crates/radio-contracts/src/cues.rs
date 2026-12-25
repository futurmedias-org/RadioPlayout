//! Porté de `Cues.cs`.

use crate::media::CuePointsDto;
use crate::record;

record! {
    /// Forme d'onde compacte : un pic 0..255 par colonne de MsPerColumn ms.
    pub struct WaveformDto {
        pub duration_ms: i32,
        pub ms_per_column: i32,
        pub peaks: Vec<u8>,
    }
}

record! {
    /// Marqueurs manuels d'un element, tels que saisis dans l'editeur de cue. null = pas de surcharge (valeur automatique).
    /// Millisecondes depuis le debut du fichier.
    /// Contrat 1.37 (complement ADR-0009 du 2026-12-01) : `no_intro`, `no_outro` et `no_segue` disent
    /// « aucun » pour la fin d'intro, le debut d'outro et l'enchainement : le marqueur effectif est absent, meme quand l'analyse en propose un. Une valeur
    /// manuelle du meme marqueur l'emporte (le drapeau est alors efface). Cue-in et cue-out n'ont jamais « aucun ». En lecture (serveur 1.37 et plus) :
    /// toujours vrai ou faux ; null = serveur plus ancien. En ecriture : null = inchange (un poste plus ancien ne les envoie pas et ne les efface donc
    /// pas), vrai = aucun, faux = de nouveau automatique (ou la valeur manuelle donnee).
    pub struct ManualCuesDto {
        pub cue_in_ms: Option<i32>,
        pub cue_out_ms: Option<i32>,
        pub intro_end_ms: Option<i32>,
        pub outro_start_ms: Option<i32>,
        pub segue_ms: Option<i32>,
        pub fade_in_ms: Option<i32>,
        pub fade_out_ms: Option<i32>,
        pub gain_override_db: Option<f64>,
        // Contrat 1.1 : marqueurs etendus.
        pub intro2_ms: Option<i32>,
        pub intro3_ms: Option<i32>,
        pub hook_in_ms: Option<i32>,
        pub hook_fade_ms: Option<i32>,
        pub hook_out_ms: Option<i32>,
        pub loop_in_ms: Option<i32>,
        pub loop_out_ms: Option<i32>,
        pub anchor_ms: Option<i32>,
        // Contrat 1.37 : marqueur « aucun » (voir CueNoneRules).
        pub no_intro: Option<bool>,
        pub no_outro: Option<bool>,
        pub no_segue: Option<bool>,
    }
}

impl ManualCuesDto {
    /// Aucune surcharge.
    pub fn empty() -> Self {
        Self::default()
    }
}

/// Marqueur « aucun » (contrat 1.37, complement ADR-0009 du 2026-12-01) : la fin d'intro, le debut d'outro et l'enchainement peuvent etre
/// supprimes pour de bon, au lieu de revenir a la valeur de l'analyse. Le marqueur effectif est alors null, comme pour un titre ou l'analyse n'a rien
/// trouve : le moteur, le generateur et les voix le lisent deja ainsi (enchainement absent = le suivant part a la fin, sans fondu).
pub mod cue_none_rules {

    /// Premier contrat mineur qui enregistre « aucun » : en dessous, le poste n'offre pas « Supprimer » (le serveur ignorerait le drapeau).
    pub const FIRST_CONTRACT_MINOR: i32 = 37;
    pub const TOO_OLD: &str = "Ce serveur est trop ancien pour supprimer un marqueur (contrat 1.37 requis) : « Revenir à l'automatique » reste possible. Mettez le serveur à jour.";

    /// Marqueur effectif : la valeur manuelle, sinon rien si « aucun », sinon l'automatique.
    pub fn resolve(manual: Option<i32>, none: Option<bool>, auto: Option<i32>) -> Option<i32> {
        manual.or(if none == Some(true) { None } else { auto })
    }

    /// Drapeau a enregistrer : une valeur manuelle l'efface ; null (poste plus ancien) garde l'etat enregistre `stored`.
    pub fn merge(manual: Option<i32>, requested: Option<bool>, stored: bool) -> bool {
        manual.is_none() && requested.unwrap_or(stored)
    }
}

record! {
    /// Tout ce que l'editeur de cue a besoin de savoir sur un element.
    pub struct MediaCueDto {
        pub media_item_id: i64,
        pub title: String,
        pub artist: String,
        pub file_path: String,
        pub duration_ms: i32,
        pub auto: CuePointsDto,
        pub manual: ManualCuesDto,
        pub effective: CuePointsDto,
        pub loudness_lufs: Option<f64>,
        pub replay_gain_db: Option<f64>,
        pub waveform: Option<WaveformDto>,
    }
}

/// Regles de coherence des marqueurs, partagees par le serveur (validation) et le client (editeur).
pub mod cue_rules {
    use crate::cues::{ManualCuesDto, cue_none_rules};
    use crate::media::CuePointsDto;

    pub const MIN_FADE_MS: i32 = 0;
    pub const MAX_FADE_MS: i32 = 30_000;

    /// Verifie l'ordre cue-in ≤ intro ≤ outro/segue ≤ cue-out et les bornes. Retourne les messages d'erreur (vide si valide).
    pub fn validate(c: &CuePointsDto, duration_ms: i32) -> Vec<String> {
        let mut errors: Vec<&str> = Vec::new();
        let cue_in = c.cue_in_ms;
        let cue_out = c.cue_out_ms.unwrap_or(duration_ms);
        let outside = |v: Option<i32>, low: i32| v.is_some_and(|v| v < low || v > cue_out);
        let bad_fade = |v: Option<i32>| v.is_some_and(|v| !(MIN_FADE_MS..=MAX_FADE_MS).contains(&v));
        let mut check = |bad: bool, message: &'static str| {
            if bad {
                errors.push(message);
            }
        };
        check(cue_in < 0, "Le cue-in ne peut pas etre negatif.");
        check(
            duration_ms > 0 && cue_out > duration_ms.wrapping_add(1),
            "Le cue-out depasse la fin du fichier.",
        );
        check(cue_out <= cue_in, "Le cue-out doit etre apres le cue-in.");
        check(
            outside(c.intro_end_ms, cue_in),
            "La fin d'intro doit etre entre le cue-in et le cue-out.",
        );
        check(
            outside(c.segue_ms, cue_in),
            "Le point de segue doit etre entre le cue-in et le cue-out.",
        );
        check(
            outside(c.outro_start_ms, cue_in),
            "Le debut d'outro doit etre entre le cue-in et le cue-out.",
        );
        check(
            c.intro_end_ms.zip(c.segue_ms).is_some_and(|(intro, segue)| intro > segue),
            "La fin d'intro doit preceder le segue.",
        );
        check(bad_fade(c.fade_in_ms), "Le fondu d'entree doit etre entre 0 et 30 s.");
        check(bad_fade(c.fade_out_ms), "Le fondu de sortie doit etre entre 0 et 30 s.");
        check(c.gain_db < -30.0 || c.gain_db > 20.0, "Le gain doit etre entre -30 et +20 dB.");

        // Contrat 1.1 : marqueurs etendus.
        let intro_end = c.intro_end_ms.unwrap_or(cue_in);
        check(
            outside(c.intro2_ms, intro_end),
            "Intro 2 doit suivre la fin d'intro et preceder le cue-out.",
        );
        check(
            outside(c.intro3_ms, c.intro2_ms.unwrap_or(intro_end)),
            "Intro 3 doit suivre Intro 2 et preceder le cue-out.",
        );
        check(
            outside(c.hook_in_ms, cue_in),
            "Le debut du hook doit etre entre le cue-in et le cue-out.",
        );
        check(
            c.hook_out_ms.is_some_and(|v| v <= c.hook_in_ms.unwrap_or(cue_in) || v > cue_out),
            "La fin du hook doit suivre son debut et preceder le cue-out.",
        );
        check(bad_fade(c.hook_fade_ms), "Le fondu du hook doit etre entre 0 et 30 s.");
        check(
            c.hook_in_ms.is_none() != c.hook_out_ms.is_none(),
            "Le hook demande un debut et une fin.",
        );
        check(
            outside(c.loop_in_ms, cue_in),
            "Le debut de boucle doit etre entre le cue-in et le cue-out.",
        );
        check(
            c.loop_out_ms
                .is_some_and(|v| v <= c.loop_in_ms.unwrap_or(cue_in).wrapping_add(100) || v > cue_out),
            "La fin de boucle doit suivre son debut d'au moins 100 ms et preceder le cue-out.",
        );
        check(
            c.loop_in_ms.is_none() != c.loop_out_ms.is_none(),
            "La boucle demande un debut et une fin.",
        );
        check(outside(c.anchor_ms, cue_in), "L'ancre doit etre entre le cue-in et le cue-out.");
        errors.into_iter().map(str::to_owned).collect()
    }

    /// Marqueurs effectifs = manuel, sinon automatique ; intro, outro et enchainement « aucun » (contrat 1.37) : absents.
    pub fn effective(auto: &CuePointsDto, manual: &ManualCuesDto, duration_ms: i32) -> CuePointsDto {
        CuePointsDto {
            cue_in_ms: manual.cue_in_ms.unwrap_or(auto.cue_in_ms),
            cue_out_ms: manual.cue_out_ms.or(auto.cue_out_ms).or((duration_ms > 0).then_some(duration_ms)),
            intro_end_ms: cue_none_rules::resolve(manual.intro_end_ms, manual.no_intro, auto.intro_end_ms),
            outro_start_ms: cue_none_rules::resolve(manual.outro_start_ms, manual.no_outro, auto.outro_start_ms),
            segue_ms: cue_none_rules::resolve(manual.segue_ms, manual.no_segue, auto.segue_ms),
            fade_in_ms: manual.fade_in_ms.or(auto.fade_in_ms),
            fade_out_ms: manual.fade_out_ms.or(auto.fade_out_ms),
            gain_db: manual.gain_override_db.map_or(auto.gain_db, |g| g as f32),
            intro2_ms: manual.intro2_ms.or(auto.intro2_ms),
            intro3_ms: manual.intro3_ms.or(auto.intro3_ms),
            hook_in_ms: manual.hook_in_ms.or(auto.hook_in_ms),
            hook_fade_ms: manual.hook_fade_ms.or(auto.hook_fade_ms),
            hook_out_ms: manual.hook_out_ms.or(auto.hook_out_ms),
            loop_in_ms: manual.loop_in_ms.or(auto.loop_in_ms),
            loop_out_ms: manual.loop_out_ms.or(auto.loop_out_ms),
            anchor_ms: manual.anchor_ms.or(auto.anchor_ms),
        }
    }

    /// Points de parole de l'intro, tries, relatifs au cue-in (pour le compte a rebours du deck).
    pub fn intro_points_from_cue_in(c: &CuePointsDto) -> Vec<i32> {
        let mut points: Vec<i32> = [c.intro_end_ms, c.intro2_ms, c.intro3_ms]
            .into_iter()
            .flatten()
            .filter(|v| *v > c.cue_in_ms)
            .map(|v| v.wrapping_sub(c.cue_in_ms))
            .collect();
        points.sort_unstable();
        points.dedup();
        points
    }

    /// Avance a appliquer a une heure fixe : l'ancre (sinon le cue-in) tombe sur l'heure.
    pub fn anchor_offset_ms(c: &CuePointsDto) -> i32 {
        c.anchor_ms.filter(|a| *a > c.cue_in_ms).map_or(0, |a| a.wrapping_sub(c.cue_in_ms))
    }
}

record! {
    /// Extrait « hook » d'un element (contrat 1.1) : pour les teasers et les jingles de programmation.
    pub struct HookDto {
        pub media_item_id: i64,
        pub hook_in_ms: i32,
        pub hook_out_ms: i32,
        pub hook_fade_ms: i32,
        pub is_manual: bool,
    }
    computed { length_ms: i32 }
}

impl HookDto {
    pub fn length_ms(&self) -> i32 {
        self.hook_out_ms.wrapping_sub(self.hook_in_ms)
    }
}
