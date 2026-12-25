//! Clavier de la Programmation : dialogue Générer, volets, onglets, puis l'onglet affiche. Espace n'y joue rien (regle T6).

use radio_ui::model::{Command, ToValue};

use super::ProgrammingScreenViewModel;
use crate::{
    programming::{LogRow, PageKey, ProgrammingTab, press},
    shortcuts::{KeyChord, KeyModifiers},
};

fn press_with(command: &Command, parameter: impl ToValue) -> bool {
    command.execute(&parameter.to_value());
    true
}

impl ProgrammingScreenViewModel {
    pub(super) fn on_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        let key = PageKey::new(chord, in_text_input);
        // Ce que le dialogue ne prend pas va a ses champs, jamais aux onglets dessous.
        if let Some(dialog) = self.generate.get() {
            return match key.name {
                "Escape" if key.is_plain() => {
                    self.close_generate();
                    true
                }
                "F5" if key.is_plain() => press(&dialog.preview_command),
                "Return" if key.is_control() => press(&dialog.run_command),
                _ => false,
            };
        }
        let help = &self.log_page.show_conflict_help;
        match key.name {
            "Escape" | "F1" if key.is_plain() && self.show_keys.get() => return self.show_keys.set(false),
            "Escape" if key.is_plain() && help.get() => return help.set(false),
            "F1" if key.is_plain() => return self.show_keys.set(true),
            "PageDown" if key.is_control() => {
                self.step_tab(1);
                return true;
            }
            "PageUp" if key.is_control() => {
                self.step_tab(-1);
                return true;
            }
            _ => {}
        }
        if key.is_alt()
            && let Some(tab) = tab_of_digit(key.name)
        {
            // La touche d'un onglet que ce compte n'a pas ne fait rien.
            if self.tab(tab).is_some() {
                self.selected_tab.set(tab);
            }
            return true;
        }
        match self.selected_tab.get() {
            ProgrammingTab::Log => self.on_log_key(&key),
            ProgrammingTab::VoiceTracks => self.on_voice_key(&key),
            tab => self.page(tab).is_some_and(|page| page.handle_key(&key)),
        }
    }

    fn on_voice_key(&self, key: &PageKey<'_>) -> bool {
        let page = &self.voice_page;
        match key.name {
            "Left" if key.is_alt() => return press(&page.previous_day_command),
            "Right" if key.is_alt() => return press(&page.next_day_command),
            "Home" if key.is_alt() => return press(&page.go_today_command),
            "F5" if key.is_plain() => return press(&page.refresh_command),
            "Return" if key.is_control() => return press(&page.record_next_command),
            "P" if key.is_control() => return press(&page.listen_command),
            _ => {}
        }
        if key.in_text_input || !key.is_plain() {
            return false;
        }
        match key.name {
            "Return" => press(&page.record_command),
            "Delete" => press(&page.clear_command),
            "Escape" => {
                if page.is_listening() {
                    page.stop_listening();
                } else {
                    self.navigate("antenne");
                }
                true
            }
            "Space" => true,
            _ => false,
        }
    }

    fn on_log_key(&self, key: &PageKey<'_>) -> bool {
        if let Some(taken) = self.on_add_picker_key(key) {
            return taken;
        }
        let (log, page) = (&self.log, &self.log_page);
        match key.name {
            "Left" if key.is_alt() => return press(&log.previous_day_command),
            "Right" if key.is_alt() => return press(&log.next_day_command),
            "Home" if key.is_alt() => return press(&log.today_command),
            "Up" if key.is_alt() => return press(&log.previous_hour_command),
            "Down" if key.is_alt() => return press(&log.next_hour_command),
            "N" if key.is_control_shift() => return press(&log.go_to_now_command),
            "G" if key.is_control_shift() => {
                self.open_generate();
                return true;
            }
            "E" if key.is_control_shift() => return press_with(&log.export_hour_command, "xml"),
            "I" if key.is_control() => return press(&log.import_hour_command),
            "F5" if key.is_plain() => return press(&log.refresh_command),
            "M" | "F" if key.is_control() => {
                if page.media.is_some() {
                    // Ctrl+M ouvre ou ferme le volet, Ctrl+F l'ouvre toujours.
                    let opens = key.name == "F" || !log.is_media_open.get();
                    log.is_media_open.set(opens);
                    if opens {
                        page.request_media_search();
                    }
                }
                return true;
            }
            _ => {}
        }
        if page.focus_in_media.get()
            && let Some(media) = &page.media
        {
            // Dans le volet, Entrée insere au lieu d'agir sur la liste du jour.
            return match key.name {
                "Return" if key.is_plain() => press(&media.insert_next_command),
                "Return" if key.is_shift() => press(&media.insert_end_command),
                "Escape" if key.is_plain() && !key.in_text_input => {
                    log.is_media_open.set(false);
                    true
                }
                "P" if key.is_control() => press(&media.pfl_command),
                "F2" if key.is_plain() && !key.in_text_input => press(&media.open_detail_command),
                _ => false,
            };
        }
        if key.in_text_input {
            return false;
        }
        match key.name {
            "R" if key.is_plain() => press(&log.replace_selected_command),
            "Delete" if key.is_plain() => press(&log.remove_selected_command),
            "Up" if key.is_control() => press(&log.move_up_command),
            "Down" if key.is_control() => press(&log.move_down_command),
            "Up" if key.is_shift() => press_with(&log.extend_selection_command, -1),
            "Down" if key.is_shift() => press_with(&log.extend_selection_command, 1),
            "A" if key.is_control() => press(&log.select_all_in_hour_command),
            "Return" if key.is_plain() => match page.selected_row.get() {
                Some(LogRow::Hour(row)) => press_with(&page.toggle_hour_command, row),
                _ => false,
            },
            "Escape" if key.is_plain() => {
                if log.is_media_open.get() {
                    log.is_media_open.set(false);
                } else if log.has_multi_selection() {
                    log.clear_marks();
                } else {
                    self.navigate("antenne");
                }
                true
            }
            "Space" if key.is_plain() => true,
            _ => false,
        }
    }

    /// Touches de « Ajouter des éléments ». Le clavier dans la fenetre, celles qui agiraient sur la ligne du LOG n'y font rien ; dans la liste du jour, elles restent
    /// les siennes. `None` : la touche n'est pas pour elle.
    fn on_add_picker_key(&self, key: &PageKey<'_>) -> Option<bool> {
        let page = &self.log_page;
        if let Some(picker) = page.add_picker.get() {
            if key.name == "Escape" && key.is_plain() {
                picker.cancel();
                return Some(true);
            }
            if page.focus_in_picker.get() {
                return match key.name {
                    "Down" if key.is_plain() => {
                        picker.move_selection(1);
                        Some(true)
                    }
                    "Up" if key.is_plain() => {
                        picker.move_selection(-1);
                        Some(true)
                    }
                    "Up" | "Down" if key.is_control() => Some(true),
                    "Return" if key.modifiers == KeyModifiers::NONE => Some(press(&picker.confirm_command)),
                    "Return" if key.is_shift() => Some(press(&picker.confirm_end_command)),
                    "Return" => Some(true),
                    "Space" | "Delete" | "Insert" | "R" if !key.in_text_input => Some(true),
                    _ => None,
                };
            }
        }
        if key.name == "Insert" && key.is_plain() && !key.in_text_input {
            page.open_add_picker();
            return Some(true);
        }
        None
    }
}

/// Alt+1 a Alt+7.
fn tab_of_digit(key: &str) -> Option<ProgrammingTab> {
    let digit: usize = key.strip_prefix('D').filter(|digit| digit.len() == 1)?.parse().ok()?;
    ProgrammingTab::ALL.get(digit.checked_sub(1)?).copied()
}
