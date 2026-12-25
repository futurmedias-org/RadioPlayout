//! Les fenetres vues du poste : celles du systeme, ou celles d'un test.

use std::rc::Rc;

use radio_ui::{
    tree::Tree,
    window::{ScreenInfo, WindowId, WindowOptions, Windows},
};

pub trait WindowSystem {
    fn open(&self, tree: Tree, options: WindowOptions) -> Rc<dyn OpenWindow>;
    /// Ecrans branches, le principal en premier.
    fn screens(&self) -> Vec<ScreenInfo>;
    /// Ferme tout sans rien demander et finit le programme.
    fn quit(&self);
}

pub trait OpenWindow {
    fn run(&self, run: Box<dyn FnOnce(&mut Tree)>);
    /// Passe devant et prend le clavier.
    fn activate(&self);
    /// Demande la fermeture, qui peut etre refusee.
    fn request_close(&self);
    fn close(&self);
    fn is_active(&self) -> bool;
    fn screen(&self) -> Option<ScreenInfo>;
}

struct SystemWindow {
    windows: Windows,
    id: WindowId,
}

impl WindowSystem for Windows {
    fn open(&self, tree: Tree, options: WindowOptions) -> Rc<dyn OpenWindow> {
        Rc::new(SystemWindow {
            windows: self.clone(),
            id: Windows::open(self, tree, options),
        })
    }

    fn screens(&self) -> Vec<ScreenInfo> {
        Windows::screens(self)
    }

    fn quit(&self) {
        Windows::quit(self);
    }
}

impl OpenWindow for SystemWindow {
    fn run(&self, run: Box<dyn FnOnce(&mut Tree)>) {
        self.windows.run(self.id, run);
    }

    fn activate(&self) {
        self.windows.activate(self.id);
    }

    fn request_close(&self) {
        self.windows.request_close(self.id);
    }

    fn close(&self) {
        self.windows.close(self.id);
    }

    fn is_active(&self) -> bool {
        self.windows.is_active(self.id)
    }

    fn screen(&self) -> Option<ScreenInfo> {
        self.windows.screen_of(self.id)
    }
}
