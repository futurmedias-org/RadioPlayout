//! Cerveau de l'automation : playlist, moteur AUTO / ASSIST / LIVE, cartwall, actions, voice tracks, consoles a distance. Portage de
//! `src/Shared/Radio.Automation` (C#), decision pour decision.
//!
//! # Qui possede quoi
//!
//! - [`Playlist`] : la liste partagee entre le moteur, l'ecran et le reseau. Une ligne est une valeur [`PlaylistEntry`] tenue par une reference
//!   partagee [`EntryRef`] : en C# la meme instance circulait partout, ici on clone la reference et on lit une copie avec
//!   [`EntryRef::snapshot`]. Le verrou de la playlist n'est pas reentrant : ne rien appeler d'elle depuis `with` ou `mutate`.
//! - [`AutomationEngine`] : une boucle sur son propre thread possede toutes les decisions. Les commandes publiques sont mises en file et reviennent
//!   tout de suite. Les evenements sont leves sur cette boucle, hors verrou : un abonne peut lire le moteur et lui parler, mais pas l'arreter
//!   depuis la (l'arret attend la boucle).
//! - [`cartwall::CartwallEngine`] : sa propre boucle, ses propres players.
//! - [`actions::ActionEngine`] : des taches tokio (il attend des reponses du serveur et de l'exterieur). C'est le seul module async.
//! - [`remote`] : des threads, un par connexion a une console.
//!
//! Le moteur audio reste partage ([`radio_audio::AudioEngine`]) : chaque moteur prend ses players et les lui rend quand on le laisse tomber.
//!
//! # Temps
//!
//! Tout instant passe par une [`Clock`] : [`SystemClock`] en service, [`ManualClock`] pour rejouer une heure. Les durees sont des
//! [`radio_audio::TimeSpan`] (100 ns, comme .NET) et les instants des [`radio_contracts::DateTime`] ; [`DateTimeSpans`] fait le lien entre les deux.
//!
//! # Appels exterieurs
//!
//! Le moteur demande un bouche-trou ([`GapFiller`]) ou execute une commande ([`CommandRunner`]) sur un thread a part : ces fonctions peuvent
//! bloquer. Depuis un serveur async, y passer par `Handle::block_on`.

pub mod actions;
pub mod air_time;
pub mod auto_transport_lock;
mod automation_engine;
mod automation_json;
pub mod backtiming;
pub mod cartwall;
mod clock;
mod event;
pub mod mix_transition;
pub mod playlist_dto_mapping;
pub mod playlist_edit_rules;
mod playlist_model;
pub mod playlist_retention;
pub mod remote;
mod sync;
pub mod voice_tracking;

pub use automation_engine::*;
pub use clock::{Clock, DateTimeSpans, ManualClock, SystemClock};
pub use event::{Event, Subscription};
pub use playlist_model::*;
