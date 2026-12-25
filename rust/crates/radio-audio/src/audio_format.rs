use std::fmt;

use crate::time_span::TimeSpan;

/// Format interne du moteur : float 32 bits interleave, N canaux, frequence fixe par moteur.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: usize,
}

impl AudioFormat {
    pub const CD: AudioFormat = AudioFormat::new(44100, 2);
    pub const STUDIO48: AudioFormat = AudioFormat::new(48000, 2);

    pub const fn new(sample_rate: u32, channels: usize) -> Self {
        AudioFormat { sample_rate, channels }
    }

    pub fn frames_from_duration(&self, duration: TimeSpan) -> i64 {
        (duration.total_seconds() * f64::from(self.sample_rate)).round_ties_even() as i64
    }

    pub fn duration_from_frames(&self, frames: i64) -> TimeSpan {
        TimeSpan::from_secs_f64(frames as f64 / f64::from(self.sample_rate))
    }

    pub fn samples_from_frames(&self, frames: usize) -> usize {
        frames * self.channels
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.sample_rate > 0 && self.channels > 0
    }
}

impl fmt::Display for AudioFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "AudioFormat {{ SampleRate = {}, Channels = {} }}",
            self.sample_rate, self.channels
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum AudioApi {
    /// Sortie logicielle cadencee par horloge : machine sans carte son, tests, encodeur seul.
    Null = 0,
    WasapiShared = 1,
    WasapiExclusive = 2,
    Asio = 3,
    /// Core Audio (macOS), toujours en partage.
    CoreAudio = 4,
}

/// Peripherique de sortie. `channels` : canaux du peripherique (mixage partage), 0 = inconnu (pilote ASIO non ouvert).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub api: AudioApi,
    pub is_default: bool,
    pub channels: usize,
}

/// Parametres d'ouverture d'une sortie physique. `channel_offset` : premier canal (0 = canaux 1-2) ou le moteur depose sa stereo sur un
/// peripherique multicanal (matrice virtuelle, carte Dante, VBAN) ; les autres canaux restent muets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioOutputSettings {
    pub api: AudioApi,
    pub device_id: Option<String>,
    pub format: AudioFormat,
    pub latency_ms: u32,
    pub channel_offset: usize,
}

impl AudioOutputSettings {
    pub fn new(api: AudioApi, device_id: Option<String>, format: AudioFormat, latency_ms: u32) -> Self {
        AudioOutputSettings {
            api,
            device_id,
            format,
            latency_ms,
            channel_offset: 0,
        }
    }
}

impl Default for AudioOutputSettings {
    fn default() -> Self {
        AudioOutputSettings::new(AudioApi::WasapiShared, None, AudioFormat::STUDIO48, 20)
    }
}
