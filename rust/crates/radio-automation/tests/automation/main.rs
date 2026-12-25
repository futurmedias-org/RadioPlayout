//! Tests portes de `tests/Radio.Tests/Automation`, un module par fichier C#. `automation_underrun`, `late_decode_error`, `playlist_identifier` et `resume_loop` n'en viennent pas :
//! ils couvrent des defauts du C# corriges ici. Les tests d'heures fixes en temps reel et le budget d'allocation ont leur propre binaire : ils ne tournent pas en parallele des autres.

#[macro_use]
#[path = "../common/mod.rs"]
mod common;

mod action_engine_tests;
mod action_list_tests;
mod air_time_tests;
mod auto_transport_lock_tests;
mod automation_beside_cartwall_tests;
mod automation_engine_tests;
mod automation_pause_tests;
mod automation_underrun_tests;
mod backtiming_tests;
mod cue_none_rules_tests;
mod engine_reopen_tests;
mod event_schedule_tests;
mod extended_cues_tests;
mod late_decode_error_tests;
mod mix_transition_tests;
mod playlist_edit_rules_tests;
mod playlist_entry_kinds_tests;
mod playlist_identifier_tests;
mod playlist_insert_hour_tests;
mod playlist_recycle_tests;
mod playlist_retention_tests;
mod remote;
mod resume_loop_tests;
mod voice_overlay_engine_tests;
mod voice_tracking;
