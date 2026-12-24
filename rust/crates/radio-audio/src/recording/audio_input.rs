use std::sync::Arc;

use crate::audio_format::{AudioApi, AudioFormat};
use crate::error::AudioError;

/// Abstraction du pilote d'entree (micro, carte son, ligne). Symetrique de [`crate::backends::AudioBackend`] :
/// pilotes du poste, et [`super::NullAudioInputBackend`] (horloge logicielle + generateur) pour les tests et les
/// machines sans micro. Aucune dependance plateforme ici.
pub trait AudioInputBackend: Send + Sync {
    fn name(&self) -> &str;

    fn enumerate_input_devices(&self) -> Vec<AudioInputDeviceInfo>;

    /// Ouvre une entree. Un peripherique absent ou un format refuse echouent ici, jamais dans le callback.
    /// Le callback sera appele depuis le thread de capture du pilote avec des blocs float32 entrelaces
    /// deja convertis au format demande (frequence et nombre de canaux).
    fn open_input(&self, settings: &AudioInputSettings, callback: Arc<dyn AudioCaptureCallback>)
    -> Result<Arc<dyn AudioInput>, AudioError>;
}

/// Une entree physique ou logicielle ouverte.
pub trait AudioInput: Send + Sync {
    /// Format livre au callback (celui demande : le pilote convertit si le peripherique differe).
    fn format(&self) -> AudioFormat;

    /// Taille nominale des blocs de capture en frames : borne de la latence d'entree.
    fn buffer_frames(&self) -> usize;

    fn device_name(&self) -> &str;

    fn is_running(&self) -> bool;

    fn start(&self) -> Result<(), AudioError>;

    fn stop(&self);

    /// Ferme l'entree pour de bon. Par defaut : l'arrete.
    fn dispose(&self) {
        self.stop();
    }
}

/// Contrat de capture (mode push). Appele sur le thread de capture du pilote : pas d'E/S, pas d'attente,
/// temps borne. Une panique sortante est avalee par le pilote pour ne pas tuer le flux.
pub trait AudioCaptureCallback: Send + Sync {
    /// Recoit `frames` frames entrelacees (frames * canaux echantillons).
    fn capture(&self, interleaved: &[f32], frames: usize);
}

/// Peripherique d'entree. `channels` / `sample_rate` : format natif (mixage partage), a titre indicatif.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInputDeviceInfo {
    pub id: String,
    pub name: String,
    pub api: AudioApi,
    pub is_default: bool,
    pub channels: usize,
    pub sample_rate: u32,
}

/// Parametres d'ouverture d'une entree. `format` = ce que le callback doit recevoir.
///
/// Canaux choisis sur un peripherique multicanal (carte Dante, matrice virtuelle, VBAN) : `channel_count` = 0 (defaut) laisse
/// le pilote convertir tous les canaux du peripherique vers `format` ; 1 = le canal `channel_offset` + 1 seul, en
/// mono, recopie sur chaque canal livre ; 2 = la paire `channel_offset` + 1 et + 2, en stereo. Une selection au-dela du
/// peripherique est refusee a l'ouverture, jamais dans le callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioInputSettings {
    pub api: AudioApi,
    pub device_id: Option<String>,
    pub format: AudioFormat,
    pub latency_ms: u32,
    pub channel_offset: usize,
    pub channel_count: usize,
}

impl AudioInputSettings {
    pub fn new(api: AudioApi, device_id: Option<String>, format: AudioFormat, latency_ms: u32) -> Self {
        AudioInputSettings {
            api,
            device_id,
            format,
            latency_ms,
            channel_offset: 0,
            channel_count: 0,
        }
    }

    /// Entree logicielle (20 ms d'ordinaire).
    pub fn null(format: AudioFormat, latency_ms: u32) -> Self {
        AudioInputSettings::new(AudioApi::Null, None, format, latency_ms)
    }

    /// Un canal ou une paire est choisi (sinon : conversion de tous les canaux par le pilote).
    pub fn selects_channels(&self) -> bool {
        matches!(self.channel_count, 1 | 2)
    }

    /// Dernier canal du peripherique lu (1 = premier) quand des canaux sont choisis ; 0 sinon.
    pub fn last_channel(&self) -> usize {
        if self.selects_channels() {
            self.channel_offset + self.channel_count
        } else {
            0
        }
    }
}

impl Default for AudioInputSettings {
    fn default() -> Self {
        AudioInputSettings::new(AudioApi::WasapiShared, None, AudioFormat::STUDIO48, 20)
    }
}

/// Extraction des canaux choisis d'un bloc d'entree multicanal, sans allocation (thread de capture du pilote) : un canal seul est recopie sur
/// chaque canal livre (mono duplique a gauche et a droite), une paire part en stereo (moyennee si un seul canal est livre).
pub struct InputChannelMap;

impl InputChannelMap {
    /// Copie `frames` frames : `count` canaux (1 ou 2) a partir de `offset` dans un bloc de `device_channels` canaux, vers `output` de
    /// `output_channels` canaux.
    pub fn extract(
        device: &[f32],
        device_channels: usize,
        output: &mut [f32],
        output_channels: usize,
        frames: usize,
        offset: usize,
        count: usize,
    ) {
        for (src, dst) in device
            .chunks_exact(device_channels)
            .zip(output.chunks_exact_mut(output_channels))
            .take(frames)
        {
            if count <= 1 {
                dst.fill(src[offset]);
                continue;
            }
            let (l, r) = (src[offset], src[offset + 1]);
            if let [mono] = dst {
                *mono = 0.5 * (l + r);
                continue;
            }
            dst.fill(0.0);
            dst[0] = l;
            dst[1] = r;
        }
    }

    /// Ecriture d'une selection comme sur une console : « Canal 2 », « 3-4 », « tous les canaux ».
    pub fn label(offset: usize, count: usize) -> String {
        match count {
            1 => format!("Canal {}", offset + 1),
            2 => format!("{}-{}", offset + 1, offset + 2),
            _ => "tous les canaux".to_owned(),
        }
    }

    /// La selection dans une phrase : « le canal 2 », « les canaux 3-4 », « tous les canaux ».
    pub fn phrase(offset: usize, count: usize) -> String {
        match count {
            1 => format!("le canal {}", offset + 1),
            2 => format!("les canaux {}-{}", offset + 1, offset + 2),
            _ => "tous les canaux".to_owned(),
        }
    }
}
