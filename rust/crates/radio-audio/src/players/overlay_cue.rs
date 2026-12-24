use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::Player;
use crate::audio_format::AudioFormat;
use crate::fades::FadeShapes;
use crate::time_span::TimeSpan;

/// Voix posee sur un element et baisse de son de cet element, declenchees par la position de lecture de l'element, a l'echantillon pres
/// (complement ADR-0014 du 2026-10-01, voice track libre). Positions en frames depuis le depart de la lecture de l'element (cue-in, ou
/// point de reprise) :
///  - de [`duck_start_frame`](Self::duck_start_frame) a [`voice_start_frame`](Self::voice_start_frame) l'element descend vers
///    [`duck_gain`](Self::duck_gain) (rampe en S) ;
///  - a `voice_start_frame` le player [`voice`](Self::voice) demarre (meme bus, comme un segue) ; `None` = baisse seule (fin du precedent ou
///    debut du suivant sous un voice track pose avant / apres) ;
///  - a [`duck_end_frame`](Self::duck_end_frame) l'element remonte a l'unite en [`up_frames`](Self::up_frames), ou s'eteint
///    ([`release_to_silence`](Self::release_to_silence) : le player se termine comme a la fin d'un fondu ; armee par [`Player::arm_duck`], une
///    telle baisse remplace le fondu de segue de l'element, qui reste sous la voix au lieu de fondre).
///
/// Objet immuable construit hors du thread audio et publie par reference ([`Player::arm_overlay`], [`Player::arm_duck`]) : le thread audio ne
/// fait que le lire, sans allocation ni verrou. Chaque cue construite est distincte : en armer une nouvelle, meme identique, repart de la
/// premiere etape ; rearmer la meme (`Arc` clone) ne change rien.
pub struct OverlayCue {
    id: u64,
    voice: Option<Arc<Player>>,
    voice_start_frame: i64,
    voice_frames: i64,
    duck_gain: f32,
    down_frames: i32,
    up_frames: i32,
    release_to_silence: bool,
}

impl OverlayCue {
    pub fn new(
        voice: Option<Arc<Player>>,
        voice_start_frame: i64,
        voice_frames: i64,
        duck_gain: f32,
        down_frames: i32,
        up_frames: i32,
        release_to_silence: bool,
    ) -> Self {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1); // 0 = aucune cue vue par le thread audio
        OverlayCue {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            voice,
            voice_start_frame,
            voice_frames: voice_frames.max(0),
            duck_gain: if duck_gain.is_finite() { duck_gain.clamp(0.0, 1.0) } else { 1.0 },
            down_frames: down_frames.max(0),
            up_frames: up_frames.max(0),
            release_to_silence,
        }
    }

    /// Meme chose en temps : `voice_start` depuis le depart de la lecture, baisse en dB (0 = aucune).
    #[allow(clippy::too_many_arguments)]
    pub fn from_times(
        format: AudioFormat,
        voice: Option<Arc<Player>>,
        voice_start: TimeSpan,
        voice_length: TimeSpan,
        duck_db: f64,
        down: TimeSpan,
        up: TimeSpan,
        release_to_silence: bool,
    ) -> Self {
        Self::new(
            voice,
            format.frames_from_duration(voice_start),
            format.frames_from_duration(voice_length),
            FadeShapes::db_to_linear(if duck_db > 0.0 { 0.0 } else { duck_db as f32 }),
            format.frames_from_duration(down) as i32,
            format.frames_from_duration(up) as i32,
            release_to_silence,
        )
    }

    /// Identite de la cue (egalite de reference de la version C#), jamais 0.
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub fn voice(&self) -> Option<&Arc<Player>> {
        self.voice.as_ref()
    }

    pub fn voice_start_frame(&self) -> i64 {
        self.voice_start_frame
    }

    pub fn voice_frames(&self) -> i64 {
        self.voice_frames
    }

    pub fn duck_gain(&self) -> f32 {
        self.duck_gain
    }

    pub fn down_frames(&self) -> i32 {
        self.down_frames
    }

    pub fn up_frames(&self) -> i32 {
        self.up_frames
    }

    pub fn release_to_silence(&self) -> bool {
        self.release_to_silence
    }

    pub fn duck_start_frame(&self) -> i64 {
        self.voice_start_frame.wrapping_sub(i64::from(self.down_frames))
    }

    pub fn duck_end_frame(&self) -> i64 {
        self.voice_start_frame.wrapping_add(self.voice_frames)
    }
}
