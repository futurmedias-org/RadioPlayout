//! Ce que `winit` ne dit pas, demande au systeme.

use winit::{event::KeyEvent, monitor::MonitorHandle, window::Window};

use super::PixelRect;
use crate::input::Key;

/// Tout l'ecran.
fn whole(monitor: &MonitorHandle) -> PixelRect {
    let (position, size) = (monitor.position(), monitor.size());
    PixelRect {
        x: position.x,
        y: position.y,
        width: size.width as i32,
        height: size.height as i32,
    }
}

#[cfg(not(windows))]
mod system {
    use super::{Key, KeyEvent, MonitorHandle, PixelRect, Window, whole};

    /// Place libre d'un ecran. Hors de Windows, tout l'ecran : le systeme garde lui-meme une fenetre hors de ses barres.
    pub fn work_area(monitor: &MonitorHandle) -> PixelRect {
        whole(monitor)
    }

    pub fn key(_event: &KeyEvent) -> Option<Key> {
        None
    }

    pub fn pointer_in(_window: &Window) -> Option<(i32, i32)> {
        None
    }
}

#[cfg(windows)]
#[path = "platform_windows.rs"]
mod system;

/// Place libre d'un ecran, sans la barre des taches.
pub fn work_area(monitor: &MonitorHandle) -> PixelRect {
    system::work_area(monitor)
}

/// Touche d'apres le code que Windows donne aux touches de ponctuation, qui change avec la disposition. `None` ailleurs.
pub fn key(event: &KeyEvent) -> Option<Key> {
    system::key(event)
}

/// Position de la souris dans le contenu d'une fenetre pendant un glisser venu du systeme, que `winit` ne donne pas. `None` si le systeme ne la dit pas.
pub fn pointer_in(window: &Window) -> Option<(i32, i32)> {
    system::pointer_in(window)
}
