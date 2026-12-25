//! Poste de studio sans son interface : liaison au serveur, session, réglages, cache, magasins, écoute et enregistrement. Portage de `src/Client/Radio.Client.Core` (C#), un module par fichier.
//!
//! # Deux mondes
//!
//! L'interface est synchrone sur son thread ; le réseau vit sur les threads tokio de [`runtime`], cachés dans ce crate. Trois règles suffisent :
//!
//! - Une fonction `async` ne fait rien tant qu'elle n'est pas lancée : [`spawn`] depuis n'importe quel thread, puis un message vers l'interface quand elle a fini. [`block_on`] seulement
//!   pour une fermeture qui attend, et jamais depuis un abonné : il tourne déjà sur un thread du réseau.
//! - Les [`Event`](radio_automation::Event) et les [`Progress`] arrivent sur le thread qui travaille (réseau ou automation), hors verrou. L'abonné poste chez lui et revient tout de suite.
//! - Annuler, c'est lâcher le futur ou appeler [`Task::cancel`]. Lâcher une [`Task`] ne l'arrête pas.
//!
//! Le reste est synchrone comme en C# : réglages, thèmes, coffre, écoute ([`cue_auditioner`], [`mix_auditioner`]), prise de voix ([`voice_track_audio`]), lectures d'état des objets de liaison.
//!
//! # Qui possède quoi
//!
//! - [`SharedConfig`] : la configuration du poste, partagée par le renouvellement, le coffre, les certificats et les écrans. On la lit avec `read`, on la change avec `update` : ne garder
//!   aucune référence dedans, n'appeler rien du poste depuis ces fermetures. Seul `save` écrit `client.json`.
//! - [`ApiClient`](api::api_client::ApiClient) : une adresse, un compte, un jeton. Tenu par un `Arc` : la liaison et les magasins se le partagent, et un jeton renouvelé vaut aussitôt pour tous.
//! - [`TokenRenewer`](api::token_renewer::TokenRenewer), [`HttpStationLink`](api::http_station_link::HttpStationLink), [`StationSyncFeed`](api::station_sync_feed::StationSyncFeed),
//!   [`StationHostingMonitor`](api::station_hosting_monitor::StationHostingMonitor) et [`ClientSession`](client_session::ClientSession) tiennent chacun une tâche de fond. Les lâcher l'arrête ;
//!   `close` attend en plus qu'elle ait fini. Un abonné ne garde donc pas de `Arc` vers l'objet auquel il s'abonne : il ne se fermerait jamais.
//! - Ordre d'ouverture d'une antenne : liaison, session, abonnés, `start_web_socket`, `start` de la session, puis synchronisation et hébergement. Ordre de fermeture : `can_close`, session, le reste.
//!
//! # Session et antenne
//!
//! - Session expirée (`session_expired`) : les appels s'arrêtent d'eux-mêmes. Après une reconnexion le WebSocket repart seul ; l'écran rappelle `resume_server_link` pour la session.
//! - Antenne absente du serveur (`air_not_hosted`) : un état de la station, pas une panne. Le suivi de l'hébergement rebranche la session et la liaison données dans ses options dès que
//!   l'antenne revient.
//! - Une prise d'antenne qui échoue ou qu'on annule rend le verrou. La fermeture, elle, ne le rend pas (le serveur reprend à la fin du bail) : demander d'abord
//!   [`can_close`](client_session::ClientSession::can_close), et `release_air` s'il refuse.
//! - Un serveur plus ancien que le poste se reconnaît aux méthodes `supports_…`, `can_…` et `knows` des magasins : l'écran cache la fonction au lieu d'essayer.
//!
//! # Erreurs et secrets
//!
//! [`Error`] a une variante par type d'exception du C# que quelqu'un distingue ; son `Display` est le texte montré à l'opérateur. Les jetons, mots de passe et codes ne passent jamais par
//! `tracing`. Les objets de ce crate ont un `Debug` qui les tait, mais pas les messages du contrat (`LoginResponse`, `RememberedSession`…) ni l'adresse du WebSocket, qui contient le
//! jeton : ne jamais les écrire au journal.

pub mod aircheck_store;
pub mod api;
pub mod audio_api_policy;
pub mod cartwall_store;
pub mod client_config;
pub mod client_folders;
mod client_json;
pub mod client_session;
pub mod client_themes;
pub mod cue_auditioner;
pub mod cue_store;
pub mod demo_aircheck_store;
pub mod demo_user_admin_store;
mod error;
mod files;
pub mod generation_tracking;
mod journal;
pub mod listen_volume;
pub mod live_microphone;
pub mod local_media_cache;
pub mod log_edit_outcome;
pub mod log_removal_outcome;
pub mod log_store;
pub mod media_store;
pub mod mix_auditioner;
pub mod offline_as_run_queue;
pub mod runtime;
pub mod sequence_delete_outcome;
pub mod session_keeper;
pub mod session_vault;
pub mod settings;
mod shared_work;
pub mod station_link;
pub mod station_ordering;
pub mod user_admin_store;
pub mod voice_track_audio;
pub mod voice_track_store;
pub mod voice_track_studio;
pub mod wav_peak_reader;

pub use client_config::{ClientConfig, SharedConfig};
pub use error::*;
pub use runtime::{Progress, Task, block_on, spawn};
pub use voice_track_audio::StudioVoiceTrackAudio;
