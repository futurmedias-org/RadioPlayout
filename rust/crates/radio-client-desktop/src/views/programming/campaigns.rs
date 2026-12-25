//! Campagnes : un clic sur une case reserve ou libere, Maj+clic ajoute un passage.

use radio_client_presentation::{programming::CampaignPageViewModel, view_models::CampaignCellViewModel};
use radio_ui::{
    input::{Modifiers, PointerButton},
    model::ToValue,
    ui::Ui,
    value::Value,
};

use crate::views::model;

pub(super) fn install(ui: &Ui) {
    ui.set_handler("CampaignsPage.OnCellPressed", |tree, id, event| {
        let page = tree.visual_ancestors(id).find_map(|id| model::<CampaignPageViewModel>(tree, id));
        let Some((cell, page)) = model::<CampaignCellViewModel>(tree, id).zip(page) else {
            return;
        };
        if !event.is_down(PointerButton::Left) {
            return;
        }
        let campaign = &page.campaign;
        let command = if event.modifiers.contains(Modifiers::SHIFT) {
            &campaign.add_pass_command
        } else {
            &campaign.toggle_cell_command
        };
        command.execute(&cell.to_value());
        event.handled = true;
    });
    ui.set_handler("CampaignsPage.OnReportScrimPressed", |tree, id, _| {
        if let Some(page) = model::<CampaignPageViewModel>(tree, id) {
            page.close_report_command.execute(&Value::Null);
        }
    });
}
