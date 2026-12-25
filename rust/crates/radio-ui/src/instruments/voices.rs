//! Base des lignes de temps du voice track (`VoiceTimelines.cs`) : une gouttiere de noms, des pistes d'onde, une couche du dessus, une regle.

use super::{
    VoiceTrackHandle,
    draw::{
        self, FlagLabel, Instrument, Members, RULER_HEIGHT, draw_text, fill, flag_label, outline, playhead, round, tint, vertical_line,
    },
    redraw_over, show_cursor, voice_over, voice_track,
    waveform::Wave,
};
use crate::{
    input::{Event, EventKind, PointerButton},
    registry::types as t,
    render::Painter,
    tree::{ElementId, Tree},
    value::{Brush, Point, Rect, Size, Value},
};

const GUTTER: f64 = 92.0;
const LANE_GAP: f64 = 6.0;

#[derive(Debug, Clone, Copy, Default)]
pub struct State {
    /// Bloc tire, et la distance entre son debut et la souris.
    drag: Option<(VoiceTrackHandle, i64)>,
    hover: Option<VoiceTrackHandle>,
}

/// Haut et hauteur d'une piste.
#[derive(Debug, Clone, Copy)]
pub struct Lane {
    pub top: f64,
    pub height: f64,
}

impl Lane {
    /// Place de l'onde, a droite de la gouttiere.
    pub fn plot(self, width: f64) -> Rect {
        Rect::new(GUTTER, self.top, (width - GUTTER).max(1.0), self.height)
    }
}

/// Ce qu'une ligne de temps dessine : son modele, sa place et l'etat de la souris.
pub struct Timeline<'a> {
    pub own: Instrument<'a>,
    pub model: Members,
    pub size: Size,
    pub start: i64,
    pub length: i64,
    state: State,
}

impl<'a> Timeline<'a> {
    /// Rien tant que l'ecran n'a pas donne de modele.
    pub fn new(tree: &'a Tree, id: ElementId) -> Option<Self> {
        let own = Instrument { tree, id };
        let model = model(&own)?;
        Some(Self {
            own,
            size: tree.bounds(id).size(),
            start: model.int("ViewStartMs"),
            length: model.int("ViewLengthMs").max(1),
            model,
            state: tree.behaviours.instruments.voices.get(&id).copied().unwrap_or_default(),
        })
    }

    fn plot_width(&self) -> f64 {
        (self.size.width - GUTTER).max(1.0)
    }

    pub fn at(&self, ms: i64) -> f64 {
        GUTTER + (ms - self.start) as f64 / self.length as f64 * self.plot_width()
    }

    pub fn ms(&self, x: f64) -> i64 {
        self.start + round((x - GUTTER) / self.plot_width() * self.length as f64) as i64
    }

    /// Bords de la partie ou le temps est dessine.
    pub fn edges(&self) -> (f64, f64) {
        (GUTTER, self.size.width)
    }

    /// Vrai pour un bloc survole ou tire.
    pub fn is_active(&self, block: VoiceTrackHandle) -> bool {
        self.state.hover == Some(block)
    }

    pub fn is_dragging(&self) -> bool {
        self.state.drag.is_some()
    }

    pub fn tint(&self, painter: &mut Painter, brush: &Brush, opacity: f64, across: (f64, f64), lane: Lane) {
        tint(painter, brush, opacity, across, (lane.top, lane.height), self.edges());
    }

    /// Partie eteinte d'une piste.
    pub fn dim(&self, painter: &mut Painter, opacity: f64, across: (f64, f64), lane: Lane) {
        self.tint(painter, &self.own.brush("Brush.Bg"), opacity, across, lane);
    }

    /// Trait vertical nomme : le nom est ecrit a cote du trait, jamais la couleur seule.
    pub fn marker(&self, painter: &mut Painter, x: f64, lane: Lane, (text, is_left): (&str, bool), key: &str, thickness: f64) {
        let (left, right) = self.edges();
        if x < left - 1.0 || x > right + 1.0 {
            return;
        }
        let brush = self.own.brush(key);
        vertical_line(painter, &brush, x, lane.top, lane.top + lane.height, thickness);
        let label = FlagLabel {
            text,
            is_strong: false,
            is_left,
        };
        flag_label(&self.own, painter, (x, lane.top + 3.0), label, &brush, (left, right));
    }

    /// Bloc deplacable : trois traits a son bord gauche, et son contour quand il est choisi ou survole.
    pub fn grip(&self, painter: &mut Painter, (from, to): (f64, f64), lane: Lane, is_active: bool) {
        let brush = self
            .own
            .brush(if is_active { "Brush.Text.Primary" } else { "Brush.Text.Secondary" });
        let middle = lane.top + lane.height / 2.0;
        for index in 0..3 {
            let ridge = Rect::new(round(from + 5.0 + f64::from(index) * 4.0), middle - 8.0, 1.0, 16.0);
            fill(painter, &brush, ridge, 0.0);
        }
        let (left, right) = self.edges();
        let (from, to) = (from.max(left), to.min(right));
        if is_active && to > from {
            let frame = Rect::new(from + 0.75, lane.top + 0.75, to - from - 1.5, lane.height - 1.5);
            outline(painter, brush, 1.5, frame, 0.0);
        }
    }

    /// Nom d'une piste, et son etat ecrit dessous.
    pub fn gutter(&self, painter: &mut Painter, lane: Lane, name: &str, state: &str) {
        let own = &self.own;
        fill(
            painter,
            &own.brush("Brush.Layer1"),
            Rect::new(0.0, lane.top, GUTTER, lane.height),
            0.0,
        );
        let name = own.label(name, 700, 11.0, own.brush("Brush.Text.Secondary"));
        draw_text(painter, &name, 10.0, lane.top + 8.0);
        if !state.is_empty() {
            let (weight, key) = if state == RECORDING {
                (700, "Brush.OnAir")
            } else {
                (500, "Brush.Text.Muted")
            };
            let state = own.laid_text(state, "Font.UI", weight, 10.0, own.brush(key), GUTTER - 16.0);
            draw_text(painter, &state, 10.0, lane.top + 10.0 + name.height);
        }
        let edge = Rect::new(GUTTER - 1.0, lane.top, 1.0, lane.height);
        fill(painter, &own.brush("Brush.Hairline"), edge, 0.0);
    }

    /// Regle et tete de lecture, communes a toutes les pistes.
    fn axis(&self, painter: &mut Painter, zero: Option<i64>) {
        let own = &self.own;
        let top = (self.size.height - RULER_HEIGHT).max(0.0);
        let area = Rect::new(GUTTER, top, self.plot_width(), RULER_HEIGHT);
        draw::ruler(own, painter, area, (self.start, self.length), zero, None);
        fill(painter, &own.brush("Brush.Layer2"), Rect::new(0.0, top, GUTTER, RULER_HEIGHT), 0.0);
        let unit = own.laid_text("secondes", "Font.UI", 500, 10.0, own.brush("Brush.Text.Muted"), GUTTER - 12.0);
        draw_text(painter, &unit, 8.0, top + 3.0);
        let (left, right) = self.edges();
        let head = self.model.optional("PlayheadMs").map(|ms| self.at(ms));
        if let Some(x) = head.filter(|x| (left..=right).contains(x)) {
            playhead(own, painter, x, 0.0, top);
        }
    }

    /// Partie gardee de la prise, si la voix peut etre deplacee.
    pub fn movable_voice(&self) -> Option<(i64, i64)> {
        let start = self.model.optional("VoiceStartMs").filter(|_| self.model.is("CanMoveVoice"))?;
        Some((start + self.model.int("VoiceTrimInMs"), start + self.model.int("VoiceTrimOutMs")))
    }

    /// Bloc sous la souris, et son debut.
    fn hit(&self, point: Point) -> Option<(VoiceTrackHandle, i64)> {
        if point.x < GUTTER {
            return None;
        }
        let blocks = if self.is_over() {
            voice_over::blocks(self)
        } else {
            voice_track::blocks(self)
        };
        let ms = self.ms(point.x);
        let slack = (8.0 / self.plot_width() * self.length as f64) as i64;
        let is_under =
            |lane: Lane, from: i64, to: i64| (lane.top..lane.top + lane.height).contains(&point.y) && (from - slack..=to).contains(&ms);
        let found = blocks.into_iter().find(|(_, lane, from, to)| is_under(*lane, *from, *to));
        found.map(|(block, _, from, _)| (block, from))
    }

    /// Vrai pour la voix posee sur un seul element.
    fn is_over(&self) -> bool {
        self.own.tree.element(self.own.id).type_id == t::VOICE_OVER_TIMELINE
    }
}

pub const RECORDING: &str = "● REC";
pub const MOVABLE: &str = "à glisser ⇔";

pub fn model(own: &Instrument<'_>) -> Option<Members> {
    let model = own.value("Model");
    (model != Value::Null).then_some(Members(model))
}

/// Pistes de meme hauteur, au-dessus de la regle.
pub fn stacked<const COUNT: usize>(height: f64) -> [Lane; COUNT] {
    let gaps = LANE_GAP * (COUNT.max(1) - 1) as f64;
    let height = ((height - RULER_HEIGHT - gaps).max(10.0) / COUNT.max(1) as f64).floor();
    std::array::from_fn(|index| Lane {
        top: index as f64 * (height + LANE_GAP),
        height,
    })
}

/// Onde de la prise, a son amplitude reelle ; construite en direct pendant l'enregistrement.
pub fn voice(model: &Members, has_voice: bool, empty_text: &str) -> Wave {
    let is_live = model.is("IsRecordingLive");
    Wave {
        peaks: model.bytes("VoicePeaks").filter(|_| has_voice),
        written: model.int("VoiceColumns"),
        ms_per_peak: model.int("VoiceMsPerColumn"),
        view_start: model.int("ViewStartMs") - model.int("VoiceStartMs"),
        view_length: model.int("ViewLengthMs").max(1),
        cue_in: model.int("VoiceTrimInMs"),
        cue_out: if is_live { 0 } else { model.int("VoiceTrimOutMs") },
        dims_outside: !is_live && has_voice,
        empty_text: if is_live { "la prise se dessine ici" } else { empty_text }.into(),
        ..unset_voice()
    }
}

/// Onde de la voix avant tout modele.
pub fn unset_voice() -> Wave {
    Wave {
        is_normalized: false,
        ..Wave::of_editor("Voice")
    }
}

/// Onde d'un element : ce qui est hors de son debut et de sa fin est eteint.
pub fn unset_element(tone: &str) -> Wave {
    Wave {
        dims_outside: true,
        empty_text: "forme d'onde non disponible".into(),
        ..Wave::of_editor(tone)
    }
}

pub fn draw(tree: &Tree, painter: &mut Painter, id: ElementId, bounds: Rect) {
    let own = Instrument { tree, id };
    fill(painter, &own.brush("Brush.Layer1"), bounds, 0.0);
    let background = own.brush("Brush.Bg");
    for lane in super::lanes(tree, id, bounds.size()) {
        if lane.height > 0.0 {
            fill(painter, &background, lane, 0.0);
        }
    }
}

pub fn draw_over(tree: &Tree, painter: &mut Painter, id: ElementId, _: Rect) {
    let Some(timeline) = Timeline::new(tree, id) else { return };
    let zero = if timeline.is_over() {
        voice_over::draw_lanes(&timeline, painter);
        None
    } else {
        voice_track::draw_lanes(&timeline, painter);
        Some(timeline.model.int("RulerZeroMs"))
    };
    timeline.axis(painter, zero);
}

fn update(tree: &mut Tree, id: ElementId, change: impl FnOnce(&mut State)) {
    change(tree.behaviours.instruments.voices.entry(id).or_default());
    redraw_over(tree, id);
}

pub fn event(tree: &mut Tree, id: ElementId, event: &mut Event) {
    let Some(timeline) = Timeline::new(tree, id) else { return };
    let point = event.position_in(tree, id);
    let State { drag, hover } = timeline.state;
    match event.kind {
        EventKind::PointerPressed if event.is_down(PointerButton::Left) => {
            let Some((block, start)) = timeline.hit(point) else { return };
            let offset = timeline.ms(point.x) - start;
            if timeline.is_over() {
                voice_over::select(&timeline);
            } else {
                voice_track::select(&timeline, block);
            }
            update(tree, id, |state| state.drag = Some((block, offset)));
            tree.capture(Some(id));
            event.handled = true;
        }
        EventKind::PointerMoved => {
            if let Some((block, offset)) = drag {
                let start = timeline.ms(point.x) - offset;
                if timeline.is_over() {
                    voice_over::moved(&timeline, start);
                } else {
                    voice_track::moved(&timeline, block, start);
                }
                return;
            }
            let block = timeline.hit(point).map(|(block, _)| block);
            show_cursor(tree, id, if block.is_some() { "SizeWestEast" } else { "Arrow" });
            if block != hover {
                update(tree, id, |state| state.hover = block);
            }
        }
        EventKind::PointerReleased if drag.is_some() => {
            update(tree, id, |state| state.drag = None);
            tree.capture(None);
        }
        EventKind::PointerExited if hover.is_some() => update(tree, id, |state| state.hover = None),
        _ => {}
    }
}
