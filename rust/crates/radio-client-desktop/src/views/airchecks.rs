//! Ecran Piges : la journee se charge a la premiere visite.

use radio_client_presentation::airchecks::AircheckScreenViewModel;
use radio_ui::ui::Ui;

use super::bound;

pub(super) fn install(ui: &Ui) {
    ui.set_code("AircheckScreenView", |tree, view| {
        bound::<AircheckScreenViewModel>(tree, view, |_, _, screen, _| screen.ensure_loaded());
    });
}
