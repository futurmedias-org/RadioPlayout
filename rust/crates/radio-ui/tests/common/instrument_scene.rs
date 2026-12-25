//! Tient lieu de ViewModel aux instruments d'une scene, comme `InstrumentScene.cs` dans l'outil de reference : `set` pose leurs proprietes, leurs commandes
//! changent ce qu'elles designent, et le « Journal » en garde la trace.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use radio_ui::{
    instruments::{MarkerMove, MixHandleMove, VoiceTrackHandleMove, ZoomRequest},
    model::{Bindable, Command, Data, Observable, ToValue},
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::Value,
};

/// Modele d'une ligne de temps du voice track, dont les membres sont ceux qu'une scene pose.
#[derive(Default)]
struct Timeline(RefCell<HashMap<String, Rc<Observable<Value>>>>);

impl Timeline {
    /// Valeurs de depart des deux classes C#.
    fn new(is_over: bool) -> Self {
        let model = Self::default();
        let own: &[(&str, Value)] = if is_over {
            &[
                ("ViewLengthMs", Value::Int(30_000)),
                ("HostLabel", Value::text("Élément")),
                ("HostMsPerColumn", Value::Int(20)),
                ("DuckGain", Value::Double(1.0)),
            ]
        } else {
            &[
                ("ViewStartMs", Value::Int(-20_000)),
                ("ViewLengthMs", Value::Int(45_000)),
                ("PreviousMsPerColumn", Value::Int(20)),
                ("PreviousFadeMs", Value::Int(2000)),
                ("NextMsPerColumn", Value::Int(20)),
            ]
        };
        for (name, value) in own.iter().cloned().chain([("VoiceMsPerColumn", Value::Int(20))]) {
            model.assign(name, &value);
        }
        model
    }

    fn slot(&self, name: &str) -> Rc<Observable<Value>> {
        self.0.borrow_mut().entry(name.to_owned()).or_default().clone()
    }
}

impl Bindable for Timeline {
    fn type_name(&self) -> &'static str {
        "Timeline"
    }

    fn member(&self, name: &str) -> Option<Value> {
        Some(self.slot(name).get())
    }

    fn assign(&self, name: &str, value: &Value) -> bool {
        self.slot(name).set(value.clone());
        true
    }
}

/// Une commande faite par un instrument : lequel, laquelle, avec quel parametre.
type Done = (ElementId, String, Value);

#[derive(Default)]
pub struct Scene {
    instruments: Vec<ElementId>,
    models: HashMap<ElementId, Data>,
    journal: Option<ElementId>,
    lines: Vec<String>,
    done: Rc<RefCell<Vec<Done>>>,
}

fn kind_of(tree: &Tree, id: ElementId) -> String {
    tree.registry().type_info(tree.element(id).type_id).name.to_string()
}

impl Scene {
    pub fn attach(tree: &mut Tree) -> Self {
        let mut elements = vec![tree.root().unwrap()];
        let mut index = 0;
        while let Some(id) = elements.get(index).copied() {
            elements.extend(tree.element(id).logical_children.iter().copied());
            index += 1;
        }
        let mut scene = Self::default();
        for id in elements {
            let name = tree.element(id).name.clone();
            if name.as_deref() == Some("Journal") {
                scene.journal = Some(id);
            }
            if tree.value(id, p::TAG).display() != "instrument" {
                continue;
            }
            scene.instruments.push(id);
            let kind = kind_of(tree, id);
            if kind.starts_with("Voice") && name.as_deref() != Some("Vide") {
                let model = Data::new(Rc::new(Timeline::new(kind == "VoiceOverTimeline")));
                scene.models.insert(id, model.clone());
                put(tree, id, "Model", Value::Data(model));
            }
            for command in [
                "MarkerMoved",
                "DragEnded",
                "Seek",
                "Scrub",
                "SelectMarker",
                "Zoom",
                "Scroll",
                "CenterView",
                "HandleMoved",
                "SelectHandle",
                "MoveVoice",
                "Select",
            ] {
                let property = tree
                    .registry()
                    .find_property(tree.element(id).type_id, &format!("{command}Command"));
                let Some(property) = property else { continue };
                let done = scene.done.clone();
                let record = Command::from_fn(move |parameter| done.borrow_mut().push((id, command.to_owned(), parameter.clone())));
                tree.set_value(id, property, Source::Value(record.to_value()));
            }
        }
        scene
    }

    /// `Wave.CueInMs 5000` : `null` n'est rien, `onde 3000 7` des pics, `segments ...` et `lignes ...` des listes.
    pub fn set(&mut self, tree: &mut Tree, text: &str) {
        let (path, text) = text.split_once(' ').unwrap();
        let (element, name) = path.split_once('.').unwrap();
        let is_wanted = |id: &&ElementId| tree.element(**id).name.as_deref() == Some(element);
        let id = *self.instruments.iter().find(is_wanted).unwrap();
        let value = match text.split(' ').collect::<Vec<_>>()[..] {
            ["null"] => Value::Null,
            ["onde", count, seed] => {
                let seed: usize = seed.parse().unwrap();
                Value::Bytes((0..count.parse().unwrap()).map(|index| peak(index, seed)).collect())
            }
            ["silences", count, run] => {
                let run: usize = run.parse().unwrap();
                Value::Bytes((0..count.parse().unwrap()).map(|index: usize| (index / run % 2) as u8).collect())
            }
            ["lignes", ref rows @ ..] => Value::List(rows.iter().map(|row| Value::text(row)).collect()),
            ["segments", segments] => Value::List(segments.split(';').map(segment).collect()),
            _ => self.parse(tree, id, name, text),
        };
        self.assign(tree, id, name, value);
    }

    fn parse(&self, tree: &Tree, id: ElementId, name: &str, text: &str) -> Value {
        if self.models.contains_key(&id) {
            let boolean = text.to_lowercase().parse().map(Value::Bool);
            let number = text.parse().map(Value::Int).or_else(|_| text.parse().map(Value::Double));
            return boolean.or(number).unwrap_or_else(|_| Value::text(text));
        }
        let property = tree.registry().find_property(tree.element(id).type_id, name).unwrap();
        tree.registry().property(property).kind.parse(text).unwrap()
    }

    fn assign(&self, tree: &mut Tree, id: ElementId, name: &str, value: Value) {
        match self.models.get(&id) {
            Some(model) => {
                model.assign(name, &value);
            }
            None => put(tree, id, name, value),
        }
    }

    fn read(&self, tree: &Tree, id: ElementId, name: &str) -> i32 {
        let value = match self.models.get(&id) {
            Some(model) => model.member(name).unwrap_or_default(),
            None => tree.value(id, tree.registry().find_property(tree.element(id).type_id, name).unwrap()),
        };
        value.as_int().unwrap_or(0) as i32
    }

    /// Fait ce que les commandes recues demandent, et l'ecrit avec le curseur.
    pub fn follow(&mut self, tree: &mut Tree) {
        let done = std::mem::take(&mut *self.done.borrow_mut());
        let last = done.last().map(|(id, ..)| *id).or(self.instruments.first().copied());
        for (id, command, parameter) in done {
            self.apply(tree, id, &command, parameter);
        }
        if let (Some(journal), Some(id)) = (self.journal, last) {
            let lines = self.lines[self.lines.len().saturating_sub(4)..].join("\n");
            let text = format!("{lines}\ncurseur {}", tree.value(id, p::CURSOR).display());
            tree.set_value(journal, p::TEXT, Source::Value(Value::text(&text)));
        }
    }

    fn apply(&mut self, tree: &mut Tree, id: ElementId, command: &str, parameter: Value) {
        let move_to = |tree: &mut Tree, scene: &Self, start: i32| scene.assign(tree, id, "ViewStartMs", Value::Int(start.into()));
        let mut said = parameter.display();
        if let Value::Data(data) = &parameter {
            if let Some(MarkerMove { marker, ms, continuing }) = data.downcast().as_deref() {
                let continuing = if *continuing { "True" } else { "False" };
                said = format!("MarkerMove {{ Marker = {marker:?}, Ms = {ms}, Continuing = {continuing} }}");
                self.assign(tree, id, &format!("{marker:?}Ms"), Value::Int((*ms).into()));
            } else if let Some(MixHandleMove { handle, timeline_ms }) = data.downcast().as_deref() {
                said = format!("MixHandleMove {{ Handle = {handle:?}, TimelineMs = {timeline_ms} }}");
                let (name, ms) = if format!("{handle:?}") == "NextCueIn" {
                    let moved = timeline_ms - self.read(tree, id, "SegueMs");
                    ("NextCueInMs".to_owned(), self.read(tree, id, "NextCueInMs") - moved)
                } else {
                    (format!("{handle:?}Ms"), *timeline_ms)
                };
                self.assign(tree, id, &name, Value::Int(ms.into()));
            } else if let Some(VoiceTrackHandleMove { handle, axis_ms }) = data.downcast().as_deref() {
                said = format!("VoiceTrackHandleMove {{ Handle = {handle:?}, AxisMs = {axis_ms} }}");
                self.assign(tree, id, &format!("{handle:?}StartMs"), Value::Int((*axis_ms).into()));
            } else if let Some(ZoomRequest { factor, anchor_ms }) = data.downcast().as_deref() {
                let written = factor.to_string().replace('.', ",");
                said = format!("ZoomRequest {{ Factor = {written}, AnchorMs = {anchor_ms} }}");
                let start = f64::from(anchor_ms - self.read(tree, id, "ViewStartMs"));
                move_to(tree, self, anchor_ms - (start / factor) as i32);
                let length = f64::from(self.read(tree, id, "ViewLengthMs"));
                self.assign(tree, id, "ViewLengthMs", Value::Int((length / factor) as i64));
            }
        }
        let ms = parameter.as_int().unwrap_or(0) as i32;
        match command {
            "SelectMarker" | "SelectHandle" => {
                let name = command.replace("Select", "Selected");
                let value = self.parse(tree, id, &name, &said);
                self.assign(tree, id, &name, value);
            }
            "Scroll" => move_to(tree, self, self.read(tree, id, "ViewStartMs") + ms),
            "CenterView" => move_to(tree, self, ms - self.read(tree, id, "ViewLengthMs") / 2),
            "Seek" if kind_of(tree, id) == "PigeTimeline" => {
                said = format!("{:.0}", parameter.as_double().unwrap());
                self.assign(tree, id, "PositionMs", parameter);
            }
            "Seek" | "Scrub" => self.assign(tree, id, "PlayheadMs", parameter),
            "MoveVoice" => {
                let start = ms - self.read(tree, id, "VoiceTrimInMs");
                self.assign(tree, id, "VoiceStartMs", Value::Int(start.into()));
            }
            "Select" => self.assign(tree, id, "SelectedIndex", parameter),
            _ => {}
        }
        self.lines.push(format!("{command} {said}"));
    }
}

fn put(tree: &mut Tree, id: ElementId, name: &str, value: Value) {
    let property = tree.registry().find_property(tree.element(id).type_id, name);
    let property = property.unwrap_or_else(|| panic!("« {name} » inconnue"));
    tree.set_value(id, property, Source::Value(value));
}

/// La meme onde de demonstration que dans l'outil de reference.
fn peak(index: usize, seed: usize) -> u8 {
    ((index * 7919 % 97 + 20) * (30 + index / 40 * seed % 11 * 17) / 110) as u8
}

/// `Slot,0,0,600000,#3FA7D6,Brush.Cue,False` : genre, creneau, debut, fin, couleur, jeton et duree estimee.
fn segment(text: &str) -> Value {
    let fields: Vec<&str> = text.split(',').collect();
    let int = |index: usize| Value::Int(fields[index].parse().unwrap());
    let color = if fields[4].is_empty() {
        Value::Null
    } else {
        Value::text(fields[4])
    };
    let members = [
        ("Type", Value::text(fields[0])),
        ("SlotIndex", int(1)),
        ("StartMs", int(2)),
        ("EndMs", int(3)),
        ("ColorHex", color),
        ("BrushKey", Value::text(fields[5])),
        ("IsEstimated", Value::Bool(fields[6] == "True")),
    ];
    Value::Record(Rc::new(members.map(|(name, value)| (name.into(), value)).into()))
}
