//! Outils de test partages avec les crates qui s'appuient sur le moteur (automation, serveur). Feature `testing`, jamais en production.

use std::time::Duration;

use crate::audio_format::AudioFormat;
use crate::decoding::{AudioDecoder, AudioDecoderFactory};
use crate::error::AudioError;
use crate::time_span::TimeSpan;

/// Decodeur en memoire pour les tests : le "chemin" decrit le signal.
///
/// ```text
/// const:0.5:2000   -> 2000 frames a 0.5 sur tous les canaux
/// ramp:2000        -> valeur = index de frame / 1000000 (pour verifier la position)
/// silence:2000
/// slow:700:2000    -> l'ouverture bloque 700 ms (fichier lent : partage reseau), puis 2000 frames a 0.5
/// bad              -> echoue a l'ouverture (fichier corrompu)
/// badread:100      -> echoue apres 50 frames (corruption en cours de lecture)
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct SyntheticDecoderFactory;

impl SyntheticDecoderFactory {
    pub fn new() -> Self {
        SyntheticDecoderFactory
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Const(f32),
    Ramp,
    FailAfter,
}

struct Synthetic {
    format: AudioFormat,
    total: i64,
    kind: Kind,
    pos: i64,
}

impl AudioDecoderFactory for SyntheticDecoderFactory {
    fn supports(&self, _path: &str) -> bool {
        true
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        let parts: Vec<&str> = path.split(':').collect();
        let (kind, frames) = match parts[..] {
            ["const", value, frames] => (Kind::Const(number(path, value)?), frames),
            ["ramp", frames] => (Kind::Ramp, frames),
            ["silence", frames] => (Kind::Const(0.0), frames),
            ["slow", delay_ms, frames] => {
                std::thread::sleep(Duration::from_millis(number(path, delay_ms)?));
                (Kind::Const(0.5), frames)
            }
            ["badread", frames] => (Kind::FailAfter, frames),
            ["bad", ..] => return Err(AudioError::InvalidData("fichier corrompu (test)".to_owned())),
            _ => {
                return Err(AudioError::FileNotFound {
                    message: path.to_owned(),
                    path: path.to_owned(),
                });
            }
        };
        Ok(Box::new(Synthetic {
            format: target,
            total: number(path, frames)?,
            kind,
            pos: 0,
        }))
    }
}

fn number<T: std::str::FromStr>(path: &str, text: &str) -> Result<T, AudioError> {
    text.parse()
        .map_err(|_| AudioError::InvalidArgument(format!("Signal de test illisible : {path}")))
}

impl AudioDecoder for Synthetic {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn total_duration(&self) -> Option<TimeSpan> {
        Some(self.format.duration_from_frames(self.total))
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.pos = self.format.frames_from_duration(position);
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        let remaining = self.total - self.pos;
        if remaining <= 0 {
            return Ok(0);
        }
        if matches!(self.kind, Kind::FailAfter) && self.pos >= self.total / 2 {
            return Err(AudioError::InvalidData("corruption en cours de lecture (test)".to_owned()));
        }
        let n = frames.min(remaining as usize);
        for (index, frame) in (self.pos..).zip(interleaved.chunks_exact_mut(self.format.channels).take(n)) {
            frame.fill(match self.kind {
                Kind::Const(value) => value,
                Kind::Ramp => index as f32 / 1_000_000.0,
                Kind::FailAfter => 1.0,
            });
        }
        self.pos += n as i64;
        Ok(n)
    }
}
