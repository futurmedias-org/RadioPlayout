//! Controles que l'application dessine elle-meme (`src/Client/Radio.Client.Desktop/Controls`) : ce qu'ils montrent, et ce que la souris y fait.
//!
//! Comme dans le client C#, un editeur d'onde est fait d'ondes et d'une couche du dessus : une tete de lecture qui avance ne redessine que cette couche.

mod clock_wheel;
mod draw;
mod gestures;
mod level_meter;
mod mix_timeline;
mod pige_timeline;
mod sampler;
mod simple;
mod voice_over;
mod voice_track;
mod voices;
mod wave_editor;
mod waveform;

use std::{cell::RefCell, collections::HashMap, rc::Rc};

pub use gestures::{CueMarker, MarkerMove, MixHandle, MixHandleMove, VoiceTrackHandle, VoiceTrackHandleMove, ZoomRequest};

use crate::{
    input::{Event, EventKind, TimerId},
    reactive::Role,
    registry::{TypeId, properties as p, types as t},
    render::Painter,
    text::TextLayout,
    tree::{ElementId, Source, Tree},
    value::{Rect, Size, Value},
};

/// Etat des instruments qui n'est pas une propriete.
#[derive(Default)]
pub(crate) struct Instruments {
    holds: RefCell<HashMap<ElementId, [level_meter::Hold; 2]>>,
    labels: RefCell<HashMap<draw::Label, Rc<TextLayout>>>,
    shapes: RefCell<HashMap<ElementId, Rc<waveform::Shapes>>>,
    /// Frise dont on tire la tete de lecture.
    dragged_pige: Option<ElementId>,
    editors: HashMap<ElementId, wave_editor::State>,
    mixes: HashMap<ElementId, mix_timeline::State>,
    voices: HashMap<ElementId, voices::State>,
    /// Images du reflet des squelettes.
    sheens: HashMap<ElementId, TimerId>,
}

/// Un controle vient d'etre cree : ce que pose son constructeur.
pub(crate) fn created(tree: &mut Tree, id: ElementId) {
    let set = |tree: &mut Tree, id, property, value| tree.set_value(id, property, Source::Value(value));
    let type_id = tree.element(id).type_id;
    let (waves, overlay) = match type_id {
        t::PIGE_TIMELINE => {
            set(tree, id, p::HEIGHT, Value::Double(52.0));
            set(tree, id, p::CURSOR, Value::text("Hand"));
            return;
        }
        t::SKELETON => {
            if !tree.ui().is_motion_reduced() {
                let timer = tree.every(simple::SHEEN_PERIOD, move |tree| tree.invalidate(id, Role::Paint));
                tree.behaviours.instruments.sheens.insert(id, timer);
            }
            return;
        }
        t::WAVEFORM_EDITOR => (1, t::WAVEFORM_EDITOR_OVERLAY),
        t::MIX_TIMELINE => (2, t::MIX_TIMELINE_LAYER),
        t::VOICE_TRACK_TIMELINE => (3, t::VOICE_TIMELINE_LAYER),
        t::VOICE_OVER_TIMELINE => (2, t::VOICE_TIMELINE_LAYER),
        _ => return,
    };
    if type_id == t::WAVEFORM_EDITOR {
        set(tree, id, p::CURSOR, Value::text("Cross"));
    } else if type_id != t::MIX_TIMELINE {
        set(tree, id, p::CLIP_TO_BOUNDS, Value::Bool(true));
    }
    for kind in std::iter::repeat_n(t::WAVEFORM, waves).chain([overlay]) {
        let layer = tree.create(kind);
        set(tree, layer, p::IS_HIT_TEST_VISIBLE, Value::Bool(false));
        set(tree, layer, p::CLIP_TO_BOUNDS, Value::Bool(true));
        tree.add_child(id, layer);
    }
}

pub(crate) fn forget(tree: &mut Tree, id: ElementId) {
    let instruments = &mut tree.behaviours.instruments;
    instruments.holds.get_mut().remove(&id);
    instruments.shapes.get_mut().remove(&id);
    instruments.editors.remove(&id);
    instruments.mixes.remove(&id);
    instruments.voices.remove(&id);
    if instruments.dragged_pige == Some(id) {
        instruments.dragged_pige = None;
    }
    if let Some(timer) = instruments.sheens.remove(&id) {
        tree.cancel(timer);
    }
}

type Draw = fn(&Tree, &mut Painter, ElementId, Rect);

pub(crate) fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const KNOWN: [(TypeId, Draw); 15] = [
        (t::ICON, simple::icon),
        (t::SKELETON, simple::skeleton),
        (t::VOLUME_BARS, simple::volume_bars),
        (t::QR_CODE_VIEW, simple::qr_code),
        (t::LEVEL_METER, level_meter::draw),
        (t::PIGE_TIMELINE, pige_timeline::draw),
        (t::CLOCK_WHEEL, clock_wheel::draw),
        (t::WAVEFORM, waveform::draw),
        (t::WAVEFORM_EDITOR, wave_editor::draw),
        (t::MIX_TIMELINE, mix_timeline::draw),
        (t::VOICE_TRACK_TIMELINE, voices::draw),
        (t::VOICE_OVER_TIMELINE, voices::draw),
        (t::WAVEFORM_EDITOR_OVERLAY, |tree, painter, id, _| {
            over(tree, painter, id, wave_editor::draw_over)
        }),
        (t::MIX_TIMELINE_LAYER, |tree, painter, id, _| {
            over(tree, painter, id, mix_timeline::draw_over)
        }),
        (t::VOICE_TIMELINE_LAYER, |tree, painter, id, _| {
            over(tree, painter, id, voices::draw_over)
        }),
    ];
    let own = tree.element(id).type_id;
    if let Some((_, draw)) = KNOWN.into_iter().find(|(kind, _)| *kind == own) {
        draw(tree, painter, id, bounds);
    }
}

/// La couche du dessus dessine ce que montre l'editeur qui l'a creee.
fn over(tree: &Tree, painter: &mut Painter, id: ElementId, draw: Draw) {
    if let Some(owner) = tree.element(id).visual_parent {
        draw(tree, painter, owner, Rect::from_size(tree.bounds(owner).size()));
    }
}

/// Redessine la couche du dessus d'un editeur, dont un geste a change l'etat.
fn redraw_over(tree: &Tree, id: ElementId) {
    if let Some(layer) = tree.element(id).visual_children.last() {
        tree.invalidate(*layer, Role::Paint);
    }
}

/// Vrai pour un controle fait d'ondes et d'une couche.
pub(crate) fn is_layered(tree: &Tree, id: ElementId) -> bool {
    matches!(
        tree.element(id).type_id,
        t::WAVEFORM_EDITOR | t::MIX_TIMELINE | t::VOICE_TRACK_TIMELINE | t::VOICE_OVER_TIMELINE
    )
}

/// Un editeur prend toute la place offerte.
pub(crate) fn desired(tree: &Tree, id: ElementId, available: Size) -> Size {
    let (width, height) = if tree.element(id).type_id == t::WAVEFORM_EDITOR {
        (400.0, 260.0)
    } else {
        (600.0, 300.0)
    };
    let or = |room: f64, own: f64| if room.is_infinite() { own } else { room };
    Size::new(or(available.width, width), or(available.height, height))
}

/// Places des ondes d'un editeur, dans l'ordre ; la couche du dessus le couvre.
pub(crate) fn lanes(tree: &Tree, id: ElementId, size: Size) -> Vec<Rect> {
    match tree.element(id).type_id {
        t::WAVEFORM_EDITOR => vec![wave_editor::lane(size)],
        t::MIX_TIMELINE => mix_timeline::lanes(size).to_vec(),
        t::VOICE_TRACK_TIMELINE => voice_track::lanes(tree, id, size),
        _ => voice_over::lanes(size).to_vec(),
    }
}

/// Un evenement arrive a un instrument.
pub(crate) fn event(tree: &mut Tree, id: ElementId, event: &mut Event) {
    match tree.element(id).type_id {
        t::PIGE_TIMELINE => pige_timeline::event(tree, id, event),
        t::CLOCK_WHEEL => clock_wheel::event(tree, id, event),
        t::WAVEFORM_EDITOR => wave_editor::event(tree, id, event),
        t::MIX_TIMELINE => mix_timeline::event(tree, id, event),
        t::VOICE_TRACK_TIMELINE | t::VOICE_OVER_TIMELINE => voices::event(tree, id, event),
        _ => return,
    }
    // Le cadre du focus est dessine par l'editeur lui-meme.
    if matches!(event.kind, EventKind::GotFocus | EventKind::LostFocus) && is_layered(tree, id) {
        redraw_over(tree, id);
    }
}

/// Montre le curseur d'un bord qui se tire, ou celui du controle.
fn show_cursor(tree: &mut Tree, id: ElementId, name: &str) {
    tree.set_value(id, p::CURSOR, Source::Value(Value::text(name)));
}
