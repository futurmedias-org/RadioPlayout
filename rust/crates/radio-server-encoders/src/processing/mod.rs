//! Processeur externe Stereo Tool (ADR-0041) : routeur de signal, superviseur du processus, mesure de sa latence.

mod fft;
mod frame_history;
pub mod latency_calibrator;
pub mod latency_estimator;
mod processor_link;
mod signal_router;
mod stereo_tool_engine;
mod stereo_tool_process;
pub mod sts_validator;

#[cfg(any(test, feature = "testing"))]
pub use fft::{next_pow2, transform};
pub use latency_calibrator::{CalibrationOutcome, LatencyCalibrationOptions, LatencyCalibrationResult, LatencyCalibrationSignal};
pub use latency_estimator::LatencyEstimate;
pub use processor_link::{ProcessorLink, TickClock};
pub use signal_router::{LatencyWindow, OutputState, RouterOutput, SignalRouter, SignalRouterOptions, SignalRouterSnapshot};
pub use stereo_tool_engine::{
    StereoToolEngine, StereoToolEngineOptions, StereoToolEngineStatus, StereoToolFactory, StereoToolIncident, StereoToolLatencyMeasured,
};
pub use stereo_tool_process::{StereoToolInstance, StereoToolLaunch, StereoToolProcess};
pub use sts_validator::StsCheck;
