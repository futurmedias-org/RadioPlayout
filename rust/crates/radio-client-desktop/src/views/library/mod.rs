//! Ecran Médiathèque.

mod media_library;
mod move_picker;
mod sheet;

use radio_ui::ui::Ui;

pub(super) fn install(ui: &Ui) {
    media_library::install(ui);
    move_picker::install(ui);
    sheet::install(ui);
}
