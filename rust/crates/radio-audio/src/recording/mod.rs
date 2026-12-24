//! Prise de son : entrees audio, traitement de voix, ecriture WAV, enregistreur.

mod audio_input;
mod null_audio_input_backend;
mod voice_processor;
mod voice_recorder;
mod wav_writer;

pub use audio_input::{AudioCaptureCallback, AudioInput, AudioInputBackend, AudioInputDeviceInfo, AudioInputSettings, InputChannelMap};
pub use null_audio_input_backend::{AudioInputGenerator, NullAudioInputBackend};
pub use voice_processor::{VoiceProcessor, VoiceProcessorSettings};
pub use voice_recorder::{VoiceRecorder, VoiceRecorderOptions, VoiceRecordingResult};
pub use wav_writer::{WavSampleFormat, WavWriter};
