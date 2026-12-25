//! Controles que l'application dessine elle-meme (`src/Client/Radio.Client.Desktop/Controls`).

use super::{
    instruments,
    painter::{Painter, Pen, RoundedRect, transformed},
    waveform,
};
use crate::{
    registry::{TypeId, properties as p, types as t},
    tree::{ElementId, Tree},
    value::{
        CornerRadius, Matrix, Rect, Value,
        enums::{PenLineCap, PenLineJoin},
    },
};

type Draw = fn(&Tree, &mut Painter, ElementId, Rect);

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let known: [(TypeId, Draw); 7] = [
        (t::ICON, icon),
        (t::SKELETON, skeleton),
        (t::VOLUME_BARS, volume_bars),
        (t::LEVEL_METER, instruments::level_meter),
        (t::PIGE_TIMELINE, instruments::pige_timeline),
        (t::CLOCK_WHEEL, instruments::clock_wheel),
        (t::WAVEFORM, waveform::waveform),
    ];
    let own = tree.element(id).type_id;
    if let Some((_, draw)) = known.into_iter().find(|(kind, _)| *kind == own) {
        draw(tree, painter, id, bounds);
    }
}

/// `Icon.cs` : un trace de 24 par 24, a l'echelle du controle.
fn icon(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let Value::Geometry(geometry) = tree.value(id, p::ICON_DATA) else {
        return;
    };
    let Some(brush) = tree.value(id, p::FOREGROUND).as_brush() else {
        return;
    };
    let size = bounds.width.min(bounds.height);
    if size <= 0.0 {
        return;
    }
    let scale = size / 24.0;
    let pen = Pen {
        cap: PenLineCap::Round as i32,
        join: PenLineJoin::Round as i32,
        ..Pen::new(brush, tree.double(id, p::ICON_STROKE_THICKNESS))
    };
    let transform = painter.transform();
    painter.set_transform(
        Matrix::scale(scale, scale)
            .then(Matrix::translation((bounds.width - size) / 2.0, (bounds.height - size) / 2.0))
            .then(transform),
    );
    painter.geometry(None, Some(&pen), &transformed(geometry.path(), Matrix::IDENTITY));
    painter.set_transform(transform);
}

/// `Skeleton`, sans son reflet anime.
fn skeleton(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let brush = tree.find_resource(id, "Brush.Layer3").and_then(|value| value.as_brush());
    let radius = match tree.value(id, p::SKELETON_CORNER_RADIUS) {
        Value::CornerRadius(radius) => radius,
        _ => CornerRadius::default(),
    };
    painter.rectangle(brush.as_ref(), None, RoundedRect::new(bounds, radius), &[]);
}

/// `VolumeBars.cs` : des barres montantes, allumees jusqu'au niveau.
fn volume_bars(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const WIDTH: f64 = 3.0;
    const GAP: f64 = 1.5;
    const SHORTEST: f64 = 0.26;
    const FAINTEST: f64 = 0.62;
    if bounds.width < WIDTH || bounds.height <= 0.0 {
        return;
    }
    let value = |name| {
        tree.registry()
            .find_property(t::VOLUME_BARS, name)
            .map_or(Value::Null, |property| tree.value(id, property))
    };
    let (track, fill) = (value("Track").as_brush(), value("Fill").as_brush());
    let count = (((bounds.width + GAP) / (WIDTH + GAP)) as u32).max(1);
    let last = f64::from(count - 1);
    let pitch = if count > 1 { (bounds.width - WIDTH) / last } else { 0.0 };
    let lit = (value("Value").as_double().unwrap_or(0.0) / 100.0).clamp(0.0, 1.0) * f64::from(count);
    for index in (0..count).map(f64::from) {
        let rise = if count > 1 { index / last } else { 1.0 };
        let height = (bounds.height * (SHORTEST + (1.0 - SHORTEST) * rise)).round_ties_even();
        let bar = RoundedRect::new(
            Rect::new(index * pitch, bounds.height - height, WIDTH, height),
            CornerRadius::uniform(1.2),
        );
        let amount = (lit - index).clamp(0.0, 1.0);
        if amount < 1.0 {
            painter.rectangle(track.as_ref(), None, bar, &[]);
        }
        if amount > 0.0 {
            let saved = painter.opacity;
            painter.opacity *= amount * (FAINTEST + (1.0 - FAINTEST) * rise);
            painter.rectangle(fill.as_ref(), None, bar, &[]);
            painter.opacity = saved;
        }
    }
}
