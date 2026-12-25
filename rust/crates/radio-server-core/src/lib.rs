//! Coeur du serveur : portage de `src/Server/Radio.Server.Core`, un module par fichier C#.
//!
//! - Mediatheque : [`MediaLibraryService`], [`MediaCueService`], [`MediaUploadService`], [`MediaDeletionService`], [`CartwallService`].
//! - Antenne : [`AirLockService`] (qui tient l'antenne), [`DurableWriter`] (as-run et journal, qui survivent a une base absente), [`PlaylistStore`]
//!   (playlist en memoire, copiee en base), [`StationPlayoutService`] (prise, reprise et rendu d'antenne).
//! - [`actions`] : evenements et actions d'antenne. [`health`] : silence, bouche-trous, sante, systemd. [`secours`] : flux de secours.
//! - [`administration`] : stations, categories, dossiers et racines de scan. [`security`] : secrets chiffres en base.
//! - [`alerts`] : alertes Discord. [`airchecks`] : copie des piges sur S3. [`updates`] : miroir des mises a jour des postes.
//! - [`encoders`] : sorties, auditeurs, Icecast de la maison, Stereo Tool. [`reporting`] : journal et releves de droits.
//! - [`migration`] : reprise d'une base mAirList. [`scheduling`] et [`voice_tracking`] : programmation et voix.
//!
//! `tests/reference` et les fichiers de `tests/golden`, ecrits par le projet C# (`rust/tools/reference-server-core`), verifient l'egalite.
//!
//! # Regles pour les appelants
//!
//! - **Erreurs.** [`CoreError`] garde la nature de l'exception C#, dont l'API tire son code HTTP ; son texte se montre tel quel, sauf celui de
//!   [`CoreError::Db`] et de [`CoreError::Io`], a ecrire au journal. `Ok(None)` ou `Ok(false)` : la ligne demandee n'existe pas.
//! - **Demande abandonnee.** Un futur abandonne (client parti) ne laisse rien a moitie : une transaction est annulee, un envoi efface sa partie, une
//!   suppression commencee se termine seule.
//! - **Runtime.** Tout se cree et s'appelle dans un runtime tokio a plusieurs fils. `start` lance la tache de fond, `dispose` l'arrete et attend sa
//!   fin : a appeler avant de fermer la base. Pour [`DurableWriter`], c'est `dispose` qui ecrit les dernieres lignes.
//! - **Reglages.** Apres avoir ecrit les reglages S3 ou un webhook, l'API appelle [`airchecks::AircheckArchiveService::refresh`] ou
//!   [`alerts::AlertHub::refresh`] ; sinon (ligne de commande) ils sont relus sous 30 secondes.
//! - **Ce qui vient de la programmation.** [`DeletedItemsScheduler`] (suppression) est rempli par [`scheduling::SchedulingService`] ;
//!   [`migration::ScreenClocks`] (creneaux Ecran) aussi. [`LivePlaylist`] donne la playlist d'antenne ([`PlaylistStore::live_entries`]), `None` hors du
//!   serveur (ligne de commande).
//! - **Station.** Ordre de creation : [`DurableWriter`], [`StationPlayoutService`] (`start`), [`actions::StationActionsRunner`],
//!   [`encoders::StationEncoderRunner`] (Stereo Tool demarre entre sa creation et son `start`), securite d'antenne. Ordre d'arret : l'inverse, mais
//!   [`StationPlayoutService::prepare_shutdown`] et [`encoders::StationEncoderRunner::close_outputs`] d'abord (le flux de secours prend le relais), et le
//!   journal differe en dernier. Rien de ce que l'on branche sur le moteur ne doit garder un `Arc` du service.
//! - **Fil du moteur.** Un abonne de [`StationPlayoutService`] ou de son moteur rend la main tout de suite : pas de base, pas d'attente, pas de `stop`.
//! - **Secrets.** Cles S3, adresses de webhook et licences ne sortent ni au journal ni en JSON : les vues en donnent une forme masquee. Une sortie de
//!   diffusion porte son mot de passe dans `EncoderProfileDto` : l'API sert les formes a `password_set`.
//! - **`testing`** (fonctionnalite Cargo) : les membres « internal » de la version C#, pour les tests seulement.

pub mod actions;
pub mod administration;
mod air_lock_service;
pub mod airchecks;
pub mod alerts;
mod cartwall_service;
mod durable_writer;
pub mod encoders;
mod error;
pub mod grid_time;
pub mod health;
mod media_cue_service;
mod media_deletion_service;
mod media_library_service;
mod media_upload_service;
pub mod migration;
mod playlist_store;
pub mod reporting;
pub mod scheduling;
pub mod secours;
pub mod security;
mod station_playout_service;
mod support;
pub mod updates;
pub mod voice_tracking;

pub use air_lock_service::{AirLockService, LockRequest};
pub use cartwall_service::CartwallService;
pub use durable_writer::{DurableWriter, DurableWriterOptions, WriteOp};
pub use error::{CoreError, Result};
pub use media_cue_service::MediaCueService;
pub use media_deletion_service::{
    DeletedItems, DeletedItemsReport, DeletedItemsScheduler, DeletionAuthor, LivePlaylist, LivePlaylistEntry, MediaDeletionService,
};
pub use media_library_service::{BeforeSecondaryInsert, CategoryAssignment, MediaLibraryService};
pub use media_upload_service::{MAX_FILE_NAME_LENGTH, MediaUploadService, choose_root, choose_target, sanitize_file_name};
pub use playlist_store::PlaylistStore;
pub use station_playout_service::{ListenerCount, ServerAirState, StationPlayoutOptions, StationPlayoutService};
