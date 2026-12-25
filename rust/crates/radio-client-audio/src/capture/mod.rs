mod naudio_input_backend;

#[cfg(test)]
pub(crate) use naudio_input_backend::CapturePipeline;
pub use naudio_input_backend::{NAudioInputBackend, WasapiInput};
