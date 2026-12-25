//! Telecommandes et consoles de studio.

mod console_framing;
pub mod console_labels;
mod console_learning;
mod console_mapping;
mod console_message;
mod dhd_rm2200d_device;
mod remote_control;

pub use console_framing::{ConsoleFrame, ConsoleFrameReader, ConsoleFraming, console_hex};
pub use console_learning::{
    ChannelField, ConsoleEdge, ConsoleMatcher, ConsoleSignature, ConsoleTrigger, LearnPhase, LearnSession, channel_inference,
};
pub use console_mapping::{
    ConsoleActionKind, ConsoleDriver, ConsoleMapping, ConsoleMappingFile, ConsoleReleaseAction, ConsoleRule, ConsoleRuleMode,
    ConsoleTriggerKind,
};
pub use console_message::{ConsoleFaderState, ConsoleFaderValue, ConsoleKey, ConsoleMessage, ConsoleMeters};
pub use dhd_rm2200d_device::{
    ConsoleCaptureLog, ConsoleDiscovery, ConsoleLink, ConsoleLinkState, ConsoleLinkStatus, DhdBeacon, DhdRm2200dDevice, DhdRm2200dOptions,
    ReconnectBackoff,
};
pub use remote_control::{RemoteControlDevice, SerialGpioDevice};
