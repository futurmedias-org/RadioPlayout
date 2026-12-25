//! Rend vivantes les scenes de grille, qui n'ont pas de code-behind, comme `GridScene.cs` dans l'outil de reference.

use std::{cell::RefCell, rc::Rc};

use radio_ui::{
    bindable,
    input::EventKind,
    model::{Data, ObservableList, ToValue},
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::Value,
};

/// Une ligne de la grille.
struct Row {
    rank: i32,
    name: String,
}

bindable!(Row { rank, name });

/// Le `Tag` d'un element : un mot et un nombre.
fn tag_of(tree: &Tree, id: ElementId) -> Option<(String, usize)> {
    let tag = tree.value(id, p::TAG).display();
    let (word, number) = tag.split_once(' ')?;
    Some((word.to_owned(), number.parse().ok()?))
}

fn new_row(rank: usize) -> Data {
    Data::new(Rc::new(Row {
        rank: rank as i32,
        name: format!("Ligne {rank}"),
    }))
}

fn rank_of(row: &Value) -> i64 {
    row.as_data().unwrap().member("Rank").as_ref().and_then(Value::as_int).unwrap()
}

/// Ce que la grille montre, a ecrire dans le « Journal » avant chaque comparaison.
pub fn attach(tree: &mut Tree) -> Option<impl Fn(&mut Tree) + 'static> {
    let mut elements = vec![tree.root().unwrap()];
    let mut index = 0;
    while let Some(id) = elements.get(index).copied() {
        elements.extend(tree.element(id).logical_children.iter().copied());
        index += 1;
    }
    let (grid, count) = elements
        .iter()
        .find_map(|id| Some((*id, tag_of(tree, *id).filter(|(word, _)| word == "lignes")?.1)))?;
    let journal = elements
        .iter()
        .copied()
        .find(|id| tree.element(*id).name.as_deref() == Some("Journal"))
        .unwrap();
    let rows: Rc<ObservableList<Data>> = Rc::new(ObservableList::new());
    rows.replace_all((0..count).map(new_row));
    let show = move |tree: &mut Tree, rows: &ObservableList<Data>| {
        tree.set_value(grid, p::GRID_ITEMS_SOURCE, Source::Value(rows.to_value()));
    };
    show(tree, &rows);
    let sorts = Rc::new(RefCell::new(String::new()));
    let written = sorts.clone();
    tree.on(grid, EventKind::Sorting, move |tree, _, event| {
        let column = event.data.as_element().unwrap();
        *written.borrow_mut() += &format!(" tri {}", tree.value(column, p::COLUMN_TAG).display());
        event.handled = true;
    });
    for button in elements {
        let Some((word, number)) = tag_of(tree, button).filter(|(word, _)| word != "lignes") else {
            continue;
        };
        let rows = rows.clone();
        tree.on(button, EventKind::Click, move |tree, _, _| match &*word {
            "retire" => {
                rows.remove(number);
                show(tree, &rows);
            }
            "ajoute" => {
                rows.insert(number, new_row(rows.len() + 100));
                show(tree, &rows);
            }
            "montre" => tree.scroll_to_item(grid, number),
            _ => tree.select_index(grid, Some(number)),
        });
    }
    Some(move |tree: &mut Tree| {
        let mut chosen: Vec<i64> = tree.selected_items(grid).iter().map(rank_of).collect();
        chosen.sort_unstable();
        let chosen: Vec<String> = chosen.iter().map(i64::to_string).collect();
        let mut columns = tree.grid_columns(grid);
        columns.sort_by_key(|column| tree.column_display_index(*column));
        let order: Vec<String> = columns.iter().map(|column| tree.value(*column, p::COLUMN_TAG).display()).collect();
        let hundredths = |width: f64| (width * 100.0).round() / 100.0;
        let widths: Vec<String> = columns
            .iter()
            .map(|column| hundredths(tree.column_actual_width(*column)).to_string())
            .collect();
        let item = tree.value(grid, p::GRID_SELECTED_ITEM);
        let current = if item.is_null() {
            String::new()
        } else {
            rank_of(&item).to_string()
        };
        let text = format!(
            "{}\ncourant {current} en {}, colonnes {}\n{}\n{}",
            chosen.join(","),
            tree.value(grid, p::GRID_SELECTED_INDEX).as_int().unwrap_or(-1),
            order.join(","),
            widths.join(" "),
            sorts.borrow()
        );
        tree.set_value(journal, p::TEXT, Source::Value(Value::text(&text)));
    })
}
