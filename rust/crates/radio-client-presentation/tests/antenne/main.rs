//! L'antenne : fenetre, decks, playlist, droits, micro, fin d'heure, liaison au serveur et studio local.

#[path = "../post/harness.rs"]
mod harness;

mod air_mode_segment;
mod antenne_drop_order;
mod antenne_edit_guard;
mod antenne_live_edit;
mod antenne_microphone;
mod antenne_screen;
mod auto_transport_lock;
mod deck;
mod desk_features;
mod hour_end;
mod live_microphone;
mod live_station_binder;
mod local_air_guard;
mod main_view_model;
mod media_drop;
mod playlist_cleanup;
mod reload_loaded_hour;
mod screen_groups;
mod support;
