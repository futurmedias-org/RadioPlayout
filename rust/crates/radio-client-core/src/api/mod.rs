//! Client de l'API du serveur : REST, WebSocket, certificats, et les magasins qui passent par lui. Porte du dossier `Api/`.
//!
//! `transport`, `tls` et `web_socket` n'ont pas d'équivalent dans `src/` : ils tiennent lieu de `HttpClientHandler`, de `SslStream` et de `ClientWebSocket`.

pub mod api_aircheck_store;
pub mod api_client;
pub mod api_media_store;
pub mod api_stereo_tool_store;
pub mod api_stores;
pub mod api_user_admin_store;
pub mod http_station_link;
pub mod media_localizer;
pub mod server_certificate_policy;
pub mod station_hosting_monitor;
pub mod station_sync_feed;
mod tls;
pub mod token_renewer;
pub mod transport;
pub mod web_socket;
