//! Clavier de la mediatheque.

use radio_ui::model::Command;

use super::{MediaLibraryScreenViewModel, press};
use crate::{
    library::MoveTargetPickerViewModel,
    shell::shortcut_map::normalize,
    shortcuts::{KeyChord, KeyModifiers},
    view_models::MediaDetailViewModel,
};

/// Un geste grise prend aussi sa touche.
fn run(command: &Command) -> bool {
    press(command);
    true
}

impl MediaLibraryScreenViewModel {
    pub(super) fn on_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        let key = normalize(&chord.key);
        let plain = chord.modifiers == KeyModifiers::NONE;
        let ctrl = chord.modifiers == KeyModifiers::CONTROL;

        if self.is_category_prompt_open.get() {
            return match key {
                "Escape" if plain => run(&self.cancel_category_prompt_command),
                "Return" if plain => run(&self.create_category_command),
                // Les touches des lignes ne partent pas derriere la fenetre.
                _ => matches!(key, "Delete" | "F2" | "F5" | "F6") && !in_text_input,
            };
        }
        if self.is_folder_prompt_open.get() {
            return match key {
                "Escape" if plain => run(&self.cancel_folder_prompt_command),
                "Return" if plain => run(&self.create_folder_command),
                _ => false,
            };
        }
        if let Some(picker) = self.move_picker.get() {
            return move_picker_key(&picker, key, plain, in_text_input);
        }
        if self.focus_in_tree_filter.get() && in_text_input {
            return plain && self.tree_filter_key(key);
        }
        if let Some(sheet) = self.sheet.get() {
            return self.sheet_key(&sheet, key, plain, ctrl, in_text_input);
        }
        if self.focus_in_tree.get() && !in_text_input && plain {
            // Entrée passe aux resultats ; les touches des lignes ne s'appliquent pas a une categorie.
            match key {
                "Return" => return self.focus_results(),
                "Delete" | "Space" => return true,
                _ => {}
            }
        }
        match key {
            "F" if ctrl => self.focus_search_requested.raise(&()),
            "F5" if plain => press(&self.browser.refresh_command),
            "A" if chord.modifiers == KeyModifiers::CONTROL | KeyModifiers::SHIFT => press(&self.add_files_command),
            "Escape" if plain => return self.browser.handle_escape() || in_text_input && self.focus_results(),
            "Return" | "Down" if plain && in_text_input => return self.focus_results(),
            _ if in_text_input => return false,
            "Return" if plain => press(&self.browser.insert_next_command),
            "Return" if chord.modifiers == KeyModifiers::SHIFT => press(&self.browser.insert_end_command),
            "P" if ctrl => press(&self.browser.pfl_command),
            "F2" if plain => press(&self.browser.open_detail_command),
            "E" if ctrl => press(&self.browser.open_cue_editor_command),
            "C" if ctrl => press(&self.browser.copy_path_command),
            "Z" if ctrl => press(&self.browser.undo_last_command),
            "F6" if plain => press(&self.browser.move_to_command),
            "Delete" if plain => press(&self.browser.delete_command),
            // Espace ne joue rien dans une liste : la touche est prise pour ne pas partir a l'antenne par megarde.
            "Space" if plain => {}
            _ => return false,
        }
        true
    }

    fn focus_results(&self) -> bool {
        self.focus_results_requested.raise(&());
        true
    }

    /// Entrée choisit le premier dossier trouve et passe aux resultats, ↓ descend dans l'arbre, Échap efface.
    fn tree_filter_key(&self, key: &str) -> bool {
        match key {
            "Escape" if self.browser.tree_filter.with(String::is_empty) => return self.focus_results(),
            "Escape" => {
                self.browser.tree_filter.set("");
            }
            "Return" => {
                self.browser.select_first_tree_match();
                return self.focus_results();
            }
            "Down" => {
                self.browser.select_first_tree_match();
                self.focus_tree_requested.raise(&());
            }
            _ => return false,
        }
        true
    }

    /// Fiche ouverte : ses touches seulement ; le reste va aux champs.
    fn sheet_key(&self, sheet: &MediaDetailViewModel, key: &str, plain: bool, ctrl: bool, in_text_input: bool) -> bool {
        if sheet.is_secondary_field_focused.get() && plain {
            // Champ « + Ajouter une catégorie » : Entrée ajoute la proposition choisie, ↑ ↓ en changent, Échap efface la frappe.
            match key {
                "Return" => return run(&sheet.add_secondary_command),
                "Up" => {
                    sheet.move_suggestion(-1);
                    return true;
                }
                "Down" => {
                    sheet.move_suggestion(1);
                    return true;
                }
                "Escape" if sheet.new_secondary_text.with(|text| !text.is_empty()) => {
                    sheet.new_secondary_text.set("");
                    return true;
                }
                _ => {}
            }
        }
        match key {
            "Escape" if plain => {
                self.run(|screen| async move {
                    screen.close_sheet().await;
                });
                true
            }
            "S" if ctrl => run(&sheet.save_command),
            _ => matches!(key, "Return" | "Delete" | "Space" | "F2" | "F5") && !in_text_input,
        }
    }
}

/// « Déplacer vers… » : la frappe reste au champ de filtre, les fleches et Entrée vont a la liste, les autres touches de l'ecran ne partent pas.
fn move_picker_key(picker: &MoveTargetPickerViewModel, key: &str, plain: bool, in_text_input: bool) -> bool {
    match key {
        "Escape" if plain => press(&picker.cancel_command),
        "Return" if plain => press(&picker.confirm_command),
        "Up" if plain => picker.move_selection(-1),
        "Down" if plain => picker.move_selection(1),
        _ => return matches!(key, "F2" | "F5" | "F6" | "Delete" | "Space") && !in_text_input,
    }
    true
}
