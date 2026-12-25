//! Ecran Médiathèque et sa fenetre « Déplacer vers… ».

mod media_library_screen_view_model;
mod move_target_picker_view_model;

pub use media_library_screen_view_model::{LibrarySidePane, MediaLibraryScreenViewModel, closing_checks_detail};
pub use move_target_picker_view_model::{FILE_SENTENCE, MoveGesture, MoveTargetPickerViewModel, MoveTargetRow};
