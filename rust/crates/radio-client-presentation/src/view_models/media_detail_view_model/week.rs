//! Masque de diffusion hebdomadaire de la fiche : 24 lignes d'heures × 7 jours, lundi en premier.

use std::rc::Rc;

use radio_ui::{bindable, model::Observable};

/// Lundi … dimanche (0 = dimanche).
pub const DISPLAY_DAYS: [i32; 7] = [1, 2, 3, 4, 5, 6, 0];

pub fn day_name(day_of_week: i32) -> &'static str {
    match day_of_week {
        0 => "Dimanche",
        1 => "Lundi",
        2 => "Mardi",
        3 => "Mercredi",
        4 => "Jeudi",
        5 => "Vendredi",
        _ => "Samedi",
    }
}

/// Une case du masque (jour × heure locale).
#[derive(Debug)]
pub struct WeekCellViewModel {
    pub day_of_week: i32,
    pub hour: i32,
    /// Diffusable.
    pub is_on: Observable<bool>,
}

bindable!(WeekCellViewModel {
    day_of_week,
    hour,
    is_on,
    fn tooltip
});

impl WeekCellViewModel {
    pub fn tooltip(&self) -> String {
        let state = if self.is_on.get() { "diffusable" } else { "hors diffusion" };
        format!("{} {:02}h · {state}", day_name(self.day_of_week), self.hour)
    }
}

#[derive(Debug)]
pub struct WeekRowViewModel {
    pub hour: i32,
    pub label: String,
    pub cells: Vec<Rc<WeekCellViewModel>>,
}

bindable!(WeekRowViewModel { hour, label, cells });

/// En-tete d'un jour : un bouton « Lun »… qui ouvre ou ferme toute la colonne. Son infobulle dit en toutes lettres le jour et l'effet du prochain clic ; sans le
/// droit de modifier, un simple libelle dont l'infobulle dit pourquoi rien ne change.
#[derive(Debug)]
pub struct WeekDayHeaderViewModel {
    pub day_of_week: i32,
    pub can_edit: bool,
    cells: Vec<Rc<WeekCellViewModel>>,
}

bindable!(WeekDayHeaderViewModel {
    day_of_week,
    fn name,
    fn label,
    fn is_all_on,
    can_edit,
    fn hint
});

impl WeekDayHeaderViewModel {
    pub fn name(&self) -> &'static str {
        day_name(self.day_of_week)
    }

    /// « Lun », « Mar »…
    pub fn label(&self) -> &'static str {
        &self.name()[..3]
    }

    /// Colonne entierement ouverte : le prochain clic la ferme.
    pub fn is_all_on(&self) -> bool {
        self.cells.iter().all(|cell| cell.is_on.get())
    }

    pub fn hint(&self) -> String {
        let name = self.name();
        if self.can_edit {
            format!("{name} : {} les 24 heures", if self.is_all_on() { "fermer" } else { "ouvrir" })
        } else {
            format!("{name} : lecture seule, votre compte ne peut pas modifier le masque de diffusion")
        }
    }
}

pub(super) fn rows() -> Vec<Rc<WeekRowViewModel>> {
    let cell = |day_of_week, hour| {
        Rc::new(WeekCellViewModel {
            day_of_week,
            hour,
            is_on: Observable::new(true),
        })
    };
    let row = |hour| {
        Rc::new(WeekRowViewModel {
            hour,
            label: format!("{hour:02}h"),
            cells: DISPLAY_DAYS.into_iter().map(|day| cell(day, hour)).collect(),
        })
    };
    (0..24).map(row).collect()
}

pub(super) fn day_headers(rows: &[Rc<WeekRowViewModel>], can_edit: bool) -> Vec<Rc<WeekDayHeaderViewModel>> {
    let header = |(column, day_of_week): (usize, i32)| {
        Rc::new(WeekDayHeaderViewModel {
            day_of_week,
            can_edit,
            cells: rows.iter().map(|row| row.cells[column].clone()).collect(),
        })
    };
    DISPLAY_DAYS.into_iter().enumerate().map(header).collect()
}
