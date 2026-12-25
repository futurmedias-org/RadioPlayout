//! Portage de `MarkerGrabTests.cs` : la prise d'un marqueur fait 24 px de large, 12 de chaque cote de son trait.
//!
//! L'onde fait 1000 px pour 100 s : un pixel vaut 100 ms. L'aspect des instruments est compare au client C# par `tests/input.rs`.

mod common;

use std::{cell::RefCell, rc::Rc, time::Duration};

use radio_ui::{
    input::{Modifiers, PointerButton},
    instruments::{CueMarker, MarkerMove, MixHandle},
    model::{Command, FromValue, ToValue},
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::{Point, Size, Value},
};

/// Dans l'onde, sous la bande des etiquettes.
const WAVE: f64 = 150.0;

struct Bench {
    tree: Tree,
    instrument: ElementId,
}

impl Bench {
    fn open(content: &str) -> Self {
        let mut tree = common::open_text(Size::new(1000.0, 300.0), content, |_| {});
        tree.advance(Duration::ZERO);
        let instrument = tree.find_name(tree.root().unwrap(), "It").unwrap();
        assert_eq!(tree.bounds(instrument).width, 1000.0);
        Self { tree, instrument }
    }

    fn cue(selected: &str) -> Self {
        Self::open(&format!(
            r#"<c:WaveformEditor xmlns:c="using:Radio.Client.Desktop.Controls" x:Name="It" DurationMs="100000" ViewLengthMs="100000" CueInMs="10000" SegueMs="50000" IntroEndMs="51600" CueOutMs="90000" SelectedMarker="{selected}" />"#
        ))
    }

    /// Ce que l'instrument envoie a une commande.
    fn record<T: FromValue + 'static>(&mut self, command: &str) -> Rc<RefCell<Vec<T>>> {
        let received = Rc::new(RefCell::new(Vec::new()));
        let sent = received.clone();
        let command_of = Command::from_fn(move |value| sent.borrow_mut().push(T::from_value(value).unwrap()));
        let tree = &mut self.tree;
        let property = tree
            .registry()
            .find_property(tree.element(self.instrument).type_id, command)
            .unwrap();
        tree.set_value(self.instrument, property, Source::Value(command_of.to_value()));
        received
    }

    fn window(&self) -> ElementId {
        self.tree.root().unwrap()
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.tree.pointer_moved(self.window(), Point::new(x, y), Modifiers::NONE);
        self.tree.advance(Duration::ZERO);
    }

    fn press(&mut self, x: f64, y: f64) {
        self.tree
            .pointer_pressed(self.window(), Point::new(x, y), PointerButton::Left, Modifiers::NONE);
    }

    fn release(&mut self, x: f64, y: f64) {
        self.tree
            .pointer_released(self.window(), Point::new(x, y), PointerButton::Left, Modifiers::NONE);
        self.tree.advance(Duration::ZERO);
    }

    fn click(&mut self, x: f64, y: f64) {
        self.press(x, y);
        self.release(x, y);
    }
}

#[test]
fn a_press_eleven_pixels_beside_a_flag_grabs_the_marker_instead_of_moving_the_cursor() {
    let mut bench = Bench::cue("CueIn");
    let selected = bench.record::<CueMarker>("SelectMarkerCommand");
    let seeks = bench.record::<i32>("SeekCommand");
    // Le debut est a 100 px.
    bench.click(111.0, WAVE);
    assert_eq!(*selected.borrow(), [CueMarker::CueIn]);
    assert!(seeks.borrow().is_empty());
    bench.click(88.5, WAVE);
    assert_eq!(selected.borrow().len(), 2);
}

#[test]
fn beyond_the_grab_zone_a_press_still_moves_the_cursor() {
    let mut bench = Bench::cue("CueIn");
    let selected = bench.record::<CueMarker>("SelectMarkerCommand");
    let seeks = bench.record::<i32>("SeekCommand");
    bench.click(114.0, WAVE);
    assert!(selected.borrow().is_empty());
    assert_eq!(*seeks.borrow(), [11_400]);
}

#[test]
fn between_two_close_markers_the_nearest_is_taken_and_a_tie_goes_to_the_chosen_one() {
    // L'enchainement est a 500 px, la fin d'intro a 516.
    for (chosen, x, taken) in [
        ("Segue", 506.0, CueMarker::Segue),
        ("Segue", 511.0, CueMarker::IntroEnd),
        ("Segue", 508.0, CueMarker::Segue),
        ("IntroEnd", 508.0, CueMarker::IntroEnd),
    ] {
        let mut bench = Bench::cue(chosen);
        let selected = bench.record::<CueMarker>("SelectMarkerCommand");
        bench.click(x, WAVE);
        assert_eq!(*selected.borrow(), [taken], "a {x} px, {chosen} choisi");
    }
}

#[test]
fn dragging_from_the_edge_of_the_grab_zone_moves_the_marker_and_the_hover_shows_the_grip() {
    let mut bench = Bench::cue("CueIn");
    let moves = bench.record::<Rc<MarkerMove>>("MarkerMovedCommand");
    let ends = bench.record::<Value>("DragEndedCommand");
    let cursor = |bench: &Bench| bench.tree.value(bench.instrument, p::CURSOR).display();
    bench.move_to(130.0, WAVE);
    assert_eq!(cursor(&bench), "Cross");
    bench.move_to(111.0, WAVE);
    assert_eq!(cursor(&bench), "SizeWestEast");

    bench.press(111.0, WAVE);
    bench.move_to(150.0, WAVE);
    bench.release(150.0, WAVE);
    let expected = MarkerMove {
        marker: CueMarker::CueIn,
        ms: 15_000,
        continuing: true,
    };
    assert_eq!(*moves.borrow(), [Rc::new(expected)]);
    assert_eq!(ends.borrow().len(), 1);
}

#[test]
fn mix_handles_have_the_same_grab_width() {
    let mut bench = Bench::open(
        r#"<c:MixTimeline xmlns:c="using:Radio.Client.Desktop.Controls" x:Name="It" ViewLengthMs="100000" PrevCueOutMs="70000" SegueMs="50000" PrevFadeEndMs="60000" NextFadeEndMs="50000" />"#,
    );
    let selected = bench.record::<MixHandle>("SelectHandleCommand");
    // La fin du precedent est a 700 px, languette en haut de sa piste.
    bench.click(711.0, 20.0);
    assert_eq!(*selected.borrow(), [MixHandle::PrevCueOut]);
}
