//! Les ecrans Antenne et Cartoucheur.

mod antenne_screen;
mod cartwall;
mod pickers;

use radio_ui::{input::Event, ui::Ui};

use crate::views::MEDIA_ROWS;

pub(super) fn install(ui: &Ui) {
    antenne_screen::install(ui);
    cartwall::install(ui);
    pickers::install(ui);
}

/// Elements de la mediatheque qu'un glisser apporte.
fn dragged_media(event: &Event) -> Option<Vec<i64>> {
    let rows = event.drag.as_ref()?.get(MEDIA_ROWS)?;
    let rows = rows.as_text()?;
    Some(
        rows.split(',')
            .filter_map(|id| id.trim().parse().ok())
            .filter(|id| *id > 0)
            .collect(),
    )
}
