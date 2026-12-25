//! Saisie de texte : portage de `TextBox`, de `TextPresenter`, de `UndoRedoHelper` et de `SelectableTextBlock`.
//!
//! Les positions (`CaretIndex`, `SelectionStart`, `SelectionEnd`) sont en octets, comme partout en Rust. `MaxLength` compte comme Avalonia, en unites
//! UTF-16.

use std::{collections::HashMap, rc::Rc, time::Duration};

use super::words::{is_end_of_word, is_start_of_word, next_word, previous_word};
use crate::{
    input::{Event, EventKind, FocusMethod, Gesture, Key, Modifiers, PointerButton, TimerId},
    layout::{plain_text, text_layout},
    reactive::Role,
    registry::{PropertyId, properties as p, types as t},
    text::{CaretHit, TextLayout},
    tree::{ElementId, Tree},
    value::{Method, Point, Rect, Value},
};

/// Caracteres tapes entre deux etats de l'historique, quand le texte ne change pas de lui-meme.
const CHARS_BEFORE_SNAPSHOT: u32 = 7;

/// Modificateur qui deplace le curseur de mot en mot.
const WORD: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::ALT
} else {
    Modifiers::CONTROL
};

/// Ce que `Entree` ecrit (`Environment.NewLine`).
const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

type Text = Option<Rc<str>>;

/// Etat d'un champ qui n'est pas une propriete.
#[derive(Debug, Default)]
struct Editor {
    /// Dernieres valeurs vues des proprietes.
    text: Text,
    caret: usize,
    start: usize,
    end: usize,
    /// Place du curseur dessine, et point d'ou partent les deplacements verticaux.
    hit: CaretHit,
    navigation: Point,
    /// Historique : le texte et le curseur, et l'etat ou l'on se trouve.
    states: Vec<(Text, usize)>,
    current: Option<usize>,
    changes: u32,
    has_snapshot: bool,
    is_undoing: bool,
    /// Mot d'ou part une selection commencee par un double clic.
    word: Option<usize>,
    /// Le champ a eu le focus : sa selection se voit.
    shows_selection: bool,
    is_caret_visible: bool,
    blinking: Option<TimerId>,
    /// Le texte est mis en lignes tel qu'il est : le curseur peut se montrer tout de suite.
    is_measured: bool,
    /// Fois ou il faudra montrer le curseur, une mise en page apres l'autre.
    reveals: u32,
    /// Place du curseur dans le texte que compose la methode de saisie.
    preedit_caret: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Editors {
    boxes: HashMap<ElementId, Editor>,
    /// Mot d'ou part la selection d'un `SelectableTextBlock`.
    words: HashMap<ElementId, usize>,
}

/// Ce qu'il faut dessiner d'un champ en plus de son texte, en positions du texte montre.
pub(crate) struct Editing {
    pub selection: Option<(usize, usize)>,
    pub caret: Option<CaretHit>,
}

fn matches(event: &Event, gestures: &[(Key, Modifiers)]) -> bool {
    let is_made = |(key, modifiers): &(Key, Modifiers)| Gesture::new(*key, *modifiers).matches(event.key, event.modifiers);
    gestures.iter().any(is_made)
}

/// Texte sans ce qu'un champ refuse (`SanitizeInputText`).
fn sanitized(text: &str, accepts_return: bool) -> String {
    let is_break = |c| matches!(c, '\n' | '\r' | '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let line = if accepts_return {
        text
    } else {
        text.split(is_break).next().unwrap_or_default()
    };
    line.replace('\u{7f}', "")
}

fn utf16_length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Debut d'un texte, long au plus de `length` unites UTF-16.
fn first_units(text: &str, length: usize) -> &str {
    let mut units = 0;
    let end = text.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > length
    });
    end.map_or(text, |(end, _)| &text[..end])
}

/// Position ramenee dans le texte, au bord d'un caractere et hors d'un saut de ligne double (`CoerceCaretIndex`).
fn coerced(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index += 1;
    }
    let is_inside_break = text[..index].ends_with('\r') && text[index..].starts_with('\n');
    index + usize::from(is_inside_break)
}

impl Editor {
    fn text(&self) -> Rc<str> {
        self.text.clone().unwrap_or_else(|| "".into())
    }

    fn selection(&self) -> (usize, usize) {
        (self.start.min(self.end), self.start.max(self.end))
    }

    /// `UndoRedoHelper.Snapshot`.
    fn snapshot(&mut self, limit: i64) {
        let state = (self.text.clone(), self.caret);
        // Deux etats qui ne different que par le curseur n'en font qu'un.
        if self
            .current
            .and_then(|current| self.states.get(current))
            .is_some_and(|old| old.0 == state.0)
        {
            return;
        }
        self.discard_redo();
        self.states.push(state);
        if limit >= 0 && self.states.len() as i64 > limit {
            self.states.remove(0);
        }
        self.current = self.states.len().checked_sub(1);
    }

    fn discard_redo(&mut self) {
        if let Some(current) = self.current {
            self.states.truncate(current + 1);
        }
    }

    fn forget_states(&mut self) {
        self.states.clear();
        self.current = None;
        self.changes = 0;
        self.has_snapshot = false;
    }
}

impl Tree {
    pub(super) fn add_editor(&mut self, id: ElementId) {
        self.behaviours.editors.boxes.insert(id, Editor::default());
        self.follow_later(id);
    }

    pub(super) fn forget_editor(&mut self, id: ElementId) {
        self.behaviours.editors.words.remove(&id);
        if let Some(timer) = self.behaviours.editors.boxes.remove(&id).and_then(|editor| editor.blinking) {
            self.cancel(timer);
        }
    }

    fn editor(&mut self, id: ElementId) -> &mut Editor {
        self.behaviours.editors.boxes.entry(id).or_default()
    }

    /// Partie du gabarit qui montre le texte d'un champ.
    fn presenter(&self, id: ElementId) -> Option<ElementId> {
        self.template_part(id, "PART_TextPresenter")
    }

    /// Champ dont une partie montre le texte.
    fn text_box_of(&self, presenter: ElementId) -> Option<ElementId> {
        self.element(presenter)
            .templated_parent
            .filter(|parent| self.is_a(*parent, t::TEXT_BOX))
    }

    fn is_password_box(&self, id: ElementId) -> bool {
        let mask = self.value(id, p::TEXT_BOX_PASSWORD_CHAR);
        mask.as_text().is_some_and(|mask| !mask.is_empty() && mask != "\0")
    }

    /// Mise en lignes du texte tel qu'il est maintenant, meme si la mise en page n'est pas refaite.
    fn editor_layout(&mut self, id: ElementId) -> Option<Rc<TextLayout>> {
        self.presenter(id).map(|presenter| text_layout(self, presenter))
    }

    /// Caractere qui remplace chaque unite du texte, dans un champ de mot de passe.
    fn mask(&self, id: ElementId) -> Option<char> {
        if self.bool(id, p::TEXT_BOX_REVEAL_PASSWORD) {
            return None;
        }
        let mask = self.value(id, p::TEXT_BOX_PASSWORD_CHAR);
        mask.as_text().and_then(|mask| mask.chars().next()).filter(|mask| *mask != '\0')
    }

    /// Position dans le texte montre d'une position du texte.
    fn shown_index(&self, id: ElementId, text: &str, index: usize) -> usize {
        match self.mask(id) {
            Some(mask) => utf16_length(&text[..index]) * mask.len_utf8(),
            None => index,
        }
    }

    fn shown_hit(&self, id: ElementId, text: &str, hit: CaretHit) -> CaretHit {
        CaretHit {
            index: self.shown_index(id, text, hit.index),
            ..hit
        }
    }

    /// Position du texte d'une position du texte montre.
    fn own_hit(&self, id: ElementId, text: &str, hit: CaretHit) -> CaretHit {
        match self.mask(id) {
            Some(mask) => CaretHit {
                index: first_units(text, hit.index / mask.len_utf8()).len(),
                ..hit
            },
            None => hit,
        }
    }

    /// Selection et curseur a dessiner.
    pub(crate) fn editing(&self, presenter: ElementId) -> Option<Editing> {
        if self.is_a(presenter, t::SELECTABLE_TEXT_BLOCK) {
            let (start, end) = self.selected_range(presenter);
            return Some(Editing {
                selection: (start != end).then_some((start, end)),
                caret: None,
            });
        }
        let id = self.text_box_of(presenter).filter(|_| self.is_a(presenter, t::TEXT_PRESENTER))?;
        let editor = self.behaviours.editors.boxes.get(&id)?;
        let text = editor.text();
        let (start, end) = self.selected_range(id);
        let shown = |index: usize| self.shown_index(id, &text, index.min(text.len()));
        let caret = match editor.preedit_caret {
            Some(caret) => CaretHit::at(shown(editor.caret) + caret),
            None => CaretHit {
                index: shown(editor.hit.index),
                ..editor.hit
            },
        };
        Some(Editing {
            selection: (editor.shows_selection && start != end).then(|| (shown(start), shown(end))),
            caret: (editor.is_caret_visible && start == end).then_some(caret),
        })
    }

    fn index_of(&self, id: ElementId, property: PropertyId) -> usize {
        let index = self.value(id, property).as_int().unwrap_or(0);
        usize::try_from(index).unwrap_or(0)
    }

    /// Debut et fin de la selection, dans l'ordre du texte.
    fn selected_range(&self, id: ElementId) -> (usize, usize) {
        let (start, end) = (self.index_of(id, p::SELECTION_START), self.index_of(id, p::SELECTION_END));
        (start.min(end), start.max(end))
    }

    /// Texte choisi dans un `TextBox` ou un `SelectableTextBlock`.
    pub fn selected_text(&self, id: ElementId) -> String {
        let text = plain_text(self, id);
        let (start, end) = self.selected_range(id);
        text.get(start..end).unwrap_or_default().to_owned()
    }

    /// Commandes que le menu contextuel d'un champ propose (`CanCut`, `CanCopy`, `CanPaste`).
    pub(crate) fn can_edit(&self, id: ElementId, method: Method) -> bool {
        let is_box = self.is_a(id, t::TEXT_BOX);
        let is_read_only = is_box && self.bool(id, p::IS_READ_ONLY);
        if method == Method::Paste {
            return !is_read_only;
        }
        let has_selection = !(is_box && self.is_password_box(id)) && !self.selected_text(id).is_empty();
        has_selection && (method == Method::Copy || !is_read_only)
    }

    /// Execute une methode d'un controle, qu'une vue emploie comme une commande.
    pub(crate) fn call_method(&mut self, id: ElementId, method: Method) {
        if self.get(id).is_none() {
            return;
        }
        let is_box = self.is_a(id, t::TEXT_BOX);
        match method {
            Method::LineUp | Method::LineDown => self.scroll_line(id, method == Method::LineUp),
            Method::Copy => self.copy(id),
            Method::SelectAll => self.select_all(id),
            Method::Cut if is_box => self.cut(id),
            Method::Paste if is_box => self.paste(id),
            Method::Clear if is_box => self.write_text(id, Some("".into())),
            Method::Undo if is_box => self.undo(id),
            Method::Redo if is_box => self.redo(id),
            _ => {}
        }
    }

    // --- Proprietes du champ, qui se suivent l'une l'autre. ---

    /// Relit les champs de texte, de nombre et de date dont une propriete a change de l'exterieur. Rend vrai si l'un d'eux a bouge.
    pub(super) fn follow_editors(&mut self) -> bool {
        let mut changed = false;
        for id in self.take_follow_queue() {
            if self.get(id).is_none() {
                continue;
            }
            if self.is_a(id, t::NUMERIC_UP_DOWN) {
                changed |= self.follow_number(id);
                continue;
            }
            if self.is_a(id, t::CALENDAR) || self.is_a(id, t::CALENDAR_DATE_PICKER) {
                changed |= self.follow_calendar(id);
                continue;
            }
            if self.is_a(id, t::DATA_GRID) {
                changed |= self.follow_data_grid(id);
                continue;
            }
            if !self.is_a(id, t::TEXT_BOX) || self.is_fresh(id, Role::Watch) {
                continue;
            }
            let (text, is_undo_enabled) = self.run(id, Role::Watch, |tree| {
                tree.selected_range(id);
                tree.index_of(id, p::CARET_INDEX);
                let text = match tree.value(id, p::TEXT) {
                    Value::Text(text) => Some(text),
                    _ => None,
                };
                (text, tree.bool(id, p::IS_UNDO_ENABLED))
            });
            if !is_undo_enabled {
                self.editor(id).forget_states();
            }
            if text != self.editor(id).text {
                changed = true;
                self.text_changed(id, text);
            }
            let text = self.editor(id).text();
            let caret = coerced(&text, self.index_of(id, p::CARET_INDEX));
            if caret != self.editor(id).caret {
                changed = true;
                self.set_index(id, p::CARET_INDEX, caret);
                self.caret_changed(id, caret);
            }
            let start = coerced(&text, self.index_of(id, p::SELECTION_START));
            if start != self.editor(id).start {
                changed = true;
                self.set_index(id, p::SELECTION_START, start);
                self.start_changed(id, start);
            }
            let end = coerced(&text, self.index_of(id, p::SELECTION_END));
            if end != self.editor(id).end {
                changed = true;
                self.set_index(id, p::SELECTION_END, end);
                self.end_changed(id, end);
            }
        }
        changed
    }

    fn set_index(&mut self, id: ElementId, property: PropertyId, index: usize) {
        self.set_current(id, property, Value::Int(index as i64));
    }

    /// Le texte vient de changer : l'etat d'avant entre dans l'historique, et les positions restent dans le texte.
    fn text_changed(&mut self, id: ElementId, text: Text) {
        if !self.editor(id).is_undoing {
            self.snapshot(id);
        }
        let editor = self.editor(id);
        let before = editor.text();
        editor.text = text;
        editor.is_measured = false;
        self.drop_preedit(id);
        let text = self.editor(id).text();
        let Editor { caret, start, end, .. } = *self.editor(id);
        // Les positions restent les memes en caracteres : un accent n'y compte pas double.
        let kept = |index: usize| coerced(&text, first_units(&text, utf16_length(&before[..coerced(&before, index)])).len());
        self.set_caret(id, kept(caret));
        self.set_start(id, kept(start));
        self.set_end(id, kept(end));
        // Une fois la frappe finie, comme Avalonia.
        self.post(move |tree| {
            if tree.get(id).is_some() {
                tree.raise(&mut Event::new(EventKind::TextChanged, id));
            }
        });
    }

    /// Change le texte depuis le champ, et l'ecrit dans le ViewModel.
    fn write_text(&mut self, id: ElementId, text: Text) {
        if self.editor(id).text == text {
            return;
        }
        let value = text.clone().map_or(Value::Null, Value::Text);
        self.set_current(id, p::TEXT, value);
        self.text_changed(id, text);
    }

    fn set_caret(&mut self, id: ElementId, index: usize) {
        if self.editor(id).caret != index {
            self.set_index(id, p::CARET_INDEX, index);
            self.caret_changed(id, index);
        }
    }

    fn set_start(&mut self, id: ElementId, index: usize) {
        if self.editor(id).start != index {
            self.set_index(id, p::SELECTION_START, index);
            self.start_changed(id, index);
        }
    }

    fn set_end(&mut self, id: ElementId, index: usize) {
        if self.editor(id).end != index {
            self.set_index(id, p::SELECTION_END, index);
            self.end_changed(id, index);
        }
    }

    fn caret_changed(&mut self, id: ElementId, index: usize) {
        let editor = self.editor(id);
        editor.caret = index;
        // Le dernier etat retient ou le curseur est parti.
        if let Some(current) = editor.current.filter(|current| current + 1 == editor.states.len())
            && editor.states[current].0 == editor.text
        {
            editor.states[current].1 = index;
        }
        self.set_start(id, index);
        self.set_end(id, index);
        if self.editor(id).hit.index != index {
            self.move_caret(id, index, false);
        }
        self.drop_preedit(id);
    }

    fn start_changed(&mut self, id: ElementId, index: usize) {
        let editor = self.editor(id);
        editor.start = index;
        editor.is_measured = false;
        if editor.end == index {
            self.set_caret(id, index);
        }
    }

    fn end_changed(&mut self, id: ElementId, index: usize) {
        let editor = self.editor(id);
        editor.end = index;
        editor.is_measured = false;
        if editor.start == index {
            self.set_caret(id, index);
        }
    }

    /// `TextBox.ClearSelection` : tout revient au debut de la selection.
    fn clear_selection(&mut self, id: ElementId) {
        let start = self.editor(id).start;
        self.set_caret(id, start);
        self.set_end(id, self.behaviours.editors.boxes[&id].start);
    }

    /// Choisit tout le texte.
    pub fn select_all(&mut self, id: ElementId) {
        let length = plain_text(self, id).len();
        if self.is_a(id, t::TEXT_BOX) {
            self.follow_editors();
            self.set_start(id, 0);
            self.set_end(id, length);
        } else {
            self.set_index(id, p::SELECTION_START, 0);
            self.set_index(id, p::SELECTION_END, length);
        }
    }

    // --- Curseur. ---

    /// Pose le curseur dessine (`TextPresenter.UpdateCaret`). Un curseur qui change de position se replace au debut de sa ligne plutot qu'au bout de la
    /// precedente, comme dans Avalonia, ou la propriete modifiee refait le deplacement.
    fn update_caret(&mut self, id: ElementId, hit: CaretHit) {
        let text = self.editor(id).text();
        let Some(layout) = self.editor_layout(id) else {
            self.editor(id).hit = hit;
            return;
        };
        let mut shown = self.shown_hit(id, &text, hit);
        let has_moved = self.editor(id).hit.index != hit.index;
        if has_moved {
            shown = layout.hit_index(shown.index, false);
        }
        let place = layout.caret(shown);
        let editor = self.editor(id);
        editor.hit = CaretHit {
            index: hit.index,
            is_trailing: shown.is_trailing,
        };
        editor.navigation = Point::new(place.x, place.y);
        self.show_caret_again(id);
        // Un curseur qui change de position previent deux fois, et le defilement de chaque fois compte.
        for _ in 0..=u32::from(has_moved) {
            self.reveal_caret(id);
        }
    }

    /// Fait defiler le champ pour montrer son curseur (`CaretChanged`) : tout de suite, ou apres la mise en page si le texte vient de changer.
    fn reveal_caret(&mut self, id: ElementId) -> bool {
        if !self.editor(id).is_measured {
            self.editor(id).reveals += 1;
            return false;
        }
        let presenter = self.presenter(id).filter(|presenter| self.is_effectively_visible(*presenter));
        let Some((presenter, area)) = presenter.zip(self.caret_bounds(id)) else {
            return false;
        };
        let mut event = Event::new(EventKind::RequestBringIntoView, presenter);
        event.area = Some(area);
        self.raise(&mut event)
    }

    /// `MoveCaretToTextPosition`.
    fn move_caret(&mut self, id: ElementId, index: usize, is_trailing: bool) {
        let text = self.editor(id).text();
        let index = index.min(text.len());
        let shown = self.shown_index(id, &text, index);
        let hit = match self.editor_layout(id) {
            Some(layout) => layout.hit_index(shown, is_trailing),
            None => CaretHit::at(shown),
        };
        self.update_caret(id, CaretHit { index, ..hit });
    }

    fn move_caret_to_point(&mut self, id: ElementId, point: Point) -> usize {
        let text = self.editor(id).text();
        if let Some(layout) = self.editor_layout(id) {
            let hit = self.own_hit(id, &text, layout.hit_point(point));
            self.update_caret(id, hit);
        }
        self.editor(id).hit.index
    }

    /// Place voisine du curseur : celle d'avant ou d'apres.
    fn neighbour(&mut self, id: ElementId, forward: bool) -> CaretHit {
        let text = self.editor(id).text();
        let hit = self.editor(id).hit;
        let Some(layout) = self.editor_layout(id) else { return hit };
        let shown = self.shown_index(id, &text, hit.index.min(text.len()));
        let next = if forward {
            layout.next(shown, self.shown_index(id, &text, text.len()))
        } else {
            layout.previous(shown)
        };
        self.own_hit(id, &text, next)
    }

    /// `MoveCaretVertical`. Le curseur vise toujours la meme colonne, meme apres une ligne plus courte.
    fn move_caret_vertically(&mut self, id: ElementId, down: bool) {
        let text = self.editor(id).text();
        let Some(layout) = self.editor_layout(id) else { return };
        let from = self.editor(id).navigation;
        let hit = self.shown_hit(id, &text, self.behaviours.editors.boxes[&id].hit);
        let Some(target) = layout.vertical_target(hit, from, down) else {
            return;
        };
        self.move_caret_to_point(id, target);
        self.editor(id).navigation.x = from.x;
        self.reveal_caret(id);
    }

    fn repaint_editor(&mut self, id: ElementId) {
        if let Some(presenter) = self.presenter(id) {
            self.invalidate(presenter, Role::Paint);
        }
    }

    /// Montre le curseur et relance son clignotement.
    fn show_caret_again(&mut self, id: ElementId) {
        self.repaint_editor(id);
        if self.focused() == Some(id) {
            self.start_blinking(id);
        }
    }

    fn start_blinking(&mut self, id: ElementId) {
        if let Some(timer) = self.editor(id).blinking.take() {
            self.cancel(timer);
        }
        self.editor(id).is_caret_visible = true;
        self.repaint_editor(id);
        let period = match self.value(id, p::CARET_BLINK_INTERVAL) {
            Value::Time(period) => period,
            _ => 0.5,
        };
        if period > 0.0 {
            let timer = self.every(Duration::from_secs_f64(period), move |tree| {
                if tree.get(id).is_some() {
                    let editor = tree.editor(id);
                    editor.is_caret_visible = !editor.is_caret_visible;
                    tree.repaint_editor(id);
                }
            });
            self.editor(id).blinking = Some(timer);
        }
    }

    fn hide_caret(&mut self, id: ElementId) {
        if let Some(timer) = self.editor(id).blinking.take() {
            self.cancel(timer);
        }
        self.editor(id).is_caret_visible = false;
        self.repaint_editor(id);
    }

    /// Trait du curseur dans le texte montre.
    fn caret_bounds(&mut self, id: ElementId) -> Option<Rect> {
        let text = self.editor(id).text();
        let layout = self.editor_layout(id)?;
        let editor = &self.behaviours.editors.boxes[&id];
        let hit = match editor.preedit_caret {
            Some(caret) => CaretHit::at(self.shown_index(id, &text, editor.caret) + caret),
            None => self.shown_hit(id, &text, editor.hit),
        };
        Some(layout.caret(hit))
    }

    /// Montre les curseurs qui attendaient la mise en page. Rend vrai s'il faut la refaire.
    pub(crate) fn reveal_carets(&mut self) -> bool {
        let mut waiting = Vec::new();
        for (id, editor) in &mut self.behaviours.editors.boxes {
            editor.is_measured = true;
            if editor.reveals > 0 {
                editor.reveals -= 1;
                waiting.push(*id);
            }
        }
        let mut changed = false;
        for id in waiting {
            changed |= self.reveal_caret(id) || self.editor(id).reveals > 0;
        }
        changed
    }

    // --- Historique. ---

    fn snapshot(&mut self, id: ElementId) {
        if self.bool(id, p::IS_UNDO_ENABLED) {
            let limit = self.value(id, p::UNDO_LIMIT).as_int().unwrap_or(10);
            let editor = self.editor(id);
            editor.snapshot(limit);
            editor.changes = 0;
            editor.has_snapshot = true;
        }
    }

    pub(super) fn undo(&mut self, id: ElementId) {
        if self.editor(id).current.is_some_and(|current| current > 0) {
            // L'etat present entre dans l'historique, pour que `Retablir` le rende.
            self.snapshot(id);
            self.restore(id, -1);
        }
    }

    pub(super) fn redo(&mut self, id: ElementId) {
        self.restore(id, 1);
    }

    fn restore(&mut self, id: ElementId, step: isize) {
        if !self.bool(id, p::IS_UNDO_ENABLED) {
            return;
        }
        let editor = self.editor(id);
        let next = editor.current.and_then(|current| current.checked_add_signed(step));
        let Some((next, (text, caret))) = next.and_then(|next| Some((next, editor.states.get(next)?.clone()))) else {
            return;
        };
        editor.current = Some(next);
        editor.is_undoing = true;
        self.write_text(id, text.clone());
        self.set_caret(id, coerced(text.as_deref().unwrap_or_default(), caret));
        self.clear_selection(id);
        self.editor(id).is_undoing = false;
    }

    // --- Modifications. ---

    /// `HandleTextInput`.
    fn insert_text(&mut self, id: ElementId, input: &str) {
        if self.bool(id, p::IS_READ_ONLY) {
            return;
        }
        let mut input = sanitized(input, self.bool(id, p::ACCEPTS_RETURN));
        if input.is_empty() {
            return;
        }
        let editor = self.editor(id);
        editor.changes += 1;
        if !editor.has_snapshot || editor.changes >= CHARS_BEFORE_SNAPSHOT {
            self.snapshot(id);
        }
        let old = self.editor(id).text();
        let (start, end) = self.editor(id).selection();
        let max_length = self.index_of(id, p::MAX_LENGTH);
        if max_length > 0 {
            let kept = utf16_length(&old) - utf16_length(&old[start..end]);
            input = first_units(&input, max_length.saturating_sub(kept)).to_owned();
        }
        if input.is_empty() {
            return;
        }
        let at = if start == end { self.editor(id).caret } else { start };
        let text = [&old[..at], &input, &old[at + end - start..]].concat();
        self.write_text(id, Some(text.into()));
        self.clear_selection(id);
        self.editor(id).discard_redo();
        self.move_caret(id, at + input.len(), false);
        self.set_caret(id, at + input.len());
    }

    /// Retire la selection. Rend faux si elle est vide.
    fn delete_selection(&mut self, id: ElementId) -> bool {
        if self.bool(id, p::IS_READ_ONLY) {
            return true;
        }
        let (start, end) = self.editor(id).selection();
        if start == end {
            self.set_caret(id, start);
            return false;
        }
        self.remove_text(id, start, end);
        self.move_caret(id, start, false);
        self.set_start(id, start);
        self.clear_selection(id);
        true
    }

    fn remove_text(&mut self, id: ElementId, start: usize, end: usize) {
        let text = self.editor(id).text();
        self.write_text(id, Some([&text[..start], &text[end..]].concat().into()));
    }

    fn copy(&mut self, id: ElementId) {
        let text = self.selected_text(id);
        if !text.is_empty() {
            self.clipboard().set_text(&text);
        }
    }

    fn cut(&mut self, id: ElementId) {
        let text = self.selected_text(id);
        if !text.is_empty() {
            self.snapshot(id);
            self.clipboard().set_text(&text);
            self.delete_selection(id);
        }
    }

    fn paste(&mut self, id: ElementId) {
        if let Some(text) = self.clipboard().text().filter(|text| !text.is_empty()) {
            self.snapshot(id);
            self.insert_text(id, &text);
        }
    }

    // --- Evenements d'un champ. ---

    pub(super) fn text_box_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::GotFocus => {
                let editor = self.editor(id);
                editor.shows_selection = true;
                let has_text = editor.text.as_ref().is_some_and(|text| !text.is_empty());
                if event.method == FocusMethod::Tab && has_text && !self.bool(id, p::ACCEPTS_RETURN) {
                    self.select_all(id);
                }
                self.start_blinking(id);
            }
            EventKind::LostFocus => {
                if !self.is_context_open(id) {
                    if self.bool(id, p::CLEAR_SELECTION_ON_LOST_FOCUS) {
                        self.clear_selection(id);
                    }
                    self.set_current(id, p::TEXT_BOX_REVEAL_PASSWORD, Value::Bool(false));
                }
                self.drop_preedit(id);
                self.hide_caret(id);
            }
            EventKind::TextInput => {
                let text = event.text.clone();
                self.drop_preedit(id);
                self.insert_text(id, &text);
                event.handled = true;
            }
            EventKind::KeyDown => self.text_key(id, event),
            EventKind::PointerPressed => self.text_pressed(id, event),
            EventKind::PointerMoved => self.text_dragged(id, event),
            EventKind::PointerReleased => self.text_released(id, event),
            _ => {}
        }
    }

    fn text_key(&mut self, id: ElementId, event: &mut Event) {
        if self.presenter(id).is_none() || self.editor(id).preedit_caret.is_some() {
            return;
        }
        const COMMAND: Modifiers = Modifiers::COMMAND;
        const SHIFT: Modifiers = Modifiers::SHIFT;
        const NONE: Modifiers = Modifiers::NONE;
        let is_password = self.is_password_box(id);
        let can_undo = self.bool(id, p::IS_UNDO_ENABLED);
        event.handled = true;
        if matches(event, &[(Key::A, COMMAND)]) {
            return self.select_all(id);
        } else if matches(event, &[(Key::C, COMMAND), (Key::Insert, Modifiers::CONTROL)]) {
            if !is_password {
                self.copy(id);
            }
            return;
        } else if matches(event, &[(Key::X, COMMAND)]) {
            if !is_password {
                self.cut(id);
            }
            return;
        } else if matches(event, &[(Key::V, COMMAND), (Key::Insert, SHIFT)]) {
            return self.paste(id);
        } else if can_undo && matches(event, &[(Key::Z, COMMAND)]) {
            return self.undo(id);
        } else if can_undo && matches(event, &[(Key::Y, COMMAND), (Key::Z, COMMAND | SHIFT)]) {
            return self.redo(id);
        }
        if matches!(event.key, Key::Home | Key::End) && [NONE, SHIFT, COMMAND, COMMAND | SHIFT].contains(&event.modifiers) {
            return self.move_to_edge(id, event);
        }
        if matches!(event.key, Key::PageUp | Key::PageDown) && [NONE, SHIFT].contains(&event.modifiers) {
            self.scroll_page(id, event);
            return self.clear_selection(id);
        }
        event.handled = self.edit_key(id, event, is_password);
    }

    /// `Debut` et `Fin` : bord de la ligne, ou du texte avec Ctrl.
    fn move_to_edge(&mut self, id: ElementId, event: &Event) {
        let is_selecting = event.modifiers.contains(Modifiers::SHIFT);
        let text = self.editor(id).text();
        let caret = self.editor(id).caret;
        if is_selecting {
            self.set_start(id, caret);
        }
        let (start, end) = if event.modifiers.contains(Modifiers::COMMAND) {
            (0, text.len())
        } else {
            let shown = self.shown_index(id, &text, caret);
            let bounds = self.editor_layout(id).map_or((0, 0), |layout| layout.line_bounds(shown));
            let own = |index| self.own_hit(id, &text, CaretHit::at(index)).index;
            (own(bounds.0), own(bounds.1))
        };
        if event.key == Key::Home {
            self.move_caret(id, start, false);
        } else {
            self.move_caret(id, end, true);
        }
        let index = self.editor(id).hit.index;
        if is_selecting {
            self.set_end(id, index);
        } else {
            self.set_caret(id, index);
            self.clear_selection(id);
        }
    }

    /// `PageUp` et `PageDown` defilent d'une fenetre, en largeur avec Maj.
    fn scroll_page(&mut self, id: ElementId, event: &Event) {
        let Some(viewer) = self.template_part(id, "PART_ScrollViewer") else {
            return;
        };
        let (_, viewport) = self.scroll_sizes(viewer);
        let mut offset = self.scroll_offset(viewer);
        let sign = if event.key == Key::PageUp { -1.0 } else { 1.0 };
        if event.modifiers.contains(Modifiers::SHIFT) {
            offset.x += sign * viewport.width;
        } else {
            offset.y += sign * viewport.height;
        }
        self.set_scroll_offset(viewer, offset);
    }

    /// Les autres touches. Rend vrai si le champ prend celle-ci.
    fn edit_key(&mut self, id: ElementId, event: &Event, is_password: bool) -> bool {
        let caret = self.editor(id).caret;
        let is_selecting = event.modifiers.contains(Modifiers::SHIFT);
        let by_word = event.modifiers.contains(WORD) && !is_password;
        match event.key {
            Key::Left | Key::Right | Key::Up | Key::Down => {
                match event.key {
                    Key::Left | Key::Right => self.move_horizontally(id, event.key == Key::Right, by_word, is_selecting, true),
                    _ => self.move_vertically(id, event.key == Key::Down, is_selecting),
                }
                let has_moved = self.editor(id).hit.index != caret;
                if has_moved && !is_selecting {
                    self.clear_selection(id);
                }
                has_moved
            }
            Key::Back => {
                self.snapshot(id);
                if by_word && self.editor(id).start == self.editor(id).end {
                    self.select_word_before(id);
                }
                if !self.delete_selection(id) {
                    let text = self.editor(id).text();
                    // Un accent compose s'efface seul ; un saut de ligne double part entier.
                    let step = if text[..caret].ends_with("\r\n") {
                        2
                    } else {
                        text[..caret].chars().next_back().map_or(0, char::len_utf8)
                    };
                    if step > 0 {
                        self.remove_text(id, caret - step, caret);
                        self.set_caret(id, caret - step);
                        self.move_caret(id, caret - step, false);
                    }
                }
                self.snapshot(id);
                true
            }
            Key::Delete => {
                self.snapshot(id);
                if by_word && self.editor(id).start == self.editor(id).end {
                    self.select_word_after(id);
                }
                if !self.delete_selection(id) {
                    let next = self.neighbour(id, true).index;
                    if next != caret {
                        self.remove_text(id, next.min(caret), next.max(caret));
                    }
                }
                self.snapshot(id);
                true
            }
            Key::Enter if self.bool(id, p::ACCEPTS_RETURN) => {
                self.snapshot(id);
                self.insert_text(id, NEW_LINE);
                true
            }
            Key::Tab if self.bool(id, p::ACCEPTS_TAB) => {
                self.snapshot(id);
                self.insert_text(id, "\t");
                true
            }
            Key::Space => {
                // Chaque mot fait un etat de l'historique.
                self.snapshot(id);
                false
            }
            _ => false,
        }
    }

    /// `MoveHorizontal`.
    fn move_horizontally(&mut self, id: ElementId, forward: bool, by_word: bool, is_selecting: bool, moves_caret: bool) {
        let Editor { start, end, .. } = *self.editor(id);
        if by_word {
            let text = self.editor(id).text();
            let target = if forward {
                next_word(&text, end)
            } else {
                previous_word(&text, end)
            };
            self.set_end(id, target);
            if moves_caret {
                self.move_caret(id, target, false);
            }
            if !is_selecting && moves_caret {
                self.set_caret(id, target);
            } else {
                self.set_start(id, start);
            }
        } else if is_selecting {
            self.move_caret(id, end, false);
            let next = self.neighbour(id, forward);
            self.update_caret(id, next);
            self.set_end(id, next.index);
        } else {
            if start == end {
                let next = self.neighbour(id, forward);
                self.update_caret(id, next);
            } else {
                self.leave_selection(id, forward);
            }
            let index = self.editor(id).hit.index;
            self.set_caret(id, index);
        }
    }

    /// `MoveVertical`.
    fn move_vertically(&mut self, id: ElementId, down: bool, is_selecting: bool) {
        if is_selecting {
            let old = self.editor(id).hit.index;
            self.move_caret_vertically(id, down);
            if self.editor(id).hit.index == old {
                // Sur la premiere ou la derniere ligne, la selection va jusqu'au bout.
                let edge = if down { self.editor(id).text().len() } else { 0 };
                if edge != old {
                    self.move_caret(id, edge, false);
                }
            }
            let index = self.editor(id).hit.index;
            self.set_end(id, index);
        } else {
            if self.editor(id).start != self.editor(id).end {
                self.leave_selection(id, down);
            }
            self.move_caret_vertically(id, down);
            let index = self.editor(id).hit.index;
            self.set_caret(id, index);
        }
    }

    /// Le curseur sort de la selection, du cote ou il va.
    fn leave_selection(&mut self, id: ElementId, forward: bool) {
        let (start, end) = self.editor(id).selection();
        let index = if forward { end } else { start };
        self.set_start(id, index);
        self.set_end(id, index);
        self.move_caret(id, index, false);
    }

    /// `SetSelectionForControlBackspace` : le mot d'avant, et l'espace qui le suit s'il en reste un de l'autre cote.
    fn select_word_before(&mut self, id: ElementId) {
        let text = self.editor(id).text();
        let caret = self.editor(id).caret;
        self.move_horizontally(id, false, true, false, false);
        let end = self.editor(id).end;
        if end > 0 && text[caret..].starts_with(' ') {
            let step = text[..end].chars().next_back().map_or(0, char::len_utf8);
            self.set_end(id, end - step);
        }
        self.set_start(id, caret);
    }

    /// `SetSelectionForControlDelete` : le mot d'apres, et l'espace qui le suit.
    fn select_word_after(&mut self, id: ElementId) {
        let text = self.editor(id).text();
        if text.is_empty() {
            return;
        }
        let caret = self.editor(id).caret;
        self.set_start(id, caret);
        self.move_horizontally(id, true, true, true, false);
        let end = self.editor(id).end;
        if text[end..].starts_with(' ') {
            self.set_end(id, end + 1);
        }
    }

    fn text_pressed(&mut self, id: ElementId, event: &mut Event) {
        let Some(presenter) = self.presenter(id) else { return };
        // Un clic sur le bord du champ ne vise aucun caractere.
        let is_on_frame = self.element(event.source).type_id == t::BORDER;
        if self.editor(id).text.is_some() && event.is_down(PointerButton::Left) && !is_on_frame {
            let caret = self.move_caret_to_point(id, event.position_in(self, presenter));
            let text = self.editor(id).text();
            let Editor { start, end, word, .. } = *self.editor(id);
            match event.clicks {
                1 if event.modifiers.contains(Modifiers::SHIFT) => match word {
                    Some(word) => self.select_words(id, word, caret),
                    None => self.set_end(id, caret),
                },
                1 => {
                    self.set_start(id, caret);
                    self.set_end(id, caret);
                    self.editor(id).word = None;
                }
                2 if self.mask(id).is_none() => {
                    let start = if is_start_of_word(&text, caret) {
                        start
                    } else {
                        previous_word(&text, caret)
                    };
                    let end = if is_end_of_word(&text, caret) {
                        end
                    } else {
                        next_word(&text, caret)
                    };
                    if start != end {
                        self.editor(id).word = Some(start);
                    }
                    self.set_start(id, start);
                    self.set_end(id, end);
                }
                2 | 3 => {
                    self.editor(id).word = None;
                    self.select_all(id);
                }
                _ => {}
            }
        }
        self.capture(Some(presenter));
        event.handled = true;
    }

    fn text_dragged(&mut self, id: ElementId, event: &Event) {
        let Some(presenter) = self.presenter(id) else { return };
        if self.captured() != Some(presenter) || !event.is_down(PointerButton::Left) {
            return;
        }
        let point = event.position_in(self, presenter);
        let size = self.bounds(presenter).size();
        let point = Point::new(
            point.x.clamp(0.0, (size.width - 1.0).max(0.0)),
            point.y.clamp(0.0, (size.height - 1.0).max(0.0)),
        );
        let caret = self.move_caret_to_point(id, point);
        match self.editor(id).word {
            Some(word) => self.select_words(id, word, caret),
            None => self.set_end(id, caret),
        }
    }

    /// Etend une selection de mot en mot, depuis celui du double clic.
    fn select_words(&mut self, id: ElementId, word: usize, caret: usize) {
        let text = self.editor(id).text();
        if text.is_empty() {
            return;
        }
        let word = word.min(text.len());
        if caret > word {
            self.set_start(id, word);
            self.set_end(id, next_word(&text, caret));
        } else {
            self.set_start(id, previous_word(&text, caret));
            self.set_end(id, next_word(&text, word));
        }
    }

    fn text_released(&mut self, id: ElementId, event: &Event) {
        let Some(presenter) = self.presenter(id) else { return };
        if self.captured() != Some(presenter) {
            return;
        }
        if event.button == Some(PointerButton::Right) {
            let caret = self.move_caret_to_point(id, event.position_in(self, presenter));
            let (start, end) = self.editor(id).selection();
            if start == end || !(start..=end).contains(&caret) {
                self.set_caret(id, caret);
                self.set_end(id, caret);
                self.set_start(id, caret);
            }
        }
        self.capture(None);
    }

    // --- Methode de saisie du systeme. ---

    /// Montre le texte que l'operateur compose (`IME`), souligne, avant qu'il ne soit ecrit par `text_input`. `caret` est en octets dans ce texte. Un texte
    /// vide abandonne la composition. Rend faux si aucun champ n'a le focus.
    pub fn set_preedit(&mut self, text: &str, caret: Option<usize>) -> bool {
        self.settle();
        let Some(id) = self
            .focused()
            .filter(|id| self.is_a(*id, t::TEXT_BOX) && !self.bool(*id, p::IS_READ_ONLY))
        else {
            return false;
        };
        let Some(presenter) = self.presenter(id) else { return false };
        if text.is_empty() {
            self.drop_preedit(id);
        } else {
            if self.editor(id).preedit_caret.is_none() {
                self.delete_selection(id);
            }
            self.set_current(presenter, p::PREEDIT_TEXT, Value::text(text));
            let caret = caret.filter(|caret| text.is_char_boundary(*caret)).unwrap_or(text.len());
            let editor = self.editor(id);
            editor.preedit_caret = Some(caret);
            editor.is_measured = false;
            self.show_caret_again(id);
            self.reveal_caret(id);
        }
        self.settle();
        true
    }

    fn drop_preedit(&mut self, id: ElementId) {
        if self.editor(id).preedit_caret.take().is_some()
            && let Some(presenter) = self.presenter(id)
        {
            self.set_current(presenter, p::PREEDIT_TEXT, Value::Null);
            self.repaint_editor(id);
        }
    }

    /// Fenetre du champ qui a le focus, et place de son curseur dedans : la methode de saisie du systeme s'ouvre a cote. `None` si aucun texte ne se saisit.
    pub fn text_cursor(&mut self) -> Option<(ElementId, Rect)> {
        let id = self
            .focused()
            .filter(|id| self.is_a(*id, t::TEXT_BOX) && !self.bool(*id, p::IS_READ_ONLY))?;
        let presenter = self.presenter(id)?;
        let area = self.caret_bounds(id)?;
        Some((self.window_of(id), self.to_window(presenter).bounds(area)))
    }

    // --- Texte a lire, qui se choisit et se copie. ---

    pub(super) fn selectable_text_event(&mut self, id: ElementId, event: &mut Event) {
        match event.kind {
            EventKind::LostFocus => {
                if !self.is_context_open(id) {
                    let start = self.index_of(id, p::SELECTION_START);
                    self.set_index(id, p::SELECTION_END, start);
                }
            }
            EventKind::KeyDown => {
                if matches(event, &[(Key::C, Modifiers::COMMAND), (Key::Insert, Modifiers::CONTROL)]) {
                    self.copy(id);
                    event.handled = true;
                } else if matches(event, &[(Key::A, Modifiers::COMMAND)]) {
                    self.select_all(id);
                    event.handled = true;
                }
            }
            EventKind::PointerPressed => {
                if event.is_down(PointerButton::Left) {
                    self.press_selectable(id, event);
                }
                self.capture(Some(id));
                event.handled = true;
            }
            EventKind::PointerMoved if self.captured() == Some(id) && event.is_down(PointerButton::Left) => {
                self.drag_selectable(id, event);
            }
            EventKind::PointerReleased if self.captured() == Some(id) => {
                if event.button == Some(PointerButton::Right) {
                    let index = self.selectable_hit(id, event, false);
                    let (start, end) = self.selected_range(id);
                    if start == end || !(start..=end).contains(&index) {
                        self.set_index(id, p::SELECTION_START, index);
                        self.set_index(id, p::SELECTION_END, index);
                    }
                }
                self.capture(None);
            }
            _ => {}
        }
    }

    fn selectable_hit(&mut self, id: ElementId, event: &Event, is_kept_inside: bool) -> usize {
        let padding = self.thickness(id, p::PADDING);
        let point = event.position_in(self, id);
        let mut point = Point::new(point.x - padding.left, point.y - padding.top);
        let layout = text_layout(self, id);
        if is_kept_inside {
            point = Point::new(point.x.clamp(0.0, layout.width_with_spaces), point.y.clamp(0.0, layout.height));
        }
        layout.hit_point(point).index
    }

    fn press_selectable(&mut self, id: ElementId, event: &Event) {
        let text = plain_text(self, id);
        let index = self.selectable_hit(id, event, false);
        let start = self.index_of(id, p::SELECTION_START);
        let word = self.behaviours.editors.words.get(&id).copied();
        match event.clicks {
            1 if event.modifiers.contains(Modifiers::SHIFT) => match word {
                Some(word) => {
                    let previous = previous_word(&text, index);
                    if index > word {
                        self.set_index(id, p::SELECTION_END, next_word(&text, index));
                    }
                    if index < word || previous == word {
                        self.set_index(id, p::SELECTION_START, previous);
                    }
                }
                None => {
                    self.set_index(id, p::SELECTION_START, start.min(index));
                    self.set_index(id, p::SELECTION_END, start.max(index));
                }
            },
            1 => {
                self.set_index(id, p::SELECTION_START, index);
                self.set_index(id, p::SELECTION_END, index);
                self.behaviours.editors.words.remove(&id);
            }
            2 => {
                if !is_start_of_word(&text, index) {
                    self.set_index(id, p::SELECTION_START, previous_word(&text, index));
                }
                let start = self.index_of(id, p::SELECTION_START);
                self.behaviours.editors.words.insert(id, start);
                if !is_end_of_word(&text, index) {
                    self.set_index(id, p::SELECTION_END, next_word(&text, index));
                }
            }
            3 => {
                self.behaviours.editors.words.remove(&id);
                self.select_all(id);
            }
            _ => {}
        }
    }

    fn drag_selectable(&mut self, id: ElementId, event: &Event) {
        let text = plain_text(self, id);
        let index = self.selectable_hit(id, event, true);
        let Some(word) = self.behaviours.editors.words.get(&id).copied() else {
            return self.set_index(id, p::SELECTION_END, index);
        };
        if index <= word {
            self.set_index(id, p::SELECTION_START, previous_word(&text, index));
        }
        if index >= word {
            self.set_index(id, p::SELECTION_START, word);
            self.set_index(id, p::SELECTION_END, next_word(&text, index));
        }
    }

    /// Vrai si le menu contextuel du controle est ouvert : il garde sa selection.
    fn is_context_open(&self, id: ElementId) -> bool {
        self.is_built_open(id, p::CONTEXT_FLYOUT) || self.is_built_open(id, p::CONTEXT_MENU)
    }
}

/// Methode d'un controle qui sert de commande.
pub(crate) fn method(tree: &Tree, id: ElementId, name: &str) -> Option<Value> {
    let method = match name {
        "LineUp" if tree.is_a(id, t::SCROLL_VIEWER) => Method::LineUp,
        "LineDown" if tree.is_a(id, t::SCROLL_VIEWER) => Method::LineDown,
        "Copy" | "SelectAll" if tree.is_a(id, t::TEXT_BOX) || tree.is_a(id, t::SELECTABLE_TEXT_BLOCK) => {
            if name == "Copy" {
                Method::Copy
            } else {
                Method::SelectAll
            }
        }
        "Cut" if tree.is_a(id, t::TEXT_BOX) => Method::Cut,
        "Paste" if tree.is_a(id, t::TEXT_BOX) => Method::Paste,
        "Clear" if tree.is_a(id, t::TEXT_BOX) => Method::Clear,
        "Undo" if tree.is_a(id, t::TEXT_BOX) => Method::Undo,
        "Redo" if tree.is_a(id, t::TEXT_BOX) => Method::Redo,
        _ => return None,
    };
    Some(Value::Method(id, method))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_cleaned_and_cut_like_avalonia() {
        assert_eq!(sanitized("a\u{7f}b\r\nc", false), "ab");
        assert_eq!(sanitized("a\nb", true), "a\nb");
        assert_eq!(first_units("é😀a", 2), "é");
        assert_eq!(first_units("é😀a", 3), "é😀");
        assert_eq!(coerced("a\r\nb", 2), 3);
        assert_eq!(coerced("é", 1), 2);
    }

    #[test]
    fn the_history_keeps_ten_states() {
        let mut editor = Editor::default();
        for n in 0..20 {
            editor.text = Some(n.to_string().into());
            editor.snapshot(10);
        }
        assert_eq!((editor.states.len(), editor.current), (10, Some(9)));
        assert_eq!(editor.states[0].0.as_deref(), Some("10"));
    }
}
