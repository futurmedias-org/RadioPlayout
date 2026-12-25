//! Portage de `tests/Radio.Tests/Recording` : prise de son sur l'entree logicielle, traitement de voix, fichiers WAV ; et le montage des
//! extraits (`HookRendererTests`).

#[path = "../common/alloc_counter.rs"]
mod alloc_counter;
#[macro_use]
#[path = "../common/mod.rs"]
mod common;

mod hook_renderer;
mod null_audio_input_backend;
mod voice_processor;
mod voice_recorder;
mod wav_writer;
