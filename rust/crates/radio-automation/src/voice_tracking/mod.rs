//! Voix enregistrees par l'animateur : entre deux elements (voice track) ou pendant un element (voix posee).

mod playlist_voice_track_extensions;
mod voice_over_session;
pub mod voice_overlay_planner;
mod voice_track_contracts;
pub mod voice_track_planner;
mod voice_track_session;

pub use playlist_voice_track_extensions::{insert_voice_track, insert_voice_track_before};
pub use voice_over_session::{VoiceOver, VoiceOverSession};
pub use voice_overlay_planner::{VoiceOverlayPlanResult, VoiceOverlaySound};
pub use voice_track_contracts::{
    RecordingResult, VoiceMonitorDuck, VoiceTrack, VoiceTrackAudio, VoiceTrackOptions, VoiceTrackPlanResult, VoiceTrackRecorder,
    VoiceTrackState, VoiceTrackTimeline,
};
pub use voice_track_session::VoiceTrackSession;
