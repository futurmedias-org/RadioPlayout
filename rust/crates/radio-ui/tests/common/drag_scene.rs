//! Rend vivantes les scenes de glisser-deposer, qui n'ont pas de code-behind, comme `DragScene.cs` dans l'outil de reference.

use std::{cell::Cell, rc::Rc};

use radio_ui::{
    input::{DragData, DragEffects, Event, EventKind, Modifiers, PointerButton},
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::Value,
};

const FORMAT: &str = "radio/essai";

fn effects(number: u32) -> DragEffects {
    [DragEffects::COPY, DragEffects::MOVE, DragEffects::LINK]
        .into_iter()
        .enumerate()
        .filter(|(bit, _)| number & (1 << bit) != 0)
        .fold(DragEffects::NONE, |all, (_, effect)| all | effect)
}

fn number(effects: DragEffects) -> u32 {
    let all = [(DragEffects::COPY, 1), (DragEffects::MOVE, 2), (DragEffects::LINK, 4)];
    all.into_iter()
        .filter(|(effect, _)| effects.contains(*effect))
        .map(|(_, bit)| bit)
        .sum()
}

fn modifiers(modifiers: Modifiers) -> u32 {
    let all = [
        (Modifiers::ALT, 1),
        (Modifiers::CONTROL, 2),
        (Modifiers::SHIFT, 4),
        (Modifiers::META, 8),
    ];
    all.into_iter()
        .filter(|(one, _)| modifiers.contains(*one))
        .map(|(_, bit)| bit)
        .sum()
}

fn write(tree: &mut Tree, journal: ElementId, line: &str) {
    let text = format!("{}\n{line}", tree.value(journal, p::TEXT).display());
    let lines: Vec<&str> = text.trim_matches('\n').split('\n').collect();
    let text = lines[lines.len().saturating_sub(12)..].join("\n");
    tree.set_value(journal, p::TEXT, Source::Value(Value::text(&text)));
}

/// Pose les gestionnaires des elements dont le `Tag` dit `source n` ou `cible n`.
pub fn attach(tree: &mut Tree) {
    let root = tree.root().unwrap();
    let mut elements = vec![root];
    let mut index = 0;
    while let Some(id) = elements.get(index).copied() {
        elements.extend(tree.element(id).logical_children.iter().copied());
        index += 1;
    }
    let is_journal = |id: &&ElementId| tree.element(**id).name.as_deref() == Some("Journal");
    let Some(journal) = elements.iter().find(is_journal).copied() else {
        return;
    };
    for id in elements {
        let tag = tree.value(id, p::TAG).display();
        let mut words = tag.split(' ');
        let kind = words.next().map(str::to_owned);
        let accepted = words.next().map(|word| effects(word.parse().unwrap()));
        match kind.as_deref() {
            Some("source") => source(tree, id, journal, accepted.unwrap()),
            Some("cible") => target(tree, id, journal, accepted),
            _ => {}
        }
    }
}

fn source(tree: &mut Tree, id: ElementId, journal: ElementId, allowed: DragEffects) {
    let is_dragging = Rc::new(Cell::new(false));
    tree.on(id, EventKind::PointerMoved, move |tree, id, event| {
        if !event.is_down(PointerButton::Left) || is_dragging.replace(true) {
            return;
        }
        let name = tree.element(id).name.clone().unwrap();
        let is_dragging = is_dragging.clone();
        tree.start_drag(DragData::new().with(FORMAT, Value::text(&name)), allowed, move |tree, effect| {
            is_dragging.set(false);
            write(tree, journal, &format!("fini {}", number(effect)));
        });
    });
}

fn target(tree: &mut Tree, id: ElementId, journal: ElementId, accepted: Option<DragEffects>) {
    let kinds = [
        (EventKind::DragEnter, "entre"),
        (EventKind::DragOver, "passe"),
        (EventKind::DragLeave, "sort"),
        (EventKind::Drop, "depose"),
    ];
    for (kind, name) in kinds {
        tree.on(id, kind, move |tree, id, event: &mut Event| {
            let at = event.position_in(tree, id);
            let data = event
                .drag
                .as_ref()
                .and_then(|data| data.get(FORMAT))
                .map(Value::display)
                .unwrap_or_default();
            let own = tree.element(id).name.clone().unwrap();
            let line = format!(
                "{name} {own} {},{} {data} {} {}",
                at.x,
                at.y,
                number(event.effects),
                modifiers(event.modifiers)
            );
            write(tree, journal, &line);
            if let Some(accepted) = accepted {
                event.effects = accepted;
                event.handled = true;
            }
        });
    }
}
