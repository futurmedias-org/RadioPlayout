//! Transitions (`Animatable.Transitions`) : une valeur qui change n'arrive pas d'un coup, elle glisse depuis celle qu'on voit.
//!
//! La valeur glisse la ou elle est calculee : tout ce qui la lit (dessin, place d'une fenetre surgie) voit donc la meme. L'horloge est celle du
//! `Dispatcher` ; `Tree::tick` fait avancer les transitions en cours, image par image.

use std::time::Duration;

use super::{ElementId, Tree};
use crate::{
    model::Dispatcher,
    reactive,
    registry::{PropertyId, properties as p},
    value::{Brush, Color, CornerRadius, Easing, Matrix, Transition, Value},
};

/// Temps entre deux images d'une transition.
const FRAME: Duration = Duration::from_micros(16_667);

/// Valeur d'une propriete qui a une transition.
#[derive(Debug)]
pub(super) struct Animated {
    property: PropertyId,
    /// Valeur que donnent les styles, le fichier ou le programme.
    target: Value,
    run: Option<Run>,
}

#[derive(Debug)]
struct Run {
    from: Value,
    transition: Transition,
    /// Heure de la premiere image ; vide tant qu'elle n'est pas passee.
    start: Option<Duration>,
}

impl Run {
    fn progress(&self, now: Duration) -> f64 {
        let Some(start) = self.start else { return 0.0 };
        let elapsed = now.saturating_sub(start).as_secs_f64() - self.transition.delay;
        if elapsed < 0.0 {
            0.0
        } else if self.transition.duration <= 0.0 {
            1.0
        } else {
            (elapsed / self.transition.duration).min(1.0)
        }
    }
}

impl Animated {
    fn shown(&self, now: Duration) -> Value {
        match &self.run {
            Some(run) => interpolate(&run.from, &self.target, run.transition.easing.ease(run.progress(now))),
            None => self.target.clone(),
        }
    }
}

impl Tree {
    /// Valeur montree a la place de celle qui vient d'etre calculee.
    pub(super) fn slide(&self, id: ElementId, property: PropertyId, target: Value) -> Value {
        if !self.registry().property(property).can_slide {
            return target;
        }
        let transition = self.transition(id, property);
        let mut animated = self.element(id).animated.borrow_mut();
        let known = animated.iter().position(|animated| animated.property == property);
        let Some(transition) = transition else {
            if let Some(known) = known {
                animated.swap_remove(known);
            }
            return target;
        };
        let Some(known) = known else {
            // Le premier calcul est l'entree dans l'arbre : rien ne glisse.
            self.follow_changes(id, property);
            animated.push(Animated {
                property,
                target: target.clone(),
                run: None,
            });
            return target;
        };
        let now = Dispatcher::now();
        let animated = &mut animated[known];
        if animated.target != target {
            animated.run = Some(Run {
                from: animated.shown(now),
                transition,
                start: None,
            });
            animated.target = target;
            self.sliding.borrow_mut().push((id, property));
        }
        animated.shown(now)
    }

    /// Transition d'une propriete, si les styles de l'element lui en donnent une.
    fn transition(&self, id: ElementId, property: PropertyId) -> Option<Transition> {
        if !self.has_transitions(id) {
            return None;
        }
        let Value::Transitions(all) = self.value(id, p::TRANSITIONS) else {
            return None;
        };
        let name = &self.registry().property(property).name;
        all.iter().rev().find(|transition| transition.property == *name).cloned()
    }

    /// Fait avancer les transitions en cours. Rend l'heure de la prochaine image.
    pub(crate) fn advance_transitions(&mut self, now: Duration) -> Option<Duration> {
        let sliding = self.sliding.take();
        let mut kept = Vec::with_capacity(sliding.len());
        for (id, property) in sliding {
            let Some(element) = self.get(id) else { continue };
            let mut animated = element.animated.borrow_mut();
            let Some(animated) = animated.iter_mut().find(|animated| animated.property == property) else {
                continue;
            };
            let Some(run) = &mut animated.run else { continue };
            let is_new = run.start.is_none();
            let start = *run.start.get_or_insert(now);
            let end = start + Duration::from_secs_f64(run.transition.delay + run.transition.duration);
            if now >= end {
                animated.run = None;
            } else if !kept.contains(&(id, property)) {
                kept.push((id, property));
            }
            if !is_new || now >= end {
                self.source_changed(id, property);
            }
        }
        let next = (!kept.is_empty()).then_some(now + FRAME);
        self.sliding.borrow_mut().extend(kept);
        next
    }

    /// Refait les valeurs a transition perimees sans attendre que le dessin les lise : une transition commence avec le changement, meme cachee.
    pub(crate) fn start_transitions(&mut self) {
        for (id, property) in self.take_slide_queue() {
            if self.get(id).is_some() {
                reactive::untracked(|| self.value(id, property));
            }
        }
    }
}

/// Valeur entre deux autres. Celles qui ne se melangent pas changent au milieu.
fn interpolate(from: &Value, to: &Value, progress: f64) -> Value {
    let mix = |a: f64, b: f64| a + (b - a) * progress;
    match (from, to) {
        (Value::Double(a), Value::Double(b)) => Value::Double(mix(*a, *b)),
        (Value::Brush(a), Value::Brush(b)) => Value::Brush(Brush::with_opacity(
            mix_colors(a.color(), b.color(), progress),
            mix(a.opacity(), b.opacity()),
        )),
        (Value::CornerRadius(a), Value::CornerRadius(b)) => Value::CornerRadius(CornerRadius {
            top_left: mix(a.top_left, b.top_left),
            top_right: mix(a.top_right, b.top_right),
            bottom_right: mix(a.bottom_right, b.bottom_right),
            bottom_left: mix(a.bottom_left, b.bottom_left),
        }),
        // Une transformation absente vaut l'identite. Le theme n'anime que des echelles et des translations, qui se melangent terme a terme.
        (Value::Transform(_) | Value::Null, Value::Transform(_) | Value::Null) if from != to && progress < 1.0 => {
            let matrix = |value: &Value| match value {
                Value::Transform(matrix) => *matrix,
                _ => Matrix::IDENTITY,
            };
            Value::Transform(matrix(from).mix(&matrix(to), progress))
        }
        _ if progress >= 0.5 => to.clone(),
        _ => from.clone(),
    }
}

/// `ColorAnimator.InterpolateCore` : le melange se fait en lumiere, et non sur les valeurs codees.
fn mix_colors(from: Color, to: Color, progress: f64) -> Color {
    let decode = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let encode = |v: f64| {
        if v <= 0.003_130_8 {
            v * 12.92
        } else {
            v.powf(1.0 / 2.4) * 1.055 - 0.055
        }
    };
    let byte = |v: f64| (v * 255.0).round_ties_even() as u8;
    let light = |a: u8, b: u8| {
        let a = decode(a);
        byte(encode(a + progress * (decode(b) - a)))
    };
    let alpha = |a: u8, b: u8| {
        let a = f64::from(a) / 255.0;
        byte(a + progress * (f64::from(b) / 255.0 - a))
    };
    Color {
        a: alpha(from.a, to.a),
        r: light(from.r, to.r),
        g: light(from.g, to.g),
        b: light(from.b, to.b),
    }
}

impl Easing {
    fn ease(self, progress: f64) -> f64 {
        match self {
            Self::Linear => progress,
            Self::CubicEaseOut => (progress - 1.0).powi(3) + 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_mix_like_light() {
        let (black, white) = (Color::from_argb(0xff00_0000), Color::from_argb(0xffff_ffff));
        assert_eq!(mix_colors(black, white, 0.0), black);
        assert_eq!(mix_colors(black, white, 1.0), white);
        // La moitie de la lumiere est plus claire que la moitie du code.
        assert_eq!(mix_colors(black, white, 0.5).r, 188);
    }

    #[test]
    fn easings_start_and_end_on_the_values() {
        for easing in [Easing::Linear, Easing::CubicEaseOut] {
            assert_eq!((easing.ease(0.0), easing.ease(1.0)), (0.0, 1.0));
        }
        assert!(Easing::CubicEaseOut.ease(0.25) > 0.5);
    }
}
