//! Voice tracks cote serveur : porte du dossier `VoiceTracking` du coeur C#.

mod voice_track_schedule_service;
mod voice_track_service;

pub use voice_track_schedule_service::VoiceTrackScheduleService;
#[cfg(any(test, feature = "testing"))]
pub use voice_track_service::files::{read_wav_format, safe_segment};
pub use voice_track_service::{MAX_RECORDED_BY_LENGTH, VoiceTrackService, previous_audible, to_dto};
