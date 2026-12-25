//! Joue les gestes d'un fichier `.input` sur une vue, comme `reference-ui --input` les joue dans le client C#, et compare ce qu'on voit a chaque etape.

use std::{
    collections::BTreeSet,
    fmt::Write,
    path::{Path, PathBuf},
    time::Duration,
};

use radio_ui::{
    input::{Gesture, Modifiers, PointerButton},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::Point,
};
use skia_safe::{Color, Data, Image, Surface};

use super::{Tolerance, describe_window, image_difference, instrument_scene::Scene, line_differences, rounding};

/// Temps que l'outil de reference laisse passer avant chaque releve.
const BEFORE_SHOT: Duration = Duration::from_millis(360);

/// Texte qu'une scene ecrit dans son « Journal ».
type Journal = Box<dyn Fn(&mut Tree)>;

pub struct Player {
    pub tree: Tree,
    folder: PathBuf,
    name: String,
    /// Fenetre qui recoit les gestes de la souris : 0 la principale, 1 la premiere fenetre surgie.
    target: usize,
    pointer: Point,
    held: Modifiers,
    tolerance: Tolerance,
    /// Ce que la scene ecrit avant chaque comparaison.
    journal: Option<Journal>,
    instruments: Scene,
    pub failures: String,
}

impl Player {
    pub fn new(mut tree: Tree, folder: &Path, name: &str) -> Self {
        let instruments = Scene::attach(&mut tree);
        tree.advance(Duration::from_millis(100));
        Self {
            tree,
            folder: folder.to_owned(),
            name: name.to_owned(),
            target: 0,
            pointer: Point::default(),
            held: Modifiers::NONE,
            tolerance: rounding(),
            journal: None,
            instruments,
            failures: String::new(),
        }
    }

    /// Admet que des pixels different : ceux que la FreeType du systeme dessine autrement.
    pub fn allowing(mut self, tolerance: Tolerance) -> Self {
        self.tolerance.pixels += tolerance.pixels;
        self.tolerance.delta = self.tolerance.delta.max(tolerance.delta);
        self
    }

    pub fn writing(mut self, journal: Option<impl Fn(&mut Tree) + 'static>) -> Self {
        self.journal = journal.map(|journal| Box::new(journal) as Journal);
        self
    }

    /// Joue tout le fichier `.input` du meme nom.
    pub fn run(&mut self) {
        let path = self.folder.join(format!("{}.input", self.name));
        let script = std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{} : {error}", path.display()));
        for line in script
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
        {
            self.play(line);
        }
    }

    pub fn play(&mut self, line: &str) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let button = match words.last() {
            Some(&"right") => PointerButton::Right,
            Some(&"middle") => PointerButton::Middle,
            _ => PointerButton::Left,
        };
        let number = |index: usize| words[index].parse::<f64>().unwrap();
        match words[0] {
            "move" => self.move_to(number(1), number(2)),
            "down" => self.press(button),
            "up" => self.release(button),
            "click" => {
                self.move_to(number(1), number(2));
                self.settle();
                self.press(button);
                self.settle();
                // Un clic dure toujours un peu : le bouton a commence a s'enfoncer.
                self.tree.advance(Duration::from_millis(16));
                self.release(button);
            }
            "wheel" => {
                let delta = Point::new(number(1), number(2));
                self.tree.pointer_wheel(self.window(), self.pointer, delta, self.held);
            }
            "key" => {
                self.key(words[1], true);
                self.settle();
                self.key(words[1], false);
            }
            "keydown" => self.key(words[1], true),
            "keyup" => self.key(words[1], false),
            "text" => {
                self.tree.text_input(&line[5..]);
            }
            "compose" => {
                self.tree.set_preedit(line.get(8..).unwrap_or_default(), None);
            }
            "hold" => {
                self.held = words
                    .get(1)
                    .map_or(Modifiers::NONE, |held| Gesture::parse(&format!("{held}+A")).unwrap().modifiers)
            }
            "on" => self.target = words[1].parse().unwrap(),
            "wait" => self.tree.advance(Duration::from_millis(words[1].parse().unwrap())),
            "set" => self.instruments.set(&mut self.tree, &line[4..]),
            "shot" => self.compare(words[1], true),
            "state" => self.compare(words[1], false),
            other => panic!("commande inconnue : {other}"),
        }
        self.settle();
    }

    /// Laisse l'interface finir son tour et dessine une image, comme l'outil de reference entre deux gestes : le survol se refait la ou l'image a change.
    fn settle(&mut self) {
        self.instruments.follow(&mut self.tree);
        self.tree.advance(Duration::ZERO);
        for window in self.tree.windows() {
            let mut surface = self.surface(window);
            if self.tree.root() == Some(window) {
                self.tree.redraw(surface.canvas(), Color::BLACK);
            } else {
                self.tree.redraw_window(window, surface.canvas(), Color::BLACK);
            }
        }
        self.tree.advance(Duration::ZERO);
    }

    fn window(&self) -> ElementId {
        // Celle ou le bouton a ete enfonce a pu se fermer ; une autre qui manque est deja signalee par la derniere comparaison.
        self.tree.windows().get(self.target).copied().or(self.tree.root()).unwrap()
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.pointer = Point::new(x, y);
        self.tree.pointer_moved(self.window(), self.pointer, self.held);
    }

    fn press(&mut self, button: PointerButton) {
        self.tree.pointer_pressed(self.window(), self.pointer, button, self.held);
    }

    fn release(&mut self, button: PointerButton) {
        let window = self.window();
        self.tree.pointer_released(window, self.pointer, button, self.held);
    }

    fn key(&mut self, text: &str, is_down: bool) {
        let gesture = Gesture::parse(text).unwrap_or_else(|| panic!("touche inconnue : {text}"));
        let modifiers = gesture.modifiers | self.held;
        if is_down {
            self.tree.key_down(gesture.key, modifiers);
        } else {
            self.tree.key_up(gesture.key, modifiers);
        }
    }

    fn compare(&mut self, shot: &str, with_image: bool) {
        self.tree.advance(BEFORE_SHOT);
        if let Some(journal) = &self.journal {
            journal(&mut self.tree);
        }
        self.settle();
        // L'outil de reference redessine tout avant de regarder, ce qui refait le survol.
        for window in self.tree.windows() {
            self.draw(window);
        }
        self.tree.advance(Duration::ZERO);
        let errors = self.tree.ui().take_errors();
        assert!(errors.is_empty(), "{} {shot} : {errors:?}", self.name);
        let prefix = format!("{}-{shot}", self.name);
        let reference = std::fs::read_to_string(self.folder.join(format!("{prefix}.layout"))).unwrap();
        // Chaque fenetre surgie commence par une ligne `popup x y`.
        let mut parts: Vec<(Option<&str>, Vec<&str>)> = vec![(None, Vec::new())];
        for line in reference.lines() {
            match line.strip_prefix("popup ") {
                Some(place) => parts.push((Some(place), Vec::new())),
                None => parts.last_mut().unwrap().1.push(line),
            }
        }
        for (_, lines) in &mut parts {
            drop_unrealized(lines);
        }
        let windows = self.tree.windows();
        if windows.len() != parts.len() {
            let _ = writeln!(self.failures, "{prefix} : {} fenetres au lieu de {}", windows.len(), parts.len());
        }
        for (rank, (window, (place, mut expected))) in windows.into_iter().zip(parts).enumerate() {
            let is_text = |line: &&str| line.starts_with("texte ");
            let texts: Vec<&str> = expected.iter().filter(|line| is_text(line)).map(|line| line.trim_end()).collect();
            expected.retain(|line| !is_text(line));
            let found = self.texts(window);
            if found != texts {
                let _ = writeln!(
                    self.failures,
                    "{prefix}, fenetre {rank} :\n  {}\n      obtenu\n  {}",
                    texts.join("\n  "),
                    found.join("\n  ")
                );
            }
            if let Some(place) = place {
                let origin = self.tree.window_origin(window);
                let found = format!("{} {}", origin.x, origin.y);
                if found != place {
                    let _ = writeln!(self.failures, "{prefix}, fenetre {rank} : en {found} au lieu de {place}");
                }
            }
            let found = describe_window(&self.tree, window);
            let mut lines: Vec<&str> = found.iter().map(String::as_str).collect();
            drop_unrealized(&mut lines);
            let found: Vec<String> = lines.into_iter().map(str::to_owned).collect();
            if std::env::var_os("RADIO_UI_SHOW").is_some_and(|wanted| wanted == *shot) {
                println!("{prefix}, fenetre {rank} :\n{}", found.join("\n"));
            }
            let differences = line_differences(&expected, &found);
            let states = self.state_differences(window, &expected);
            if !differences.is_empty() || !states.is_empty() {
                let _ = writeln!(self.failures, "{prefix}, fenetre {rank} :\n{differences}{states}");
            }
            if with_image {
                let suffix = if rank == 0 { String::new() } else { format!(".{rank}") };
                let image = self.draw(window);
                let expected = std::fs::read(self.folder.join(format!("{prefix}{suffix}.png"))).unwrap();
                let expected = Image::from_encoded(Data::new_copy(&expected)).unwrap();
                if image.dimensions() != expected.dimensions() {
                    let _ = writeln!(
                        self.failures,
                        "{prefix}{suffix} : image de {:?} au lieu de {:?}",
                        image.dimensions(),
                        expected.dimensions()
                    );
                    continue;
                }
                let difference = image_difference(&image, &self.folder.join(format!("{prefix}{suffix}.png")));
                println!(
                    "{prefix}{suffix} : {} pixels, {} differents (ecart {})",
                    difference.total, difference.pixels, difference.delta
                );
                if difference.pixels > self.tolerance.pixels || difference.delta > self.tolerance.delta {
                    let _ = writeln!(self.failures, "{prefix}{suffix} : image differente {difference:?}");
                }
            }
        }
    }

    /// Champs de texte d'une fenetre : curseur, selection (en unites UTF-16) et texte.
    fn texts(&self, window: ElementId) -> Vec<String> {
        let tree = &self.tree;
        let (mut boxes, mut blocks, mut pending) = (Vec::new(), Vec::new(), vec![window]);
        while let Some(id) = pending.pop() {
            pending.extend(tree.element(id).visual_children.iter().rev());
            let is_box = tree.is_a(id, t::TEXT_BOX);
            if !is_box && !tree.is_a(id, t::SELECTABLE_TEXT_BLOCK) {
                continue;
            }
            let text = tree.value(id, p::TEXT);
            let text = text.as_text().unwrap_or_default();
            let units = |property| text[..tree.value(id, property).as_int().unwrap() as usize].encode_utf16().count();
            let (start, end) = (units(p::SELECTION_START), units(p::SELECTION_END));
            if is_box {
                let text = text.replace('\r', "\\r").replace('\n', "\\n");
                boxes.push(
                    format!("texte {} {start} {end} {text}", units(p::CARET_INDEX))
                        .trim_end()
                        .to_owned(),
                );
            } else {
                blocks.push(format!("texte - {start} {end} {text}"));
            }
        }
        boxes.extend(blocks);
        boxes
    }

    /// Pseudo-classes : celles que le fichier cite quelque part doivent etre posees exactement aux memes endroits.
    fn state_differences(&self, window: ElementId, expected: &[&str]) -> String {
        let classes =
            |line: &str| -> BTreeSet<String> { line.split(' ').filter(|word| word.starts_with(':')).map(str::to_owned).collect() };
        let mut known: BTreeSet<String> = expected.iter().flat_map(|line| classes(line)).collect();
        known.extend([":selected", ":checked", ":pressed", ":open", ":disabled"].map(str::to_owned));
        let mut report = String::new();
        let mut elements = Vec::new();
        let mut pending = vec![window];
        while let Some(id) = pending.pop() {
            let element = self.tree.element(id);
            let is_adorner_layer = &*self.tree.registry().type_info(element.type_id).name == "AdornerLayer";
            if is_adorner_layer && element.visual_children.is_empty() {
                continue;
            }
            elements.push(id);
            if !self.tree.is_visible(id) {
                continue;
            }
            let mut children = self.tree.element(id).visual_children.clone();
            if &*self.tree.registry().type_info(self.tree.element(id).type_id).name == "DataGridRowsPresenter" {
                children.retain(|row| self.tree.is_visible(*row));
                children.sort_by(|a, b| self.tree.bounds(*a).y.total_cmp(&self.tree.bounds(*b).y));
            }
            pending.extend(children.iter().rev());
        }
        for (id, line) in elements.into_iter().zip(expected) {
            if line.ends_with(" cache") {
                continue;
            }
            let mut wanted = classes(line);
            let stored = &self.tree.element(id).pseudo_classes;
            let mut found: BTreeSet<String> = (known.iter().filter(|class| self.tree.has_class(id, class)).cloned())
                .chain(stored.iter().map(|class| class.to_string()))
                .collect();
            // La grille C# oublie de prevenir les autres cellules que la courante quand leur ligne est choisie. Aucun style ne le lit.
            if line.contains(" DataGridCell ") {
                found.remove(":selected");
                wanted.remove(":selected");
            }
            if found != wanted && report.lines().count() < 12 {
                let _ = writeln!(report, "  {line}\n      obtenu {found:?}");
            }
        }
        report
    }

    fn draw(&mut self, window: ElementId) -> Image {
        let mut surface = self.surface(window);
        self.tree.draw_window(window, surface.canvas());
        surface.image_snapshot()
    }

    /// Image noire de la taille d'une fenetre.
    fn surface(&self, window: ElementId) -> Surface {
        let size = self.tree.bounds(window).size();
        let scale = self.tree.scale();
        let pixels = |length: f64| (length * scale).ceil() as i32;
        let mut surface = Surface::new_raster_n32_premul((pixels(size.width).max(1), pixels(size.height).max(1))).unwrap();
        surface.canvas().clear(Color::BLACK);
        surface
    }
}

/// Une pile virtualisee ou une grille gardent les conteneurs sortis de la vue, caches, et range les autres dans l'ordre ou ils sont arrives ; radio-ui retire les premiers
/// et range les autres dans l'ordre de la liste. Rien de cela ne se voit : on passe les uns, et on range les autres.
fn drop_unrealized(lines: &mut Vec<&str>) {
    let field = |line: &str, index: usize| line.split(' ').nth(index).and_then(|field| field.parse::<f64>().ok());
    let depth = |line: &str| field(line, 0).unwrap_or(0.0);
    let mut index = 0;
    while index < lines.len() {
        let own = depth(lines[index]);
        index += 1;
        if ![" VirtualizingStackPanel ", " DataGridRowsPresenter "]
            .iter()
            .any(|name| lines[index - 1].contains(name))
        {
            continue;
        }
        let end = (index..lines.len()).find(|at| depth(lines[*at]) <= own).unwrap_or(lines.len());
        let mut blocks: Vec<Vec<&str>> = Vec::new();
        for line in lines.drain(index..end) {
            if depth(line) <= own + 1.0 {
                blocks.push(Vec::new());
            }
            blocks.last_mut().unwrap().push(line);
        }
        blocks.retain(|block| !block[0].ends_with(" cache"));
        blocks.sort_by(|a, b| field(a[0], 4).unwrap().total_cmp(&field(b[0], 4).unwrap()));
        let sorted: Vec<&str> = blocks.into_iter().flatten().collect();
        lines.splice(index..index, sorted);
    }
}
