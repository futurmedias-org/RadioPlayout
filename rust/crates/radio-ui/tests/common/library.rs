//! Code de l'ecran Mediatheque (`MediaLibraryScreenView.axaml.cs`) que les donnees de la session demandent : colonnes memorisees, tri, etat des lignes.

use radio_ui::{
    input::EventKind,
    media_columns::{self, ColumnLayout},
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    ui::Ui,
    value::Value,
};

fn member(value: &Value, path: &str) -> Value {
    path.split('.').fold(value.clone(), |value, name| {
        value.as_data().and_then(|data| data.member(name)).unwrap_or(Value::Null)
    })
}

pub fn install(ui: &Ui) {
    ui.set_code("MediaLibraryScreenView", |tree, view| {
        let grid = tree.find_name(view, "Grid").unwrap();
        tree.on(grid, EventKind::LoadingRow, |tree, _, event| {
            let row = event.data.as_element().unwrap();
            let item = tree.value(row, p::DATA_CONTEXT);
            for (class, name, marked) in [
                ("missing", "IsMissing", true),
                ("disabled", "IsDisabled", true),
                ("unanalyzed", "IsAnalyzed", false),
            ] {
                tree.set_class(row, class, member(&item, name) == Value::Bool(marked));
            }
        });
    });
    ui.set_ready_code("MediaLibraryScreenView", |tree, view| {
        let grid = tree.find_name(view, "Grid").unwrap();
        let screen = tree.value(view, p::DATA_CONTEXT);
        let Value::List(saved) = member(&screen, "Settings.Columns") else {
            return;
        };
        let layout = saved.iter().map(|column| ColumnLayout {
            key: member(column, "Key").as_text().unwrap().to_owned(),
            width: member(column, "Width").as_double().unwrap(),
        });
        media_columns::apply_layout(tree, grid, &layout.collect::<Vec<_>>());
        show_sort(tree, grid, &member(&screen, "Browser"));
    });
}

/// `UpdateSortGlyphs`.
fn show_sort(tree: &mut Tree, grid: ElementId, browser: &Value) {
    let key = member(browser, "SortKey");
    let arrow = if member(browser, "SortDescending") == Value::Bool(true) {
        "  ▼"
    } else {
        "  ▲"
    };
    for column in tree.grid_columns(grid) {
        if tree.value(column, p::COLUMN_TAG) == key {
            let title = tree.value(column, p::COLUMN_HEADER);
            let title = format!("{}{arrow}", title.as_text().unwrap());
            tree.set_value(column, p::COLUMN_HEADER, Source::Value(Value::text(&title)));
        }
    }
}
