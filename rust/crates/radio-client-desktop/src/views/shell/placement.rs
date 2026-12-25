//! Ou s'ouvrent les fenetres du poste, et ce qu'on garde de leur place.

use std::cell::{Cell, RefCell};

use radio_client_core::client_config::WindowPlacementConfig;
use radio_ui::{
    registry::properties as p,
    tree::{Source, Tree},
    value::{Value, enums::WindowState},
    window::{PixelRect, ScreenInfo, WindowPlace},
};

/// Ou et comment ouvrir une fenetre. Sans position : centree par le systeme. La taille est celle hors plein ecran.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowOpening {
    pub is_maximized: bool,
    pub position: Option<(i32, i32)>,
    pub width: f64,
    pub height: f64,
}

impl WindowOpening {
    /// Donne a la racine d'une fenetre sa taille, son etat, et la position a demander.
    pub fn apply(&self, tree: &mut Tree) {
        let Some(root) = tree.root() else { return };
        tree.set_value(root, p::WIDTH, Source::Value(Value::Double(self.width)));
        tree.set_value(root, p::HEIGHT, Source::Value(Value::Double(self.height)));
        if self.position.is_some() {
            tree.set_value(root, p::WINDOW_STARTUP_LOCATION, Source::Value(Value::Enum(0)));
        }
        if self.is_maximized {
            tree.set_window_state(WindowState::Maximized);
        }
    }
}

impl From<&WindowPlacementConfig> for WindowOpening {
    fn from(place: &WindowPlacementConfig) -> Self {
        Self {
            is_maximized: place.maximized,
            position: Some((place.x, place.y)),
            width: place.width,
            height: place.height,
        }
    }
}

/// La barre de titre (milieu du haut de la fenetre) tombe sur un ecran : la fenetre reste attrapable a la souris.
pub fn is_on_screen(place: &WindowPlacementConfig, screens: &[ScreenInfo]) -> bool {
    screens.iter().any(|screen| {
        let x = place.x + (place.width * screen.scale / 2.0) as i32;
        let y = place.y + (12.0 * screen.scale) as i32;
        screen.work_area.contains(x, y)
    })
}

/// La fenetre principale. Premiere ouverture : elle profite de tout l'ecran. Ensuite : la place laissee a la derniere fermeture, tant qu'elle tombe sur un
/// ecran branche.
pub mod main_window {
    use super::*;

    pub const WIDTH: f64 = 1600.0;
    pub const HEIGHT: f64 = 900.0;
    pub const MIN_WIDTH: f64 = 1280.0;
    pub const MIN_HEIGHT: f64 = 720.0;

    /// `screens` : les ecrans branches, le principal en premier.
    pub fn decide(saved: Option<&WindowPlacementConfig>, screens: &[ScreenInfo]) -> WindowOpening {
        let is_large = |place: &&WindowPlacementConfig| place.width >= MIN_WIDTH && place.height >= MIN_HEIGHT;
        if let Some(place) = saved.filter(is_large).filter(|place| is_on_screen(place, screens)) {
            return place.into();
        }
        let (width, height) = screens
            .first()
            .map_or((WIDTH, HEIGHT), |screen| fit(screen, (WIDTH, HEIGHT), (MIN_WIDTH, MIN_HEIGHT)));
        WindowOpening {
            is_maximized: true,
            position: None,
            width,
            height,
        }
    }
}

/// La fenetre d'un ecran qu'on vient de detacher : en plein ecran sur un autre ecran que celui de la fenetre principale, le moins occupe par les autres
/// fenetres detachees. Un seul ecran branche : une fenetre normale, centree, a deplacer a la main.
pub mod detached_window {
    use super::*;

    pub const WIDTH: f64 = 1400.0;
    pub const HEIGHT: f64 = 860.0;
    /// Le plus petit espace que les ecrans connaissent dans la coquille (1280 × 720 moins le rail et les bandes), plus la barre de titre.
    pub const MIN_WIDTH: f64 = 1196.0;
    pub const MIN_HEIGHT: f64 = 690.0;

    /// Vrai avec l'ouverture : la fenetre va sur un autre ecran. `main` et `busy` : zones utiles des ecrans de la fenetre principale et des fenetres deja
    /// detachees (une par fenetre).
    pub fn decide(main: Option<PixelRect>, screens: &[ScreenInfo], busy: &[PixelRect]) -> (WindowOpening, bool) {
        let fit = |screen: &ScreenInfo| fit(screen, (WIDTH, HEIGHT), (MIN_WIDTH, MIN_HEIGHT));
        let others = screens.iter().filter(|screen| Some(screen.work_area) != main);
        let Some(target) = others.min_by_key(|screen| busy.iter().filter(|area| **area == screen.work_area).count()) else {
            let (width, height) = screens.first().map_or((WIDTH, HEIGHT), fit);
            let opening = WindowOpening {
                is_maximized: false,
                position: None,
                width,
                height,
            };
            return (opening, false);
        };
        let (width, height) = fit(target);
        // Centree sur cet ecran : c'est sur lui que le systeme la met en plein ecran, et la qu'elle revient en quittant le plein ecran.
        let opening = WindowOpening {
            is_maximized: true,
            position: Some(centered(target, width, height)),
            width,
            height,
        };
        (opening, true)
    }
}

fn fit(screen: &ScreenInfo, wanted: (f64, f64), least: (f64, f64)) -> (f64, f64) {
    let area = screen.work_area;
    let within = |wanted: f64, size: i32, least: f64| wanted.min(f64::from(size) / screen.scale).max(least);
    (within(wanted.0, area.width, least.0), within(wanted.1, area.height, least.1))
}

fn centered(screen: &ScreenInfo, width: f64, height: f64) -> (i32, i32) {
    let area = screen.work_area;
    let middle = |start: i32, size: i32, wanted: f64| start + (f64::from(size) - wanted * screen.scale) as i32 / 2;
    (middle(area.x, area.width, width), middle(area.y, area.height, height))
}

/// Suit la taille et la position d'une fenetre hors plein ecran : ce qu'elle retrouve en quittant le plein ecran.
#[derive(Debug)]
pub struct PlaceTracker {
    normal: RefCell<WindowPlacementConfig>,
    is_positioned: Cell<bool>,
    is_maximized: Cell<bool>,
    screen: Cell<Option<ScreenInfo>>,
}

impl PlaceTracker {
    pub fn new(opening: &WindowOpening) -> Self {
        let (x, y) = opening.position.unwrap_or_default();
        Self {
            normal: RefCell::new(WindowPlacementConfig {
                x,
                y,
                width: opening.width,
                height: opening.height,
                maximized: opening.is_maximized,
            }),
            is_positioned: Cell::new(opening.position.is_some()),
            is_maximized: Cell::new(opening.is_maximized),
            screen: Cell::default(),
        }
    }

    /// La fenetre a bouge, change de taille ou d'etat ; `screen` : celui ou elle est.
    pub fn remember(&self, place: WindowPlace, screen: Option<ScreenInfo>) {
        self.is_maximized.set(place.state == WindowState::Maximized);
        if screen.is_some() {
            self.screen.set(screen);
        }
        if place.state == WindowState::Normal {
            let mut normal = self.normal.borrow_mut();
            (normal.x, normal.y, normal.width, normal.height) = (place.x, place.y, place.width, place.height);
            self.is_positioned.set(true);
        }
    }

    /// La place a garder.
    pub fn capture(&self) -> WindowPlacementConfig {
        let mut place = self.normal.borrow().clone();
        place.maximized = self.is_maximized.get();
        // Jamais sortie du plein ecran depuis la premiere ouverture : centree, sur l'ecran qui l'affiche.
        if !self.is_positioned.get()
            && let Some(screen) = self.screen.get()
        {
            (place.x, place.y) = centered(&screen, place.width, place.height);
        }
        place
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(x: i32, width: i32, height: i32, scale: f64) -> ScreenInfo {
        let area = PixelRect { x, y: 0, width, height };
        ScreenInfo {
            bounds: area,
            work_area: area,
            scale,
            is_primary: x == 0,
        }
    }

    const FULL_HD: (i32, i32, i32, f64) = (0, 1920, 1040, 1.0);

    fn screens(list: &[(i32, i32, i32, f64)]) -> Vec<ScreenInfo> {
        list.iter()
            .map(|&(x, width, height, scale)| screen(x, width, height, scale))
            .collect()
    }

    fn place(x: i32, y: i32, width: f64, height: f64) -> WindowPlacementConfig {
        WindowPlacementConfig {
            x,
            y,
            width,
            height,
            maximized: false,
        }
    }

    #[test]
    fn the_first_opening_fills_the_screen_and_keeps_a_normal_size_that_fits_it() {
        let big = main_window::decide(None, &screens(&[FULL_HD]));
        assert!(big.is_maximized);
        assert_eq!(big.position, None);
        assert_eq!((big.width, big.height), (1600.0, 900.0));
        // 1920 × 1080 a 150 % : 1280 × 693 utiles ; la taille normale ne descend pas sous le minimum de la fenetre.
        let scaled = main_window::decide(None, &screens(&[(0, 1920, 1040, 1.5)]));
        assert!(scaled.is_maximized);
        assert_eq!((scaled.width, scaled.height), (1280.0, 720.0));
    }

    #[test]
    fn the_saved_place_comes_back_when_its_title_bar_is_on_a_connected_screen() {
        let mut saved = place(100, 50, 1400.0, 800.0);
        let opening = main_window::decide(Some(&saved), &screens(&[FULL_HD]));
        assert!(!opening.is_maximized);
        assert_eq!((opening.position, opening.width, opening.height), (Some((100, 50)), 1400.0, 800.0));
        saved.maximized = true;
        assert!(main_window::decide(Some(&saved), &screens(&[FULL_HD])).is_maximized);
        let two = screens(&[FULL_HD, (1920, 2560, 1400, 1.0)]);
        let there = place(2000, 20, 1600.0, 900.0);
        assert_eq!(main_window::decide(Some(&there), &two).position, Some((2000, 20)));
    }

    #[test]
    fn an_unplugged_screen_or_an_impossible_size_falls_back_to_the_first_opening() {
        let opening = main_window::decide(Some(&place(2000, 20, 1600.0, 900.0)), &screens(&[FULL_HD]));
        assert!(opening.is_maximized);
        assert_eq!(opening.position, None);
        assert!(main_window::decide(Some(&place(0, 0, 300.0, 200.0)), &screens(&[FULL_HD])).is_maximized);
    }

    #[test]
    fn the_window_goes_maximized_to_a_screen_other_than_the_main_window_one() {
        let two = screens(&[FULL_HD, (1920, 2560, 1400, 1.0)]);
        let (main, second) = (two[0].work_area, two[1].work_area);
        let (opening, is_other) = detached_window::decide(Some(main), &two, &[]);
        assert!(is_other && opening.is_maximized);
        let (x, y) = opening.position.unwrap();
        assert!(second.contains(x, y));
        assert_eq!((opening.width, opening.height), (1400.0, 860.0));
        // La fenetre principale est sur le second ecran : la fenetre detachee va sur l'autre.
        let (x, y) = detached_window::decide(Some(second), &two, &[]).0.position.unwrap();
        assert!(main.contains(x, y));
    }

    #[test]
    fn the_least_busy_screen_is_chosen_and_its_scaling_is_respected() {
        let three = screens(&[FULL_HD, (1920, 2560, 1400, 1.0), (4480, 1920, 1040, 1.5)]);
        let (opening, _) = detached_window::decide(Some(three[0].work_area), &three, &[three[1].work_area]);
        let (x, y) = opening.position.unwrap();
        assert!(three[2].work_area.contains(x, y));
        assert_eq!((opening.width, opening.height), (1280.0, 1040.0 / 1.5));
    }

    #[test]
    fn a_single_screen_gives_a_normal_window_centered_by_the_system() {
        let one = screens(&[FULL_HD]);
        let (opening, is_other) = detached_window::decide(Some(one[0].work_area), &one, &[]);
        assert!(!is_other && !opening.is_maximized);
        assert_eq!(opening.position, None);
    }

    #[test]
    fn the_place_kept_is_the_one_outside_full_screen() {
        let moved = |x, state| WindowPlace {
            x,
            y: 30,
            width: 1500.0,
            height: 850.0,
            state,
        };
        let one = screen(0, 1920, 1040, 1.0);
        // Jamais sortie du plein ecran : centree sur l'ecran qui l'affiche.
        let tracker = PlaceTracker::new(&main_window::decide(None, &[one]));
        tracker.remember(moved(0, WindowState::Maximized), Some(one));
        let kept = tracker.capture();
        assert!(kept.maximized);
        assert_eq!((kept.x, kept.y, kept.width, kept.height), (160, 70, 1600.0, 900.0));
        tracker.remember(moved(200, WindowState::Normal), Some(one));
        tracker.remember(moved(0, WindowState::Maximized), Some(one));
        let kept = tracker.capture();
        assert!(kept.maximized);
        assert_eq!((kept.x, kept.y, kept.width, kept.height), (200, 30, 1500.0, 850.0));
        tracker.remember(moved(200, WindowState::Normal), None);
        assert!(!tracker.capture().maximized);
    }
}
