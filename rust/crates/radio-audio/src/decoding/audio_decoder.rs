use crate::audio_format::AudioFormat;
use crate::error::AudioError;
use crate::time_span::TimeSpan;

/// Element a charger dans un player. Tous les points sont exprimes par rapport au debut du fichier.
/// Le moteur ne connait ni la base ni la playlist : c'est l'automation qui construit cet objet.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayerItem {
    /// Fichier, ou URL de flux.
    pub path: String,
    pub cue_in: TimeSpan,
    pub cue_out: Option<TimeSpan>,
    pub segue: Option<TimeSpan>,
    pub fade_out_duration: TimeSpan,
    pub gain_db: f32,
    pub tag: i64,
    /// Boucle (tapis) : quand le decodage atteint `loop_out`, il repart de `loop_in` ; l'element ne se termine plus tout seul.
    pub loop_in: Option<TimeSpan>,
    pub loop_out: Option<TimeSpan>,
}

impl PlayerItem {
    /// Element minimal : gain 0 dB, sans etiquette ni boucle.
    pub fn new(
        path: impl Into<String>,
        cue_in: TimeSpan,
        cue_out: Option<TimeSpan>,
        segue: Option<TimeSpan>,
        fade_out_duration: TimeSpan,
    ) -> Self {
        PlayerItem {
            path: path.into(),
            cue_in,
            cue_out,
            segue,
            fade_out_duration,
            gain_db: 0.0,
            tag: 0,
            loop_in: None,
            loop_out: None,
        }
    }

    /// Fichier entier, fondu de 3 s.
    pub fn simple(path: impl Into<String>) -> Self {
        PlayerItem::new(path, TimeSpan::ZERO, None, None, TimeSpan::from_secs(3))
    }

    pub fn has_loop(&self) -> bool {
        self.loop_bounds().is_some()
    }

    /// Bornes de la boucle, si elle est valide.
    pub fn loop_bounds(&self) -> Option<(TimeSpan, TimeSpan)> {
        match (self.loop_in, self.loop_out) {
            (Some(loop_in), Some(loop_out)) if loop_out > loop_in => Some((loop_in, loop_out)),
            _ => None,
        }
    }
}

/// Decodeur ouvert sur un fichier, produisant du float interleave au format du moteur.
/// Vit exclusivement sur le thread decodeur : il peut allouer et faire des I/O. Se libere au `drop`.
pub trait AudioDecoder: Send {
    fn format(&self) -> AudioFormat;

    /// Duree totale du fichier si connue.
    fn total_duration(&self) -> Option<TimeSpan>;

    /// Positionne le decodeur au temps demande.
    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError>;

    /// Lit jusqu'a `frames` frames. Retourne le nombre de frames lues, 0 en fin de fichier.
    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError>;
}

pub trait AudioDecoderFactory: Send + Sync {
    /// Ouvre un fichier et renvoie un decodeur deja converti au format cible.
    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError>;

    fn supports(&self, path: &str) -> bool;
}
