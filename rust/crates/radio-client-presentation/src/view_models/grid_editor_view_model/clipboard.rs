use super::{CellValue, GridEditorViewModel, cases, day_name};
use crate::shortcuts::shortcut_catalog;

impl GridEditorViewModel {
    pub fn has_clipboard(&self) -> bool {
        self.clipboard_text.with(|text| !text.is_empty())
    }

    pub fn context_copy_text(&self) -> String {
        let day = self.context_cell.with(|cell| cell.as_ref().map(|cell| cell.day_of_week));
        format!("Copier la journée · {}", day_name(day.unwrap_or_else(|| self.copy_from_day.get())))
    }

    pub fn context_paste_text(&self) -> String {
        if !self.has_clipboard() {
            return "Coller la journée (rien de copié)".to_owned();
        }
        let day = self.context_cell.with(|cell| cell.as_ref().map(|cell| cell.day_of_week));
        let day = day.unwrap_or_else(|| self.copy_to_day.get());
        format!("Coller {} sur {}", self.clipboard_text.get(), day_name(day))
    }

    fn day_keys(&self) -> impl Iterator<Item = (i32, usize)> + use<> {
        let rotations = self.rotations.len();
        (0..24).flat_map(move |hour| (0..rotations).map(move |rotation| (hour, rotation)))
    }

    /// Copie un jour sur un autre, toutes rotations comprises.
    pub(super) fn copy_day(&self, from: i32, to: i32) {
        for (hour, rotation) in self.day_keys() {
            let value = self.value((from, hour, rotation)).unwrap_or(CellValue::EMPTY);
            self.put((to, hour, rotation), value);
        }
        self.show_edits();
        self.set_status(
            format!("{} copié sur {} (toutes rotations)", day_name(from), day_name(to).to_lowercase()),
            false,
        );
    }

    /// Retient la journee, toutes rotations comprises.
    pub fn copy_day_of(&self, day: i32) {
        let copied = self
            .day_keys()
            .filter_map(|(hour, rotation)| Some(((hour, rotation), self.value((day, hour, rotation))?)));
        let copied: std::collections::BTreeMap<_, _> = copied.collect();
        let count = copied.len();
        self.copied.replace(Some(copied));
        self.copy_from_day.set(day);
        self.clipboard_text.set(day_name(day).to_lowercase());
        self.set_status(
            format!(
                "{} copié ({}, toutes rotations) : Coller sur un autre jour ({})",
                day_name(day),
                cases(count),
                shortcut_catalog::display("Ctrl+V")
            ),
            false,
        );
    }

    pub fn paste_day_to(&self, day: i32) {
        let Some(copied) = self.copied.borrow().clone() else {
            let copy = shortcut_catalog::display("Ctrl+C");
            self.set_status(format!("Rien à coller : copier d'abord une journée ({copy} ou clic droit)"), true);
            return;
        };
        for (hour, rotation) in self.day_keys() {
            let value = copied.get(&(hour, rotation)).copied().unwrap_or(CellValue::EMPTY);
            self.put((day, hour, rotation), value);
        }
        self.show_edits();
        self.set_status(
            format!(
                "{} collé sur {} (toutes rotations)",
                self.clipboard_text.get(),
                day_name(day).to_lowercase()
            ),
            false,
        );
    }

    pub(super) fn copy_cursor_day(&self) {
        match self.current_cell() {
            Some(cell) => self.copy_day_of(cell.day_of_week),
            None => self.set_status("Choisir une case : sa journée sera copiée", true),
        }
    }

    pub(super) fn paste_cursor_day(&self) {
        match self.current_cell() {
            Some(cell) => self.paste_day_to(cell.day_of_week),
            None => self.set_status("Choisir une case : la journée copiée se colle sur son jour", true),
        }
    }
}
