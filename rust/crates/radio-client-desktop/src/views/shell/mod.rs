//! La coquille : fenetres, clavier, dialogues, bandeaux, glisser a la souris.

pub mod desk;
pub mod key_router;
mod layers;
pub mod list_row_drag;
pub mod placement;
mod shell_view;
pub mod station_strip;
pub mod window_system;

pub(super) fn install(ui: &radio_ui::ui::Ui) {
    shell_view::install(ui);
    layers::install(ui);
}
