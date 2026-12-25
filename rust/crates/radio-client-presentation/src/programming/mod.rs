//! L'ecran Programmation : la journee (LOG), les editeurs qui la preparent, et les voix a enregistrer a l'avance.
//!
//! [`ProgrammingScreenViewModel`] montre les onglets, et porte ce qui leur est commun : modifications non enregistrees, synchronisation avec les autres postes,
//! touches, dialogue « Régénérer… ». Il s'enregistre par `ScreenModules::default().with("programmation", ProgrammingScreenViewModel::new)`.
//!
//! # Ajouter un onglet
//!
//! Grille, Horloges, Séquences, Règles et Campagnes sont des [`ProgrammingPage`]. [`pages::create`] est le seul endroit a modifier : il construit les pages d'un
//! compte qui programme et les relie entre elles (une horloge enregistree rafraichit la grille…). L'ecran ne connait d'elles que ce trait ; un onglet sans page
//! s'ouvre vide. Il fait pour chacune :
//!
//! - `shown` a chaque ouverture : la page se lit elle-meme la premiere fois, et sait ensuite dire `is_loaded` ;
//! - la pastille « ● », la phrase « Non enregistré : … » et la confirmation avant de fermer, d'apres `unsaved_part`. L'ecran suit seul les proprietes que cette
//!   methode lit : rien a prevenir ;
//! - `reload` quand ses donnees changent ailleurs (table [`tab_domains`]) : tout de suite si elle est affichee, a son ouverture sinon, et jamais tant qu'elle garde des
//!   modifications — le bandeau « Modifié ailleurs » propose alors `discard_edits` puis `reload` ;
//! - `handle_key` pour ses touches, apres celles de l'ecran (Alt+1 a Alt+7, Ctrl+Page, F1, dialogue Générer).
//!
//! Les vues lisent une page par le nom de son onglet : `GridPage`, `Clocks`, `Sequences`, `Rules`, `CampaignPage` rendent son [`data`](ProgrammingPage::data).
//! Aller d'une page a un autre onglet passe par [`PageSite::select_tab`].
//!
//! # Voice track
//!
//! L'enregistreur est un autre ecran. A son `attached`, il se donne par [`ProgrammingScreenViewModel::set_voice_recorder`] ; sans lui, « Enregistrer » et les menus
//! « Voice track… » sont grises. [`LogVoiceTrackFactory`] pose une prise validee dans le LOG.
//!
//! # Mediatheque
//!
//! La fiche demandee depuis le volet du LOG sort par `media_sheet_requested` ; l'ecran Médiathèque s'y abonne.

mod campaign_page_view_model;
mod grid_page_view_model;
mod log_add_picker_view_model;
mod log_page_view_model;
mod log_voice_track_factory;
mod page;
pub mod pages;
mod programming_screen_view_model;
mod programming_tab;
mod voice_track_chain;
mod voice_track_page_view_model;

pub use campaign_page_view_model::{CampaignListItem, CampaignPageViewModel, CampaignStatus};
pub use grid_page_view_model::{ExceptionHourChoice, GridDayHeader, GridIssue, GridPageViewModel, place};
pub use log_add_picker_view_model::LogAddPickerViewModel;
pub use log_page_view_model::{LogHourRow, LogLineRow, LogPageViewModel, LogRow, LogScreenRow};
pub use log_voice_track_factory::{LogVoiceTrackFactory, OverlayDeposit, context_entry};
pub use page::{PageKey, PageSite, ProgrammingPage, press};
pub use programming_screen_view_model::{LogVoiceRecorder, ProgrammingOptions, ProgrammingScreenViewModel, tab_domains};
pub use programming_tab::{ProgrammingTab, ProgrammingTabItem};
pub use voice_track_chain::VoiceTrackChain;
pub use voice_track_page_view_model::{
    SlotRecorder, VoiceRecordingTarget, VoiceSlotRecording, VoiceTrackDayRow, VoiceTrackHourRow, VoiceTrackItemRow, VoiceTrackPageOptions,
    VoiceTrackPageViewModel, VoiceTrackPeriod, VoiceTrackRow,
};
