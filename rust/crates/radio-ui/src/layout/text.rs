//! Mesure et placement des textes : portage de `TextBlock`, `TextPresenter`, et du `FitTextBlock` de l'application.

use std::rc::Rc;

use crate::{
    math::{Rounding, are_close, is_zero},
    reactive::Role,
    registry::{PropertyId, properties as p, types as t},
    text::{RunStyle, Span, TextLayout, TextOptions, Typeface},
    tree::{ElementId, Tree},
    value::{
        Size, Thickness, Value,
        enums::{FontStyle, TextAlignment, TextTrimming, TextWrapping, VerticalAlignment},
    },
};

/// Pas de `FitTextBlock` entre deux tailles essayees, et ecart tolere.
const FIT_STEP: f64 = 0.5;

/// Un texte mis en lignes, et ce qui l'a produit : un reglage identique redonne le meme resultat sans le recalculer.
#[derive(Debug)]
pub(crate) struct LaidText {
    spans: Vec<Span>,
    options: TextOptions,
    pub layout: Rc<TextLayout>,
}

/// Mise en forme du texte d'un element.
fn style(tree: &Tree, id: ElementId) -> RunStyle {
    RunStyle {
        typeface: Typeface {
            family: tree.value(id, p::FONT_FAMILY).as_text().unwrap_or_default().into(),
            weight: tree.enumeration(id, p::FONT_WEIGHT),
            italic: tree.enumeration(id, p::FONT_STYLE) != FontStyle::Normal as i32,
        },
        size: tree.double(id, p::FONT_SIZE),
        brush: tree.value(id, p::FOREGROUND).as_brush(),
        is_underlined: false,
    }
}

/// Morceaux d'un texte : ses `Inlines`, ou son `Text`.
fn spans(tree: &Tree, id: ElementId) -> Vec<Span> {
    let mut spans = Vec::new();
    if let Value::List(inlines) = tree.value(id, p::INLINES)
        && !inlines.is_empty()
    {
        add_inlines(tree, &inlines, &mut spans);
        return spans;
    }
    let text = tree.value(id, p::TEXT);
    let mut text: Rc<str> = text.as_text().unwrap_or_default().into();
    if tree.is_a(id, t::ACCESS_TEXT) {
        text = without_access_marker(&text).into();
    }
    if tree.is_a(id, t::TEXT_PRESENTER) {
        return edited_spans(tree, id, text);
    }
    spans.push(Span {
        text,
        style: style(tree, id),
    });
    colour_selection(tree, id, p::SELECTION_FOREGROUND, &mut spans);
    spans
}

/// Texte d'un champ : ce que l'operateur compose y est insere, souligne, et un mot de passe y est masque.
fn edited_spans(tree: &Tree, id: ElementId, mut text: Rc<str>) -> Vec<Span> {
    let style = style(tree, id);
    let preedit = tree.value(id, p::PREEDIT_TEXT);
    let preedit = preedit.as_text().filter(|preedit| !preedit.is_empty());
    let caret = tree
        .value(id, p::CARET_INDEX)
        .as_int()
        .and_then(|caret| usize::try_from(caret).ok());
    let caret = caret.filter(|caret| text.is_char_boundary(*caret)).unwrap_or(text.len());
    let mask = tree.value(id, p::PASSWORD_CHAR);
    let mask = mask.as_text().and_then(|mask| mask.chars().next());
    if let Some(mask) = mask.filter(|mask| *mask != '\0' && !tree.bool(id, p::REVEAL_PASSWORD)) {
        let length = text.encode_utf16().count() + preedit.map_or(0, |preedit| preedit.encode_utf16().count());
        text = std::iter::repeat_n(mask, length).collect::<String>().into();
    } else if let Some(preedit) = preedit {
        let span = |text: &str, is_underlined| Span {
            text: text.into(),
            style: RunStyle {
                is_underlined,
                ..style.clone()
            },
        };
        let spans = [span(&text[..caret], false), span(preedit, true), span(&text[caret..], false)];
        return spans.into_iter().filter(|span| !span.text.is_empty()).collect();
    }
    let mut spans = vec![Span { text, style }];
    if preedit.is_none() {
        colour_selection(tree, id, p::PRESENTER_SELECTION_FOREGROUND, &mut spans);
    }
    spans
}

/// Donne sa couleur au texte choisi, si le controle en a une.
fn colour_selection(tree: &Tree, id: ElementId, foreground: PropertyId, spans: &mut Vec<Span>) {
    if !tree.is_a(id, t::TEXT_PRESENTER) && !tree.is_a(id, t::SELECTABLE_TEXT_BLOCK) {
        return;
    }
    let Some(brush) = tree.value(id, foreground).as_brush() else {
        return;
    };
    let Some((start, end)) = tree.editing(id).and_then(|editing| editing.selection) else {
        return;
    };
    let mut position = 0;
    for span in std::mem::take(spans) {
        let from = position;
        position += span.text.len();
        let cuts = [
            0,
            start.clamp(from, position) - from,
            end.clamp(from, position) - from,
            span.text.len(),
        ];
        for (part, cut) in cuts.windows(2).enumerate().filter(|(_, cut)| cut[0] < cut[1]) {
            let mut style = span.style.clone();
            if part == 1 {
                style.brush = Some(brush.clone());
            }
            spans.push(Span {
                text: span.text[cut[0]..cut[1]].into(),
                style,
            });
        }
    }
}

/// Texte d'un element, d'une seule piece.
pub(crate) fn plain_text(tree: &Tree, id: ElementId) -> Rc<str> {
    if tree.is_a(id, t::TEXT_BLOCK) {
        return spans(tree, id).iter().map(|span| &*span.text).collect::<String>().into();
    }
    tree.value(id, p::TEXT).as_text().unwrap_or_default().into()
}

/// Mise en lignes du texte tel qu'il est maintenant, dans la place qu'il a.
pub(crate) fn text_layout(tree: &mut Tree, id: ElementId) -> Rc<TextLayout> {
    let laid = tree.element(id).layout.text.as_ref();
    let room = laid.map_or(Size::new(f64::INFINITY, f64::INFINITY), |laid| {
        Size::new(laid.options.max_width, laid.options.max_height)
    });
    let alignment = laid.map_or(TextAlignment::Left, |laid| laid.options.alignment);
    lay_out(tree, id, room, alignment)
}

fn add_inlines(tree: &Tree, inlines: &[Value], spans: &mut Vec<Span>) {
    for inline in inlines.iter().filter_map(Value::as_element) {
        let text: Rc<str> = if tree.is_a(inline, t::RUN) {
            tree.value(inline, p::RUN_TEXT).as_text().unwrap_or_default().into()
        } else if tree.is_a(inline, t::LINE_BREAK) {
            "\n".into()
        } else {
            if let Value::List(inlines) = tree.value(inline, p::SPAN_INLINES) {
                add_inlines(tree, &inlines, spans);
            }
            continue;
        };
        if !text.is_empty() {
            spans.push(Span {
                text,
                style: style(tree, inline),
            });
        }
    }
}

/// Texte sans le `_` qui annonce une touche d'acces ; `__` donne un `_`.
fn without_access_marker(text: &str) -> String {
    let mut marker = None;
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '_' {
            result.push(c);
        } else if chars.next_if_eq(&'_').is_some() {
            result.push('_');
        } else if marker.is_none() && chars.peek().is_some() {
            marker = Some(result.len());
        } else {
            result.push('_');
        }
    }
    result
}

fn options(tree: &Tree, id: ElementId, room: Size, alignment: TextAlignment) -> TextOptions {
    let limit = |length: f64| if is_zero(length) { f64::INFINITY } else { length };
    let max_lines = tree.value(id, p::MAX_LINES).as_int().and_then(|lines| usize::try_from(lines).ok());
    let presenter = tree.is_a(id, t::TEXT_PRESENTER);
    TextOptions {
        style: style(tree, id),
        wrapping: TextWrapping::from_value(tree.enumeration(id, p::TEXT_WRAPPING)),
        trimming: if presenter {
            TextTrimming::None
        } else {
            TextTrimming::from_value(tree.enumeration(id, p::TEXT_TRIMMING))
        },
        alignment,
        line_height: tree.double(id, p::LINE_HEIGHT),
        line_spacing: if presenter { 0.0 } else { tree.double(id, p::LINE_SPACING) },
        letter_spacing: tree.double(id, p::LETTER_SPACING),
        max_width: if presenter { limit(room.width) } else { room.width },
        max_height: if presenter { limit(room.height) } else { room.height },
        max_lines: if presenter { 0 } else { max_lines.unwrap_or(0) },
        is_bare: presenter,
    }
}

fn lay_out(tree: &mut Tree, id: ElementId, room: Size, alignment: TextAlignment) -> Rc<TextLayout> {
    let (spans, options) = (spans(tree, id), options(tree, id, room, alignment));
    if let Some(laid) = &tree.element(id).layout.text
        && laid.spans == spans
        && laid.options == options
    {
        return laid.layout.clone();
    }
    let layout = Rc::new(TextLayout::new(tree.ui().fonts(), &spans, &options));
    tree.element_mut(id).layout.text = Some(LaidText {
        spans,
        options,
        layout: layout.clone(),
    });
    tree.invalidate(id, Role::Paint);
    layout
}

/// Marge interieure d'un texte, toujours arrondie aux pixels.
fn padding(tree: &Tree, id: ElementId) -> Thickness {
    Rounding(tree.scale()).thickness(tree.thickness(id, p::PADDING))
}

fn alignment(tree: &Tree, id: ElementId) -> TextAlignment {
    TextAlignment::from_value(tree.enumeration(id, p::TEXT_ALIGNMENT))
}

pub(super) fn measure_block(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    if tree.is_a(id, t::FIT_TEXT_BLOCK) {
        fit(tree, id, available);
    }
    let padding = padding(tree, id);
    // Un texte se mesure aligne a gauche, et ne s'aligne qu'une fois place.
    let layout = lay_out(tree, id, available.deflate(padding), TextAlignment::Left);
    Rounding(1.0).size_up(Size::new(layout.width_with_spaces, layout.height).inflate(padding))
}

pub(super) fn arrange_block(tree: &mut Tree, id: ElementId, size: Size) {
    let mut padding = tree.thickness(id, p::PADDING);
    if let Some(rounding) = tree.rounding(id) {
        padding = rounding.thickness(padding);
    }
    let alignment = alignment(tree, id);
    lay_out(tree, id, size.deflate(padding), alignment);
}

pub(super) fn measure_presenter(tree: &mut Tree, id: ElementId, available: Size) -> Size {
    let alignment = alignment(tree, id);
    let layout = lay_out(tree, id, available, alignment);
    Size::new(layout.presenter_width(), layout.height)
}

pub(super) fn arrange_presenter(tree: &mut Tree, id: ElementId, size: Size) -> Size {
    let Some(laid) = &tree.element(id).layout.text else { return size };
    let width = laid.layout.presenter_width().ceil();
    if !are_close(tree.element(id).layout.available.unwrap_or_default().width, size.width) {
        let alignment = alignment(tree, id);
        lay_out(tree, id, Size::new(size.width.ceil(), f64::INFINITY), alignment);
    }
    Size::new(size.width.max(width), size.height)
}

/// Position du haut d'un texte dans son element, compte tenu de l'alignement d'un texte trop haut.
pub(crate) fn text_top(tree: &Tree, id: ElementId, height: f64) -> f64 {
    let top = if tree.is_a(id, t::TEXT_PRESENTER) {
        0.0
    } else {
        padding(tree, id).top
    };
    let missing = tree.element(id).layout.bounds.height - height;
    if missing >= 0.0 {
        return top;
    }
    match VerticalAlignment::from_value(tree.enumeration(id, p::VERTICAL_ALIGNMENT)) {
        VerticalAlignment::Center => top + missing / 2.0,
        VerticalAlignment::Bottom => top + missing,
        VerticalAlignment::Stretch | VerticalAlignment::Top => top,
    }
}

/// `FitTextBlock` : la plus grande taille a laquelle le texte tient, d'abord sans couper de mot.
fn fit(tree: &mut Tree, id: ElementId, available: Size) {
    let maximum = tree.double(id, p::FIT_MAX_FONT_SIZE);
    let minimum = tree.double(id, p::FIT_MIN_FONT_SIZE).min(maximum);
    let text: Rc<str> = tree.value(id, p::TEXT).as_text().unwrap_or_default().into();
    let (size, wrapping) = if text.is_empty() || available.width.is_infinite() {
        (maximum, TextWrapping::WrapWithOverflow)
    } else {
        let room = available.deflate(tree.thickness(id, p::PADDING));
        fitting_size(tree, id, &text, room, minimum, maximum).unwrap_or((minimum, TextWrapping::Wrap))
    };
    tree.update_value(id, p::FONT_SIZE, Value::Double(size));
    tree.update_value(id, p::TEXT_WRAPPING, Value::Enum(wrapping as i32));
}

fn fitting_size(tree: &Tree, id: ElementId, text: &Rc<str>, room: Size, minimum: f64, maximum: f64) -> Option<(f64, TextWrapping)> {
    let mut options = options(tree, id, Size::new(room.width, f64::INFINITY), TextAlignment::Left);
    let max_lines = std::mem::take(&mut options.max_lines);
    options.trimming = TextTrimming::None;
    options.line_spacing = 0.0;
    options.is_bare = true;
    for wrapping in [TextWrapping::WrapWithOverflow, TextWrapping::Wrap] {
        options.wrapping = wrapping;
        let mut size = maximum;
        while size >= minimum - 0.01 {
            options.style.size = size;
            let span = Span {
                text: text.clone(),
                style: options.style.clone(),
            };
            let layout = TextLayout::new(tree.ui().fonts(), &[span], &options);
            if (max_lines == 0 || layout.line_count() <= max_lines)
                && layout.line_widths().all(|width| width <= room.width + FIT_STEP)
                && layout.height <= room.height + FIT_STEP
            {
                return Some((size, wrapping));
            }
            size -= FIT_STEP;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::without_access_marker;

    #[test]
    fn access_marker_is_removed_once() {
        assert_eq!(without_access_marker("_Ouvrir"), "Ouvrir");
        assert_eq!(without_access_marker("a__b"), "a_b");
        assert_eq!(without_access_marker("prix"), "prix");
    }
}
