//! Lignes de la mediatheque lachees sur le LOG : un trait a la place visee, ou la raison du refus sur la ligne visee.

use std::rc::Rc;

use radio_client_presentation::{abstractions::start, programming::LogRow};
use radio_ui::{
    input::{DragEffects, Event, EventKind},
    model::FromValue,
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::Value,
};

use super::log_page::page_of;
use crate::views::{
    MEDIA_ROWS,
    shell::list_row_drag::{DropMarks, line_at, scroll_near_edges},
};

pub(super) fn attach(tree: &mut Tree, view: ElementId, days: ElementId) {
    tree.set_value(days, p::ALLOW_DROP, Source::Value(Value::Bool(true)));
    let marks = Rc::new(DropMarks::new(days));
    for kind in [EventKind::DragEnter, EventKind::DragOver] {
        let marks = marks.clone();
        tree.on(days, kind, move |tree, days, event| {
            let Some(page) = page_of(tree, view).filter(|_| is_media(event)) else {
                return;
            };
            event.handled = true;
            scroll_near_edges(tree, days, event.position);
            let target = line_at(tree, days, event.position);
            let refusal = page.drop_refusal(
                target.and_then(|(line, _)| row(tree, line)).as_ref(),
                target.is_some_and(|(_, after)| after),
            );
            event.effects = if refusal.is_none() { DragEffects::COPY } else { DragEffects::NONE };
            match (target, refusal) {
                (None, _) => marks.clear(tree),
                (Some(edge), None) => marks.show(tree, Some(edge)),
                (Some((line, _)), Some(reason)) => marks.refuse(tree, line, reason),
            }
        });
    }
    let left = marks.clone();
    tree.on(days, EventKind::DragLeave, move |tree, _, _| left.clear(tree));
    tree.on(days, EventKind::Drop, move |tree, days, event| {
        let Some(page) = page_of(tree, view).filter(|_| is_media(event)) else {
            return;
        };
        event.handled = true;
        let target = line_at(tree, days, event.position);
        marks.clear(tree);
        let ids = event
            .drag
            .as_ref()
            .and_then(|drag| drag.get(MEDIA_ROWS).cloned())
            .unwrap_or_default();
        let ids = ids.as_text().unwrap_or_default().split(',').filter_map(|id| id.parse().ok());
        let ids: Vec<i64> = ids.filter(|id| *id > 0).collect();
        if ids.is_empty() {
            return;
        }
        let row = target.and_then(|(line, _)| row(tree, line));
        let after = target.is_some_and(|(_, after)| after);
        start(async move { _ = page.drop_media(&ids, row.as_ref(), after).await });
    });
}

fn is_media(event: &Event) -> bool {
    event.drag.as_ref().is_some_and(|drag| drag.contains(MEDIA_ROWS))
}

fn row(tree: &Tree, line: ElementId) -> Option<LogRow> {
    LogRow::from_value(&tree.value(line, p::DATA_CONTEXT))
}
