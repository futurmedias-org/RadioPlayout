//! Dessins sans geste : icone, squelette de chargement, barres de volume et QR code.

use std::time::Duration;

use skia_safe::Color as SkColor;

use super::draw::{Instrument, fill};
use crate::{
    model::Dispatcher,
    registry::{properties as p, types as t},
    render::{Painter, Pen, RoundedRect, transformed},
    tree::{ElementId, Tree},
    value::{
        Brush, Color, CornerRadius, Matrix, Rect, Value,
        enums::{PenLineCap, PenLineJoin},
    },
};

/// `Icon.cs` : un trace de 24 par 24, a l'echelle du controle.
pub fn icon(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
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

/// Images du reflet d'un squelette, et duree de sa traversee en secondes.
pub const SHEEN_PERIOD: Duration = Duration::from_millis(33);
const SHEEN_TIME: f64 = 1.4;

/// `Skeleton` : un bloc arrondi, parcouru d'un reflet lent si le poste ne reduit pas les mouvements.
pub fn skeleton(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let brush = tree.find_resource(id, "Brush.Layer3").and_then(|value| value.as_brush());
    let radius = match tree.value(id, p::SKELETON_CORNER_RADIUS) {
        Value::CornerRadius(radius) => radius,
        _ => CornerRadius::default(),
    };
    let shape = RoundedRect::new(bounds, radius);
    painter.rectangle(brush.as_ref(), None, shape, &[]);
    if tree.ui().is_motion_reduced() || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return;
    }
    let images = Dispatcher::now().as_millis() / SHEEN_PERIOD.as_millis();
    let phase = (images as f64 * SHEEN_PERIOD.as_secs_f64() / SHEEN_TIME).fract();
    sheen(painter, shape, phase);
}

fn sheen(painter: &mut Painter, shape: RoundedRect, phase: f64) {
    let from = -0.4 + phase * 1.8;
    let edge = |part: f64| part * shape.rect.width;
    let white = |alpha| SkColor::from_argb(alpha, 255, 255, 255);
    painter.gradient(
        shape,
        (edge(from), edge(from + 0.4)),
        &[(white(0), 0.0), (white(18), 0.5), (white(0), 1.0)],
    );
}

/// `QrCodeView.cs` : noir sur blanc quel que soit le theme, quatre modules de marge, en pixels entiers.
pub fn qr_code(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    const QUIET_ZONE: usize = 4;
    let Value::List(rows) = (Instrument { tree, id }).value("Rows") else {
        return;
    };
    let total = rows.len() + 2 * QUIET_ZONE;
    let module = (bounds.width.min(bounds.height) / total as f64).floor();
    if rows.is_empty() || module < 1.0 {
        return;
    }
    let brush = |argb| Brush::new(Color::from_argb(argb));
    let (white, black) = (brush(0xffff_ffff), brush(0xff00_0000));
    let size = module * total as f64;
    // Cale en haut a gauche : la plaque blanche s'aligne sur le texte de l'etape.
    fill(painter, &white, Rect::new(0.0, 0.0, size, size), 0.0);
    for (y, row) in rows.iter().enumerate() {
        let row = row.as_text().unwrap_or_default().as_bytes();
        let mut x = 0;
        while x < row.len() {
            let length = row[x..].iter().take_while(|module| **module == b'1').count();
            if length > 0 {
                let place = |index: usize| (index + QUIET_ZONE) as f64 * module;
                fill(painter, &black, Rect::new(place(x), place(y), length as f64 * module, module), 0.0);
            }
            x += length + 1;
        }
    }
}

/// `VolumeBars.cs` : des barres montantes, allumees jusqu'au niveau.
pub fn volume_bars(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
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
