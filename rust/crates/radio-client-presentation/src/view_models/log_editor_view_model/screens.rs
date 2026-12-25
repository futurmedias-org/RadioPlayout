//! Ecrans pub dans une heure du LOG (contrat 1.34). Un ecran integre est un bloc : ses lignes consecutives, habillage compris, choisi par son en-tete ou par
//! une de ses lignes.
//!
//! - Suppr sur l'en-tete retire l'ecran de l'heure ; sur une ligne, la ligne de l'ecran, pour cette heure. Le dernier spot propose l'ecran entier.
//! - Ctrl+↑ / ↓ et le glisser bougent l'ecran entier, son heure fixe reste au meme instant ; une ligne ordinaire saute un ecran entier.
//! - Un geste refuse dit pourquoi ; face a un serveur trop ancien il est grise, avec la raison.

use std::rc::Rc;

use radio_client_core::Error;
use radio_contracts::{
    DateTime, ItemKind, LogEntryDto, LogHourDto, ScreenMoveTiming, free_hour_rules, screen_blocks, screen_in_hour_rules,
};

use super::{Entry, Hour, LogEditorViewModel, LogEntryViewModel, capitalize, free_hour::screen_lines, is_same, lines::line_at};
use crate::{
    services::ConfirmRequest,
    shortcuts::shortcut_catalog::{display, display_text},
    support::count,
    view_models::time_text,
};

const LOADED_LINE: &str = "Heure déjà chargée dans la playlist d'antenne : déplacez la ligne dans la playlist (écran Antenne).";

fn screen_of(line: &Entry) -> Option<i32> {
    line.dto.screen_list_id
}

/// Lignes de l'heure de `entry`, et la place de celle-ci.
fn lines_around(entry: &LogEntryViewModel) -> Option<(Vec<Entry>, usize)> {
    let lines = entry.hour()?.lines();
    let same = lines.iter().position(|l| std::ptr::eq(&raw const **l, entry));
    let at = same.or_else(|| lines.iter().position(|l| l.id() == entry.id()))?;
    Some((lines, at))
}

/// Bornes [debut, fin[ du bloc de `entry` : son ecran, ou elle seule.
fn block_of(entry: &LogEntryViewModel) -> Option<(Vec<Entry>, usize, usize)> {
    let (lines, at) = lines_around(entry)?;
    let (start, end) = screen_blocks::range(&lines, at, screen_of);
    Some((lines, start, end))
}

fn first_of_screen(entry: &Entry) -> Entry {
    block_of(entry).map_or_else(|| entry.clone(), |(lines, start, _)| lines[start].clone())
}

/// Ou va l'ecran deplace d'un cran, compte dans les lignes sans lui ; `None` au bord de l'heure.
fn screen_step(first: &LogEntryViewModel, delta: i32) -> Option<usize> {
    let (lines, start, end) = block_of(first)?;
    if delta < 0 {
        Some(screen_blocks::range(&lines, start.checked_sub(1)?, screen_of).0)
    } else if end >= lines.len() {
        None
    } else {
        Some(screen_blocks::range(&lines, end, screen_of).1 - (end - start))
    }
}

/// Ou va une ligne ordinaire deplacee d'un cran, un ecran saute en entier ; compte dans les lignes sans elle.
pub(super) fn line_step(entry: &LogEntryViewModel, delta: i32) -> i32 {
    let Some((mut lines, at)) = lines_around(entry) else {
        return entry.position() + delta;
    };
    lines.remove(at);
    let wanted = if delta < 0 { at.saturating_sub(1) } else { at + 1 };
    count(screen_blocks::snap(&lines, wanted, screen_of, delta < 0))
}

fn is_dressing(kind: ItemKind) -> bool {
    matches!(
        kind,
        ItemKind::Jingle | ItemKind::Id | ItemKind::Sweeper | ItemKind::Bed | ItemKind::Command
    )
}

/// Campagne d'une ligne placee par une reservation (« PUB · campagne »).
pub(crate) fn campaign_of(source: Option<&str>) -> Option<&str> {
    source?.strip_prefix("PUB · ").filter(|name| !name.is_empty())
}

/// « Ctrl+↑ / Ctrl+↓ » sous Windows, « ⌘↑ / ⌘↓ » sous macOS.
fn move_keys() -> String {
    format!("{} / {}", display("Ctrl+Up"), display("Ctrl+Down"))
}

fn named(first: &LogEntryViewModel) -> &str {
    first.screen_name().unwrap_or("écran")
}

fn first_line_of(hour: &LogHourDto, list: i32) -> Option<&LogEntryDto> {
    let of_screen = hour.entries.iter().filter(|e| e.screen_list_id == Some(list));
    of_screen.min_by_key(|e| e.position)
}

impl LogEditorViewModel {
    /// Le serveur sait retirer une ligne d'un ecran et deplacer un ecran depuis l'heure, liste principale affichee.
    pub fn show_screen_edits_in_hour(&self) -> bool {
        self.store.supports_screen_edits_in_hour() && self.is_main_list()
    }

    /// Premiere ligne de l'ecran vise par la selection ; `None` hors ecran ou dans la liste d'un ecran.
    fn screen_of_selection(&self) -> Option<Entry> {
        if !self.is_main_list() {
            return None;
        }
        let of_line = || self.selected_entry.get().filter(|e| e.is_in_screen()).map(|e| first_of_screen(&e));
        self.selected_screen.get().or_else(of_line)
    }

    pub(super) fn is_screen_selection(&self) -> bool {
        self.screen_of_selection().is_some()
    }

    fn is_header_selected(&self) -> bool {
        self.selected_screen.with(Option::is_some)
    }

    /// Pourquoi un geste sur un ecran est impossible depuis l'heure. `edits` : retirer une ligne ou deplacer l'ecran (1.34) ; sinon le retirer (1.29).
    pub fn screen_gesture_refusal(&self, first: Option<&LogEntryViewModel>, edits: bool) -> Option<String> {
        let Some(hour) = first.and_then(LogEntryViewModel::hour) else {
            return Some("Choisissez un écran.".to_owned());
        };
        let refusal = if hour.is_loaded() {
            "Heure déjà chargée dans la playlist d'antenne : l'écran s'y modifie (écran Antenne)."
        } else if hour.state.get() != 0 {
            "Heure non planifiée : rien à modifier ici."
        } else if !self.is_not_past(&hour) {
            "Heure passée."
        } else if !self.store.supports_free_hours() {
            return Some(capitalize(free_hour_rules::TOO_OLD));
        } else if edits && !self.store.supports_screen_edits_in_hour() {
            screen_in_hour_rules::TOO_OLD
        } else {
            return None;
        };
        Some(refusal.to_owned())
    }

    /// Infobulle de « Retirer de l'heure… » sur l'en-tete d'un ecran.
    pub fn screen_remove_hint(&self, first: &LogEntryViewModel) -> String {
        let gesture = "Retirer l'écran de cette heure (Suppr sur l'en-tête) : il est vidé pour cette heure dans sa liste, son événement n'insère plus rien (confirmation).";
        match self.screen_gesture_refusal(Some(first), false) {
            Some(why) => display_text(&why),
            None => display_text(gesture),
        }
    }

    pub(super) fn single_remove_label(&self) -> &'static str {
        if self.is_header_selected() {
            "Retirer l'écran de cette heure…"
        } else if self.is_screen_selection() {
            "Retirer de l'écran (cette heure)…"
        } else {
            "Retirer"
        }
    }

    pub fn move_up_label(&self) -> &'static str {
        if self.is_screen_selection() {
            "Monter l'écran"
        } else {
            "Monter la ligne"
        }
    }

    pub fn move_down_label(&self) -> &'static str {
        if self.is_screen_selection() {
            "Descendre l'écran"
        } else {
            "Descendre la ligne"
        }
    }

    pub(super) fn single_remove_hint(&self) -> String {
        let is_header = self.is_header_selected();
        let screen = self.screen_of_selection();
        if let Some(why) = screen.as_ref().and_then(|f| self.screen_gesture_refusal(Some(f), !is_header)) {
            return display_text(&why);
        }
        display_text(if is_header {
            "Retirer l'écran de cette heure (Suppr, confirmation)"
        } else if screen.is_some() {
            "Retirer la ligne de l'écran, pour cette heure seulement (Suppr, confirmation)"
        } else {
            "Retirer la ligne de l'heure (Suppr, confirmation)"
        })
    }

    /// Infobulle de Monter / Descendre.
    pub fn move_hint(&self) -> String {
        let keys = move_keys();
        display_text(&match self.screen_of_selection() {
            None => format!("Monter ou descendre la ligne ({keys}) ; un écran se saute en entier"),
            Some(first) => self.screen_gesture_refusal(Some(&first), true).unwrap_or_else(|| {
                format!("Monter ou descendre l'écran entier, habillage compris ({keys}) ; son heure fixe reste au même instant")
            }),
        })
    }

    /// Ecran choisi dans une heure modifiable : ce que font les gestes ici, ou pourquoi ils sont grises ; vide sinon.
    pub fn selected_screen_hint(&self) -> String {
        let is_editable = self.selected_hour.get().is_some_and(|h| h.is_editable());
        let Some(first) = self.screen_of_selection().filter(|_| is_editable) else {
            return String::new();
        };
        let (name, is_header) = (named(&first), self.is_header_selected());
        let in_its_list =
            format!("Ligne de l'écran « {name} » : elle se modifie dans la liste de l'écran (sélecteur Liste en haut), l'heure suit.");
        let refusal = self.screen_gesture_refusal(Some(&first), true);
        // Serveur de moins de 1.29 : aucun geste d'ecran ici, seulement ou modifier la ligne.
        let text = if !self.store.supports_free_hours() {
            if is_header {
                format!("Écran « {name} » : ses lignes se modifient dans la liste de l'écran (sélecteur Liste en haut), l'heure suit.")
            } else {
                in_its_list
            }
        } else if let Some(why) = refusal {
            if !is_header {
                format!("{in_its_list} {why}")
            } else if self.screen_gesture_refusal(Some(&first), false).is_none() {
                format!("Écran « {name} » : Suppr le retire de cette heure. {why}")
            } else {
                format!("Écran « {name} » : {why}")
            }
        } else {
            let keys = move_keys();
            if is_header {
                format!(
                    "Écran « {name} » : Suppr le retire de cette heure, {keys} (ou glisser) le déplace en entier ; son heure fixe reste au même instant."
                )
            } else {
                format!(
                    "Ligne de l'écran « {name} » : Suppr la retire de l'écran pour cette heure ; {keys} déplace l'écran entier. Remplacer se fait dans la liste de l'écran (sélecteur Liste en haut)."
                )
            }
        };
        display_text(&text)
    }

    // ------------------------------------------------------------------ Suppr

    pub(super) fn can_remove_screen_selection(&self) -> bool {
        let is_possible = |first: Entry| self.screen_gesture_refusal(Some(&first), !self.is_header_selected()).is_none();
        !self.is_busy.get() && self.screen_of_selection().is_some_and(is_possible)
    }

    /// L'en-tete retire l'ecran de l'heure, une ligne la retire de l'ecran.
    pub(super) async fn remove_screen_selection(&self) {
        let Some(first) = self.screen_of_selection() else { return };
        let Some((list, hour)) = first.dto.screen_list_id.zip(first.hour()) else {
            return;
        };
        if self.is_header_selected() {
            self.remove_screen(&hour, list, named(&first), &screen_lines(&hour, list), false)
                .await;
        } else if let Some(line) = self.selected_entry.get().filter(|e| e.is_in_screen()) {
            self.remove_screen_line(&hour, list, &line).await;
        }
    }

    async fn remove_screen_line(&self, hour: &Hour, list: i32, line: &Entry) {
        if !self.store.supports_screen_edits_in_hour() {
            self.set_status(screen_in_hour_rules::TOO_OLD, true);
            return;
        }
        let name = named(line);
        let title = line.quoted();
        let label = &hour.label;
        let campaign = campaign_of(line.dto.source_label.as_deref());
        let booking = campaign.map_or(String::new(), |campaign| {
            format!(" La campagne « {campaign} » garde sa réservation : son relevé comptera un passage de moins.")
        });
        let block: Vec<Entry> = hour.lines().into_iter().filter(|l| screen_of(l) == Some(list)).collect();
        let is_last_spot = !is_dressing(line.dto.kind) && block.iter().filter(|l| !is_dressing(l.dto.kind)).count() == 1;
        if is_last_spot {
            let others = block.iter().filter(|l| !is_same(Some(l), Some(line)));
            let dressing: Vec<String> = others.map(|l| format!("« {} »", l.label())).collect();
            let left = if dressing.is_empty() {
                "rien.".to_owned()
            } else {
                format!("son habillage ({}).", dressing.join(", "))
            };
            let whole = ConfirmRequest::destructive(
                format!("Retirer l'écran « {name} » entier de l'heure {label} ?"),
                format!(
                    "{title} est le dernier élément de l'écran hors habillage : sans lui, l'écran ne passerait plus que {left} Retirer l'écran entier rend sa place à l'heure ; les autres heures de l'écran ne changent pas.{booking}"
                ),
                "Retirer l'écran entier",
            );
            if self.dialogs.confirm(whole.or_else("Autre choix…")).await {
                self.remove_screen(hour, list, name, &screen_lines(hour, list), true).await;
                return;
            }
            let alone = ConfirmRequest::destructive(
                format!("Retirer seulement {title} de l'écran « {name} » ?"),
                format!("L'écran passera à {label} sans spot, avec son habillage seulement.{booking}"),
                "Retirer le spot seul",
            );
            if !self.dialogs.confirm(alone.or_else("Ne rien retirer")).await {
                return;
            }
        } else {
            let question = ConfirmRequest::destructive(
                format!("Retirer {title} de l'écran « {name} » à {label} ?"),
                format!(
                    "La ligne ne passera pas à {label} ; l'écran garde ses autres lignes, et les autres heures de l'écran ne changent pas.{booking}"
                ),
                "Retirer de l'écran",
            );
            if !self.dialogs.confirm(question.or_else("Garder la ligne")).await {
                return;
            }
        }
        let (at, id) = (hour.hour_start_utc, line.id());
        self.run(async {
            let dto = self
                .call(move |store, station| async move { store.remove_screen_line_from_hour(station, at, list, id).await })
                .await;
            let dto = match dto {
                Err(Error::LogEditOutcomeUnknown(message)) => {
                    self.reread_after_doubt(at, &message).await;
                    return Ok(());
                }
                dto => dto?,
            };
            // Les copies sont recreees par le serveur : la selection se fait par position.
            let next = line_at(&dto, line.position()).map(|e| e.id);
            let gone = if first_line_of(&dto, list).is_none() {
                " : l'écran est vide, il a quitté l'heure"
            } else {
                ""
            };
            self.apply_hour(dto, next);
            let booking = campaign.map_or(String::new(), |c| format!(" (la campagne « {c} » garde sa réservation)"));
            self.set_status(format!("{title} retiré de l'écran « {name} » de {label}{gone}{booking}"), false);
            Ok(())
        })
        .await;
    }

    /// Sans reponse, le geste a peut-etre ete fait : l'heure est relue, et la phrase le dit.
    async fn reread_after_doubt(&self, at: DateTime, message: &str) {
        self.load(Some(at)).await;
        self.set_status(message, false);
    }

    // ------------------------------------------------------------------ deplacer un ecran

    pub(super) fn can_move_screen(&self, delta: i32) -> bool {
        let suits = |f: Entry| self.screen_gesture_refusal(Some(&f), true).is_none() && screen_step(&f, delta).is_some();
        !self.is_busy.get() && self.screen_of_selection().is_some_and(suits)
    }

    pub(super) async fn move_screen(&self, delta: i32) {
        if let Some(first) = self.screen_of_selection()
            && let Some(position) = screen_step(&first, delta)
        {
            self.move_screen_to(&first, count(position)).await;
        }
    }

    /// Deplace l'ecran entier ; le statut dit ou il commence et ce que devient son heure fixe.
    pub async fn move_screen_to(&self, first: &LogEntryViewModel, position: i32) {
        let Some((list, hour)) = first.dto.screen_list_id.zip(first.hour()) else {
            return;
        };
        let Some(version) = hour.dto().map(|dto| dto.version) else { return };
        if self.screen_gesture_refusal(Some(first), true).is_some() {
            return;
        }
        let name = named(first);
        let is_header = self.is_header_selected();
        let at = hour.hour_start_utc;
        // Gardee au meme instant, l'heure fixe peut couper la ligne d'avant : l'operateur choisit. Par defaut elle devient souple, rien n'est coupe.
        let mut timing = ScreenMoveTiming::Ask;
        if first.dto.timing == 1 {
            let preview = self
                .call(move |store, station| async move { store.preview_screen_move(station, at, list, position).await })
                .await;
            let preview = match preview {
                Ok(preview) => preview,
                Err(error) => return self.set_status(error.to_string(), true),
            };
            if let Some(fixed) = preview.fixed_time_utc.filter(|_| preview.cut_ms > 0) {
                let when = self.time_of(fixed);
                let cut = time_text::duration_ms(preview.cut_ms.into());
                let title = preview.cut_title.unwrap_or_default();
                let question = ConfirmRequest::destructive(
                    format!("Déplacer l'écran « {name} » : que faire de son heure fixe de {when} ?"),
                    format!(
                        "Elle reste au même instant sur « {} ». En heure fixe, elle couperait « {title} » de {cut}. En heure souple, elle attend la fin de ce titre : rien n'est coupé, la suite de l'heure part un peu plus tard.",
                        preview.heir.unwrap_or_default()
                    ),
                    format!("Garder l'heure fixe {when} (coupe « {title} » de {cut})"),
                );
                let keeps = self
                    .dialogs
                    .confirm(question.or_else("Rendre l'heure souple (pas de coupure)"))
                    .await;
                timing = if keeps {
                    ScreenMoveTiming::KeepFixed
                } else {
                    ScreenMoveTiming::MakeSoft
                };
            }
        }
        self.run(async {
            let moved =
                self.call(move |store, station| async move {
                    store.move_screen_in_hour(station, at, list, position, Some(version), timing).await
                })
                .await;
            let moved = match moved {
                Err(Error::LogEditOutcomeUnknown(message)) => {
                    self.reread_after_doubt(at, &message).await;
                    return Ok(());
                }
                moved => moved?,
            };
            let status = self.screen_moved_text(name, &first.dto, &moved, list);
            let new_first = first_line_of(&moved, list).map(|e| e.id);
            self.apply_hour(moved, new_first);
            let selected = self.selected_entry.get().filter(|e| is_header && Some(e.id()) == new_first);
            if selected.is_some() {
                self.selected_screen.set(selected);
            }
            self.set_status(status, false);
            Ok(())
        })
        .await;
    }

    fn time_of(&self, utc: DateTime) -> String {
        time_text::time_of_day(utc.in_zone(self.zone).naive())
    }

    /// « Écran « X » déplacé : il commence à 13:40:12 ; l'heure fixe de 13:15:00 reste au même instant : elle passe à « C » ».
    fn screen_moved_text(&self, name: &str, before: &LogEntryDto, moved: &LogHourDto, list: i32) -> String {
        let first = first_line_of(moved, list);
        let mut text = format!("Écran « {name} » déplacé");
        if let Some(first) = first {
            text += &format!(" : il commence à {}", self.time_of(first.scheduled_at_utc));
        }
        let Some(fixed) = before.fixed_time_utc.filter(|_| before.timing != 0) else {
            return text;
        };
        if first.is_some_and(|first| first.timing == before.timing) {
            return text;
        }
        let kind = if before.timing == 1 { "fixe" } else { "souple" };
        let when = self.time_of(fixed);
        let is_heir = |e: &&LogEntryDto| e.screen_list_id != Some(list) && e.timing != 0 && e.fixed_time_utc == Some(fixed);
        text + &match moved.entries.iter().find(is_heir) {
            None => format!(" ; son heure {kind} de {when} est retirée : aucune ligne ordinaire ne pouvait la reprendre"),
            Some(heir) => {
                let title = time_text::item_quoted(&heir.artist, &heir.title);
                if heir.timing == before.timing {
                    format!(" ; l'heure {kind} de {when} reste au même instant : elle passe à {title}")
                } else {
                    format!(" ; l'heure de {when} passe à {title}, en heure souple : rien n'est coupé")
                }
            }
        }
    }

    // ------------------------------------------------------------------ glisser-deposer

    /// Une rangee peut-elle partir a la souris ? Un en-tete (`header`) ou une ligne d'ecran emmene l'ecran entier.
    pub fn can_drag_row(&self, entry: Option<&Entry>, header: bool) -> bool {
        let Some(entry) = entry.filter(|_| !self.is_busy.get()) else {
            return false;
        };
        if header || entry.is_in_screen() {
            self.is_main_list() && self.screen_gesture_refusal(Some(&first_of_screen(entry)), true).is_none()
        } else {
            self.can_drag_entry(Some(entry))
        }
    }

    /// Pourquoi la rangee attrapee ne part pas ; `None` : elle part, ou rien a dire.
    pub fn drag_refusal(&self, entry: Option<&Entry>, header: bool) -> Option<String> {
        let entry = entry?;
        let hour = entry.hour()?;
        if self.is_busy.get() || self.can_drag_row(Some(entry), header) {
            None
        } else if hour.is_loaded() {
            Some(LOADED_LINE.to_owned())
        } else if header || entry.is_in_screen() {
            self.screen_gesture_refusal(Some(&first_of_screen(entry)), true)
        } else {
            None
        }
    }

    /// Pourquoi un depot est refuse ; `None` : permis, ou sans effet.
    pub fn drop_refusal(&self, entry: Option<&Entry>, header: bool, target: Option<&Entry>) -> Option<String> {
        let (entry, target) = entry.zip(target)?;
        let hour = entry.hour()?;
        let is_screen = header || entry.is_in_screen();
        if self.is_busy.get() {
            None
        } else if hour.is_loaded() {
            Some(LOADED_LINE.to_owned())
        } else if !target.hour().is_some_and(|other| Rc::ptr_eq(&other, &hour)) {
            Some(if is_screen {
                "Un écran ne change pas d'heure en le glissant : retirez-le de cette heure (Suppr sur son en-tête).".to_owned()
            } else {
                format!(
                    "Une ligne ne change pas d'heure en la glissant : retirez-la ici, puis ajoutez-la à l'heure voulue depuis le volet Médiathèque ({}).",
                    display("Ctrl+M")
                )
            })
        } else if !self.is_not_past(&hour) {
            Some("Heure passée.".to_owned())
        } else if is_screen {
            self.screen_gesture_refusal(Some(&first_of_screen(entry)), true)
        } else {
            None
        }
    }

    /// Ou tombe ce qui part, lache avant ou apres `target` : place dans les lignes sans ce qui part ; `None` si refuse ou sans effet. Un ecran vise compte comme
    /// un seul bloc : sa moitie haute, en-tete compris, est avant lui.
    pub fn drop_position_for(
        &self,
        entry: Option<&Entry>,
        header: bool,
        target: Option<&Entry>,
        target_header: bool,
        after: bool,
    ) -> Option<i32> {
        if !self.can_drag_row(entry, header) || self.drop_refusal(entry, header, target).is_some() {
            return None;
        }
        let (entry, target) = entry.zip(target)?;
        let (lines, at) = lines_around(entry)?;
        let place_of = |line: &Entry| {
            let same = lines.iter().position(|l| Rc::ptr_eq(l, line));
            same.or_else(|| lines.iter().position(|l| l.id() == line.id()))
        };
        place_of(target)?;
        let (start, end) = if header || entry.is_in_screen() {
            screen_blocks::range(&lines, at, screen_of)
        } else {
            (at, at + 1)
        };
        let (edge, is_after) = Self::drop_edge(target, target_header, after)?;
        let insert_at = place_of(&edge)? + usize::from(is_after);
        if (start..=end).contains(&insert_at) {
            None
        } else if insert_at > start {
            Some(count(insert_at - (end - start)))
        } else {
            Some(count(insert_at))
        }
    }

    /// Ligne au bord de laquelle le trait de depot se pose, et si c'est apres elle : la cible, ou le bord de son ecran.
    pub fn drop_edge(target: &Entry, target_header: bool, after: bool) -> Option<(Entry, bool)> {
        if !target.is_in_screen() {
            return Some((target.clone(), after));
        }
        let (lines, start, end) = block_of(target)?;
        let (_, at) = lines_around(target)?;
        let is_before = target_header || (at - start + usize::from(after)) * 2 <= end - start;
        Some(if is_before {
            (lines[start].clone(), false)
        } else {
            (lines[end - 1].clone(), true)
        })
    }

    /// Depot accepte : la ligne, ou l'ecran entier.
    pub async fn drop_row(&self, entry: &Entry, header: bool, position: i32) {
        if header || entry.is_in_screen() {
            self.move_screen_to(&first_of_screen(entry), position).await;
        } else {
            self.move_entry_to(entry, position).await;
        }
    }

    pub fn show_refusal(&self, why: &str) {
        self.set_status(why, true);
    }
}
