//! Transitions d'un element (`<Transitions>`).

use std::rc::Rc;

/// Une propriete dont les changements glissent.
#[derive(Debug, Clone, PartialEq)]
pub struct Transition {
    /// Nom de la propriete, sans son proprietaire.
    pub property: Rc<str>,
    /// Durees, en secondes.
    pub delay: f64,
    pub duration: f64,
    pub easing: Easing,
}

/// Courbe d'une transition ; celles dont les themes et l'application se servent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Easing {
    Linear,
    CubicEaseOut,
}
