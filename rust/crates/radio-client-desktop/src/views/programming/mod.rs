//! Ecran Programmation : ses onglets et leurs dialogues.

mod campaigns;
mod category_picker;
mod clocks;
mod grid;
mod log_drop;
mod log_page;
mod log_picker;
mod media_drag;
mod screen;
mod sequences;
mod voice_tracks;

use radio_ui::ui::Ui;

pub(super) fn install(ui: &Ui) {
    screen::install(ui);
    log_page::install(ui);
    log_picker::install(ui);
    voice_tracks::install(ui);
    grid::install(ui);
    clocks::install(ui);
    sequences::install(ui);
    category_picker::install(ui);
    campaigns::install(ui);
}
