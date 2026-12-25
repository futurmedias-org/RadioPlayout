//! Une vraie fenetre, sur un vrai serveur X : ce que l'ecran montre est ce que l'arbre dessine, apres des gestes faits par le serveur lui-meme.
//!
//! Sans ecran, cet essai passe sans rien verifier ; `xvfb-run -a cargo test -p radio-ui --test window` lui en donne un. Il n'a pas le cadre d'essai habituel : une
//! fenetre se cree sur le fil principal.

mod common;

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some() {
        x11::run_at_each_scale();
        return;
    }
    println!("fenetre : pas d'ecran X, rien n'est verifie");
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::{
        cell::{Cell, RefCell},
        path::PathBuf,
        rc::Rc,
        time::Duration,
    };

    use radio_ui::{
        input::Clipboard,
        model::{Dispatcher, delay},
        registry::properties as p,
        tree::{ElementId, Source, Tree},
        value::{Size, Value, enums::WindowState},
        window::{self, SystemClipboard, WindowFrame, WindowId, WindowOptions, Windows},
    };
    use skia_safe::{AlphaType, Color, ColorType, Data, IPoint, ISize, Image, ImageInfo, Paint, Surface};
    use x11rb::{
        connection::Connection,
        protocol::{
            xproto::{ConfigureWindowAux, ConnectionExt as _, ImageFormat, InputFocus, KeyButMask, Window},
            xtest::ConnectionExt as _,
        },
        rust_connection::RustConnection,
    };

    const SIZE: Size = Size::new(420.0, 240.0);
    const CORNER: (i32, i32) = (40, 30);
    /// Taille que le serveur donne ensuite a la fenetre.
    const LARGER: Size = Size::new(500.0, 300.0);
    /// Echelle que `winit` lit a la place de celle du serveur.
    const SCALE: &str = "WINIT_X11_SCALE_FACTOR";
    const PRESS: (u8, u8) = (4, 5);
    const KEY: (u8, u8) = (2, 3);

    const CONTENT: &str = r#"
        <DockPanel>
          <Border x:Name="Bar" DockPanel.Dock="Top" Height="44" Background="{StaticResource Brush.Layer1}"/>
          <StackPanel Margin="12" Spacing="8">
            <TextBox x:Name="Champ" CaretBlinkInterval="0:0:0"/>
            <ComboBox x:Name="Choix" SelectedIndex="0" Width="160">
              <ComboBoxItem Content="Automatique"/>
              <ComboBoxItem Content="Assisté"/>
              <ComboBoxItem Content="Direct"/>
            </ComboBox>
            <TextBlock x:Name="Horloge" Text="0"/>
          </StackPanel>
        </DockPanel>"#;

    /// La souris et le clavier du serveur, et ce qu'il montre.
    struct Server {
        connection: RustConnection,
        root: Window,
        scale: f64,
        /// La fenetre de l'essai.
        window: Cell<Window>,
    }

    impl Server {
        fn open() -> Self {
            let (connection, screen) = x11rb::connect(None).unwrap();
            let root = connection.setup().roots[screen].root;
            let scale = std::env::var(SCALE).unwrap().parse().unwrap();
            Self {
                connection,
                root,
                scale,
                window: Cell::new(root),
            }
        }

        fn send(&self, kind: u8, detail: u8, x: i32, y: i32) {
            let at = |length: i32| i16::try_from(length).unwrap();
            self.connection
                .xtest_fake_input(kind, detail, 0, self.root, at(x), at(y), 0)
                .unwrap()
                .check()
                .unwrap();
        }

        fn pixels(&self, length: f64) -> i32 {
            (length * self.scale).round() as i32
        }

        /// Deplace la souris a un point de la fenetre.
        fn point(&self, x: f64, y: f64) {
            self.send(6, 0, CORNER.0 + self.pixels(x), CORNER.1 + self.pixels(y));
        }

        fn click(&self, x: f64, y: f64) {
            self.point(x, y);
            self.send(PRESS.0, 1, 0, 0);
            self.send(PRESS.1, 1, 0, 0);
        }

        fn key(&self, symbol: u32) {
            let code = self.code(symbol);
            self.send(KEY.0, code, 0, 0);
            self.send(KEY.1, code, 0, 0);
        }

        /// Une touche avec Ctrl.
        fn shortcut(&self, letter: char) {
            const CONTROL: u32 = 0xFFE3;
            self.send(KEY.0, self.code(CONTROL), 0, 0);
            self.key(letter.into());
            self.send(KEY.1, self.code(CONTROL), 0, 0);
        }

        /// Touche qui porte un symbole X. Une lettre et sa touche Maj ont le meme code.
        fn code(&self, symbol: u32) -> u8 {
            let setup = self.connection.setup();
            let (first, last) = (setup.min_keycode, setup.max_keycode);
            let map = self
                .connection
                .get_keyboard_mapping(first, last - first + 1)
                .unwrap()
                .reply()
                .unwrap();
            let index = map.keysyms.iter().position(|known| *known == symbol).unwrap();
            first + u8::try_from(index / usize::from(map.keysyms_per_keycode)).unwrap()
        }

        /// Sans gestionnaire de fenetres, personne ne donne le clavier a la fenetre.
        fn give_keyboard(&self) {
            let children = self.connection.query_tree(self.root).unwrap().reply().unwrap().children;
            self.window.set(*children.last().unwrap());
            let focus = (self.connection).set_input_focus(InputFocus::PARENT, self.window.get(), x11rb::CURRENT_TIME);
            focus.unwrap().check().unwrap();
        }

        fn resize(&self, size: Size) {
            let (width, height) = (self.pixels(size.width) as u32, self.pixels(size.height) as u32);
            let size = ConfigureWindowAux::new().width(width).height(height);
            self.connection.configure_window(self.window.get(), &size).unwrap().check().unwrap();
        }

        fn is_button_held(&self) -> bool {
            let pointer = self.connection.query_pointer(self.root).unwrap().reply().unwrap();
            pointer.mask.contains(KeyButMask::BUTTON1)
        }

        /// Ce que l'ecran montre de la fenetre.
        fn image(&self, size: Size) -> Image {
            let (width, height) = (self.pixels(size.width) as u16, self.pixels(size.height) as u16);
            let (x, y) = (CORNER.0 as i16, CORNER.1 as i16);
            let image = self.connection.get_image(ImageFormat::Z_PIXMAP, self.root, x, y, width, height, !0);
            let data = image.unwrap().reply().unwrap().data;
            let info = ImageInfo::new(
                ISize::new(width.into(), height.into()),
                ColorType::BGRA8888,
                AlphaType::Opaque,
                None,
            );
            Image::from_raster_data(&info, Data::new_copy(&data), usize::from(width) * 4).unwrap()
        }
    }

    /// L'arbre et ses fenetres surgies, dessines d'un coup.
    fn drawn(tree: &mut Tree) -> Image {
        let base = super::common::draw(tree);
        let mut all = Surface::new_raster_n32_premul(base.dimensions()).unwrap();
        all.canvas().draw_image(&base, IPoint::default(), None);
        for popup in tree.windows().into_iter().skip(1) {
            let bounds = tree.popup_bounds(popup).unwrap();
            let scale = tree.scale();
            let size = ((bounds.width * scale).ceil() as i32, (bounds.height * scale).ceil() as i32);
            let mut surface = Surface::new_raster_n32_premul(size).unwrap();
            surface.canvas().clear(Color::TRANSPARENT);
            tree.draw_window(popup, surface.canvas());
            let corner = IPoint::new((bounds.x * scale).round() as i32, (bounds.y * scale).round() as i32);
            all.canvas().draw_image(surface.image_snapshot(), corner, Some(&Paint::default()));
        }
        all.image_snapshot()
    }

    /// Une fenetre ouverte et ses gestes.
    struct Scene {
        windows: Windows,
        id: WindowId,
        server: Server,
    }

    impl Scene {
        /// Laisse a la fenetre le temps de recevoir les gestes et de les montrer.
        async fn settle(&self) {
            delay(Duration::from_millis(300)).await;
        }

        /// Fait quelque chose sur l'arbre et en rend le resultat.
        async fn read<T: 'static>(&self, run: impl FnOnce(&mut Tree) -> T + 'static) -> T {
            let result = Rc::new(RefCell::new(None));
            let slot = result.clone();
            self.windows.run(self.id, move |tree| *slot.borrow_mut() = Some(run(tree)));
            loop {
                delay(Duration::from_millis(5)).await;
                if let Some(result) = result.borrow_mut().take() {
                    return result;
                }
            }
        }

        /// L'ecran est au pixel pres ce que l'arbre dessine.
        async fn check(&self, moment: &str) {
            let expected = self.read(drawn).await;
            let shown = self.server.image(self.read(|tree| super::common::window_size(tree)).await);
            let difference = super::common::compare_images(&shown, &expected);
            println!(
                "fenetre, {moment} : {} pixels differents sur {}",
                difference.pixels, difference.total
            );
            if difference.pixels > 0 {
                save(&shown, moment, "ecran");
                save(&expected, moment, "arbre");
            }
            assert_eq!(difference.pixels, 0, "{moment} : {difference:?}");
        }
    }

    fn save(image: &Image, moment: &str, side: &str) {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("fenetre-{moment}-{side}.png"));
        let data = image.encode_to_data(skia_safe::EncodedImageFormat::PNG).unwrap();
        std::fs::write(path, data.as_bytes()).unwrap();
    }

    fn named(tree: &Tree, name: &str) -> ElementId {
        tree.find_name(tree.root().unwrap(), name).unwrap()
    }

    fn text(tree: &Tree, name: &str) -> String {
        tree.value(named(tree, name), p::TEXT).display()
    }

    async fn play(scene: Scene, may_close: Rc<Cell<bool>>, asked: Rc<Cell<u32>>) {
        let Scene { windows, id, server } = &scene;
        scene.settle().await;
        server.give_keyboard();
        scene.settle().await;
        assert!(windows.is_active(*id));
        let place = windows.place(*id).unwrap();
        assert_eq!(
            (place.x, place.y, place.width, place.height),
            (CORNER.0, CORNER.1, SIZE.width, SIZE.height)
        );
        assert_eq!(windows.screens().len(), 1);
        scene.check("ouverte").await;

        // Le champ prend le clavier, et les touches y ecrivent.
        server.click(100.0, 75.0);
        for symbol in "radio".chars().chain(['1']) {
            server.key(symbol.into());
        }
        scene.settle().await;
        assert_eq!(scene.read(|tree| text(tree, "Champ")).await, "radio1");
        // Retour arriere.
        server.key(0xFF08);
        scene.settle().await;
        assert_eq!(scene.read(|tree| text(tree, "Champ")).await, "radio");
        scene.check("texte").await;
        // Par le presse-papiers du systeme, qu'un autre programme lit aussi.
        for letter in ['a', 'c', 'v', 'v'] {
            server.shortcut(letter);
        }
        scene.settle().await;
        assert_eq!(scene.read(|tree| text(tree, "Champ")).await, "radioradio");
        assert_eq!(SystemClipboard::default().text().as_deref(), Some("radio"));

        // Une liste s'ouvre dans l'image de la fenetre, et se choisit a la souris.
        server.click(80.0, 115.0);
        scene.settle().await;
        assert_eq!(scene.read(|tree| tree.windows().len()).await, 2);
        scene.check("liste").await;
        let line = |tree: &mut Tree| tree.popup_bounds(tree.windows()[1]).unwrap();
        let bounds = scene.read(line).await;
        server.click(80.0, bounds.y + bounds.height * 5.0 / 6.0);
        scene.settle().await;
        let chosen = |tree: &mut Tree| (tree.windows().len(), tree.value(named(tree, "Choix"), p::SELECTED_INDEX));
        assert_eq!(scene.read(chosen).await, (1, Value::Int(2)));
        scene.check("choix").await;

        // Une horloge ne fait redessiner qu'elle.
        for count in 1..=25 {
            let show = move |tree: &mut Tree| {
                let clock = named(tree, "Horloge");
                tree.set_value(clock, p::TEXT, Source::Value(Value::text(&count.to_string())));
            };
            windows.run(*id, show);
            delay(Duration::from_millis(20)).await;
        }
        scene.check("horloge").await;

        server.resize(LARGER);
        scene.settle().await;
        let place = windows.place(*id).unwrap();
        assert_eq!((place.width, place.height), (LARGER.width, LARGER.height));
        scene.check("agrandie").await;

        // La barre de titre d'Avalonia, puis la fermeture, que l'application refuse d'abord.
        let edge = LARGER.width - 20.0;
        server.point(edge, 15.0);
        scene.settle().await;
        scene.check("survol de la croix").await;
        server.click(edge, 15.0);
        scene.settle().await;
        assert_eq!((asked.get(), windows.all().len()), (1, 1));
        assert!(!server.is_button_held());
        assert_eq!(scene.read(|tree| tree.window_state()).await, WindowState::Normal);
        may_close.set(true);
        server.click(edge, 15.0);
        scene.settle().await;
        // La derniere fenetre s'est fermee : la boucle s'arrete avant ce point.
        unreachable!("la fenetre ne s'est pas fermee");
    }

    /// L'echelle se lit au demarrage : un programme pour chacune.
    pub fn run_at_each_scale() {
        if std::env::var_os(SCALE).is_some() {
            run();
            return;
        }
        for scale in ["1", "1.5"] {
            println!("echelle {scale}");
            let program = std::env::current_exe().unwrap();
            let status = std::process::Command::new(program).env(SCALE, scale).status().unwrap();
            assert!(status.success(), "echelle {scale} : {status}");
        }
    }

    fn run() {
        let may_close = Rc::new(Cell::new(false));
        let asked = Rc::new(Cell::new(0));
        let closed = Rc::new(Cell::new(false));
        let (allow, count, end) = (may_close.clone(), asked.clone(), closed.clone());
        let start = move |windows: &Windows| {
            let mut tree = super::common::open_text(SIZE, CONTENT, |_| {});
            let root = tree.root().unwrap();
            for (property, value) in [
                (p::WINDOW_TITLE, Value::text("Essai")),
                (p::WINDOW_EXTENDS_CLIENT_AREA, Value::Bool(true)),
                (p::WINDOW_TITLE_BAR_HEIGHT, Value::Double(44.0)),
            ] {
                tree.set_value(root, property, Source::Value(value));
            }
            let bar = named(&tree, "Bar");
            radio_ui::attach_title_bar(&mut tree, bar);
            let (may_close, asked) = (allow.clone(), count.clone());
            let options = WindowOptions {
                position: Some(CORNER),
                frame: WindowFrame::Drawn,
                on_closing: Some(Box::new(move || {
                    asked.set(asked.get() + 1);
                    may_close.get()
                })),
                on_closed: Some(Box::new(move || end.set(true))),
                ..WindowOptions::default()
            };
            let id = windows.open(tree, options);
            let scene = Scene {
                windows: windows.clone(),
                id,
                server: Server::open(),
            };
            Dispatcher::spawn(play(scene, allow, count));
        };
        window::run(start).unwrap_or_else(|error| panic!("{error}"));
        assert!(closed.get(), "la fenetre s'est arretee sans se fermer");
        assert_eq!(asked.get(), 2);
        println!("fenetre : essai passe");
    }
}
