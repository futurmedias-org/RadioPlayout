//! Codages des canaux ASIO, et depot du float du moteur dans les tampons du pilote (un par canal).

use radio_audio::AudioError;

/// Codages pris en charge ; NAudio refuse les autres.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ChannelKind {
    Int16,
    Int24,
    Int32,
    Float32,
}

impl ChannelKind {
    /// Codage annonce par le pilote (`ASIOSampleType`).
    pub fn of(code: i32) -> Result<Self, AudioError> {
        let name = match code {
            16 => return Ok(ChannelKind::Int16),
            17 => return Ok(ChannelKind::Int24),
            18 => return Ok(ChannelKind::Int32),
            19 => return Ok(ChannelKind::Float32),
            0 => "Int16MSB",
            1 => "Int24MSB",
            2 => "Int32MSB",
            3 => "Float32MSB",
            4 => "Float64MSB",
            8 => "Int32MSB16",
            9 => "Int32MSB18",
            10 => "Int32MSB20",
            11 => "Int32MSB24",
            20 => "Float64LSB",
            24 => "Int32LSB16",
            25 => "Int32LSB18",
            26 => "Int32LSB20",
            27 => "Int32LSB24",
            32 => "DSDInt8LSB1",
            33 => "DSDInt8MSB1",
            40 => "DSDInt8NER8",
            _ => "",
        };
        Err(AudioError::InvalidArgument(format!(
            "ASIO Buffer Type {name} is not yet supported."
        )))
    }

    pub fn bytes(self) -> usize {
        match self {
            ChannelKind::Int16 => 2,
            ChannelKind::Int24 => 3,
            ChannelKind::Int32 | ChannelKind::Float32 => 4,
        }
    }
}

/// Entier a la pleine echelle voulue ; un NaN donne le silence. Calcul en double : `Int32` va jusqu'au plus grand entier, contrairement a la
/// sortie WASAPI.
fn full_scale(value: f32, scale: f64) -> [u8; 4] {
    ((f64::from(value).clamp(-1.0, 1.0) * scale) as i32).to_le_bytes()
}

/// Depose un canal du bloc entrelace dans le tampon du pilote. Sans allocation (thread du pilote).
pub(crate) fn write_channel(kind: ChannelKind, interleaved: &[f32], channels: usize, channel: usize, target: &mut [u8]) {
    let samples = interleaved.iter().skip(channel).step_by(channels);
    let samples = samples.zip(target.chunks_exact_mut(kind.bytes()));
    match kind {
        ChannelKind::Float32 => samples.for_each(|(v, out)| out.copy_from_slice(&v.to_le_bytes())),
        ChannelKind::Int32 => samples.for_each(|(v, out)| out.copy_from_slice(&full_scale(*v, 2147483647.0))),
        ChannelKind::Int24 => samples.for_each(|(v, out)| out.copy_from_slice(&full_scale(*v, 8388607.0)[..3])),
        ChannelKind::Int16 => samples.for_each(|(v, out)| out.copy_from_slice(&full_scale(*v, 32767.0)[..2])),
    }
}
