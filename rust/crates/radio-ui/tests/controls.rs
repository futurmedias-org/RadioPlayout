//! Ce que les controles font sans que le client C# ait a le montrer : durees, gestionnaires, raccourcis, presse-papiers.

mod common;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use radio_ui::{
    bindable,
    input::{Clipboard, EventKind, FocusMethod, Gesture, Modifiers, Phase, PointerButton},
    model::{Command, Observable, ToValue},
    registry::properties as p,
    tree::{ElementId, Source, Tree},
    value::{Point, Size, Value},
};

const SIZE: Size = Size {
    width: 400.0,
    height: 300.0,
};

fn open(content: &str) -> Tree {
    let mut tree = common::open_text(SIZE, content, |_| {});
    tree.advance(Duration::ZERO);
    tree
}

fn named(tree: &Tree, name: &str) -> ElementId {
    tree.find_name(tree.root().unwrap(), name)
        .unwrap_or_else(|| panic!("« {name} » introuvable"))
}

fn key(tree: &mut Tree, gesture: &str) -> bool {
    let gesture = Gesture::parse(gesture).unwrap();
    let handled = tree.key_down(gesture.key, gesture.modifiers);
    tree.key_up(gesture.key, gesture.modifiers);
    handled
}

fn click(tree: &mut Tree, x: f64, y: f64) {
    let (window, at) = (tree.root().unwrap(), Point::new(x, y));
    tree.pointer_moved(window, at, Modifiers::NONE);
    tree.pointer_pressed(window, at, PointerButton::Left, Modifiers::NONE);
    tree.pointer_released(window, at, PointerButton::Left, Modifiers::NONE);
}

fn millis(count: u64) -> Duration {
    Duration::from_millis(count)
}

#[test]
fn a_hovered_button_fades_to_its_color_unless_motion_is_reduced() {
    let mut tree =
        open(r#"<Button x:Name="Go" Content="Aller" Width="100" Height="40" HorizontalAlignment="Left" VerticalAlignment="Top" />"#);
    let button = named(&tree, "Go");
    let part = tree.template_part(button, "PART_ContentPresenter").unwrap();
    let color = |tree: &Tree| tree.value(part, p::BACKGROUND).as_brush().unwrap().color();
    let window = tree.root().unwrap();
    let hover = |tree: &mut Tree, x: f64| tree.pointer_moved(window, Point::new(x, 20.0), radio_ui::input::Modifiers::NONE);

    let still = color(&tree);
    hover(&mut tree, 20.0);
    let hovered = color(&tree);
    assert_ne!(still, hovered);
    hover(&mut tree, 300.0);
    assert_eq!(color(&tree), still);

    tree.ui().set_reduced_motion(false);
    tree.advance(Duration::ZERO);
    hover(&mut tree, 20.0);
    assert_eq!(color(&tree), still);
    tree.advance(millis(60));
    let middle = color(&tree);
    assert!(middle != still && middle != hovered, "{middle:?}");
    // Repartir en chemin repart de la couleur qu'on voit.
    hover(&mut tree, 300.0);
    assert_eq!(color(&tree), middle);
    tree.advance(millis(130));
    assert_eq!(color(&tree), still);
    // Rien ne tourne plus : aucune image n'est attendue.
    assert_eq!(tree.tick(radio_ui::model::Dispatcher::now()), None);
}

#[test]
fn a_transition_ends_even_when_nobody_sees_it() {
    let mut tree = open(
        r#"<Border x:Name="Box" IsVisible="False" Opacity="1"><Border.Transitions><Transitions><DoubleTransition Property="Opacity" Duration="0:0:0.2" /></Transitions></Border.Transitions></Border>"#,
    );
    let id = named(&tree, "Box");
    assert_eq!(tree.double(id, p::OPACITY), 1.0);
    tree.set_current(id, p::OPACITY, Value::Double(0.0));
    tree.advance(millis(100));
    let middle = tree.double(id, p::OPACITY);
    assert!((0.4..0.6).contains(&middle), "{middle}");
    tree.advance(millis(100));
    assert_eq!(tree.double(id, p::OPACITY), 0.0);
}

/// L'ecran de connexion du poste, en petit : Entree dans un champ lance la commande, tant qu'elle est permise.
struct LoginViewModel {
    server: Observable<String>,
    login: Command,
    logins: Cell<u32>,
}

bindable!(LoginViewModel { server, login });

const LOGIN: &str = r#"
<TextBox x:Name="Server" Width="200" Height="32" Text="{Binding Server}">
  <TextBox.KeyBindings><KeyBinding Gesture="Enter" Command="{Binding Login}" /></TextBox.KeyBindings>
</TextBox>"#;

fn login() -> (Tree, Rc<LoginViewModel>) {
    let model = Rc::new_cyclic(|this| LoginViewModel {
        server: Observable::default(),
        login: Command::new(this, |model: &LoginViewModel| model.logins.set(model.logins.get() + 1))
            .when(this, |model| !model.server.with(String::is_empty)),
        logins: Cell::new(0),
    });
    let mut tree = open(LOGIN);
    let root = tree.root().unwrap();
    tree.set_value(root, p::DATA_CONTEXT, Source::Value(model.to_value()));
    tree.advance(Duration::ZERO);
    let field = named(&tree, "Server");
    tree.focus(field, FocusMethod::Unspecified, Modifiers::NONE);
    (tree, model)
}

#[test]
fn a_key_binding_runs_its_command_when_it_can() {
    let (mut tree, model) = login();
    key(&mut tree, "Enter");
    assert_eq!(model.logins.get(), 0);
    tree.text_input("poste");
    key(&mut tree, "Ctrl+Enter");
    assert_eq!(model.logins.get(), 0);
    assert!(key(&mut tree, "Enter"));
    assert_eq!(model.logins.get(), 1);
}

#[test]
fn undo_goes_back_to_the_view_model() {
    let (mut tree, model) = login();
    model.server.set("studio");
    tree.advance(Duration::ZERO);
    key(&mut tree, "End");
    tree.text_input("-1");
    assert_eq!(model.server.get(), "studio-1");
    key(&mut tree, "Ctrl+Z");
    assert_eq!(model.server.get(), "studio");
    key(&mut tree, "Ctrl+Y");
    assert_eq!(model.server.get(), "studio-1");
}

#[test]
fn text_goes_through_the_clipboard_of_the_system() {
    #[derive(Default)]
    struct System(RefCell<String>);

    impl Clipboard for System {
        fn text(&self) -> Option<String> {
            Some(self.0.borrow().clone())
        }

        fn set_text(&self, text: &str) {
            text.clone_into(&mut self.0.borrow_mut());
        }
    }

    let (mut tree, model) = login();
    let system = Rc::new(System::default());
    tree.set_clipboard(system.clone());
    tree.text_input("été");
    key(&mut tree, "Ctrl+A");
    key(&mut tree, "Ctrl+X");
    assert_eq!((model.server.get(), system.0.borrow().as_str()), (String::new(), "été"));
    system.set_text("http://poste\nsuite");
    key(&mut tree, "Ctrl+V");
    // Un champ d'une ligne ne garde que la premiere.
    assert_eq!(model.server.get(), "http://poste");
}

#[test]
fn views_call_their_handlers_and_the_window_sees_keys_first() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let mut tree = common::open_text(
        SIZE,
        r#"<StackPanel PointerPressed="OnPressed"><Button x:Name="Go" Content="Aller" Height="40" Click="OnGo" /><Border Background="Black" Height="40" /></StackPanel>"#,
        |ui| {
            for name in ["OnPressed", "OnGo"] {
                let log = log.clone();
                ui.set_handler(&format!("Vue.{name}"), move |_, _, _| log.borrow_mut().push(name));
            }
        },
    );
    tree.advance(Duration::ZERO);
    // Un bouton prend l'appui : le panneau ne voit que celui d'a cote.
    click(&mut tree, 20.0, 20.0);
    assert_eq!(log.take(), ["OnGo"]);
    click(&mut tree, 20.0, 60.0);
    assert_eq!(log.take(), ["OnPressed"]);

    // Les raccourcis du poste passent avant le controle qui a le focus (`KeyRouter`).
    let (window, go) = (tree.root().unwrap(), named(&tree, "Go"));
    let seen = log.clone();
    tree.add_handler(window, EventKind::KeyDown, Phase::Tunnel, false, move |_, _, event| {
        if event.modifiers.contains(Modifiers::CONTROL) {
            seen.borrow_mut().push("raccourci");
            event.handled = true;
        }
    });
    tree.focus(go, FocusMethod::Tab, Modifiers::NONE);
    key(&mut tree, "Ctrl+Enter");
    assert_eq!(log.take(), ["raccourci"]);
    key(&mut tree, "Enter");
    assert_eq!(log.take(), ["OnGo"]);
}

#[test]
fn an_access_key_presses_its_button() {
    let log = Rc::new(Cell::new(0));
    let count = log.clone();
    let mut tree = common::open_text(SIZE, r#"<Button Content="_Valider" Click="OnGo" />"#, |ui| {
        ui.set_handler("Vue.OnGo", move |_, _, _| count.set(count.get() + 1));
    });
    tree.advance(Duration::ZERO);
    key(&mut tree, "Alt+V");
    assert_eq!(log.get(), 1);
    key(&mut tree, "V");
    assert_eq!(log.get(), 1);
}
