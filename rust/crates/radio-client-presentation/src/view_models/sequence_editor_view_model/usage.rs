//! Qui se sert de la sequence affichee, et quel bloc n'est joue par personne.

use std::collections::{BTreeSet, HashSet};

use radio_contracts::{ClockDto, ClockSlotKind, text};

use super::{SequenceEditorViewModel, count};

/// Blocs qu'une horloge joue : ses creneaux « Bloc de séquence », et ses remplissages sans source propre, qui tirent dans la sequence de la case.
pub fn blocks_played_by(clock: &ClockDto, sequence_id: Option<i32>) -> Vec<i32> {
    let played = clock.slots.iter().filter(|slot| match slot.kind {
        ClockSlotKind::Template => slot.music_template_id.is_none() || slot.music_template_id == sequence_id,
        ClockSlotKind::Fill => slot.source.category_id.is_none() && slot.source.virtual_folder_id.is_none() && slot.media_item_id.is_none(),
        _ => false,
    });
    played.map(|slot| slot.block).collect::<BTreeSet<_>>().into_iter().collect()
}

/// « bloc 1 », « blocs 1 et 2 », « blocs 1, 2 et 3 », « aucun bloc ».
pub fn blocks_text(blocks: &[i32]) -> String {
    match blocks {
        [] => "aucun bloc".to_owned(),
        [only] => format!("bloc {only}"),
        [firsts @ .., last] => {
            let firsts: Vec<_> = firsts.iter().map(i32::to_string).collect();
            format!("blocs {} et {last}", firsts.join(", "))
        }
    }
}

impl SequenceEditorViewModel {
    pub(super) fn update_usage(&self) {
        let shown = self.selected.get().filter(|_| !self.is_new.get());
        let Some(sequence) = shown else {
            self.usage_text
                .set("Pas encore enregistrée : une fois enregistrée, affectez-la aux cases dans l'onglet GRILLE.");
            self.is_unused.set(false);
            self.say_who_plays(&[]);
            return;
        };
        let own = Some(sequence.id);
        let usage = self.usage.borrow();
        let cells = || usage.grid.iter().filter(|cell| cell.music_template_id == own);
        let exceptions = || usage.exceptions.iter().filter(|exception| exception.music_template_id == own);
        let cell_count = cells().map(|cell| (cell.day_of_week, cell.hour)).collect::<HashSet<_>>().len();
        let exception_count = exceptions().count();
        // Celles des cases et exceptions qui la posent, et celles qui la nomment dans un creneau.
        let ids: HashSet<_> = cells().map(|cell| cell.clock_id).chain(exceptions().map(|e| e.clock_id)).collect();
        let mut clocks: Vec<_> = usage
            .clocks
            .iter()
            .filter(|clock| ids.contains(&clock.id) || clock.slots.iter().any(|slot| slot.music_template_id == own))
            .collect();
        clocks.sort_by(|a, b| text::cmp_ordinal(&text::upper(&a.code), &text::upper(&b.code)));
        let played: Vec<_> = clocks
            .into_iter()
            .map(|clock| (clock.code.clone(), blocks_played_by(clock, own)))
            .collect();
        drop(usage);

        let is_out_of_grid = cell_count == 0 && exception_count == 0 && played.is_empty();
        let is_held = sequence.delete_blockers.as_ref().is_some_and(|blockers| !blockers.is_empty());
        let (text, is_unused) = if !is_out_of_grid {
            let mut parts = Vec::new();
            if !played.is_empty() {
                let by: Vec<_> = played
                    .iter()
                    .map(|(code, blocks)| format!("{code} ({})", blocks_text(blocks)))
                    .collect();
                parts.push(format!("Utilisée par {}", by.join(", ")));
            }
            parts.push(format!("{} de la grille", count(cell_count, "case")));
            if exception_count > 0 {
                parts.push(format!("{} de date", count(exception_count, "exception")));
            }
            (parts.join(" · "), false)
        } else if is_held {
            // Le serveur compte toutes les listes, ecrans compris.
            let text = "Pas dans la grille de la liste principale, mais elle sert ailleurs : voir la raison ci-dessous.";
            (text.to_owned(), false)
        } else if !self.local_blockers(sequence.id).is_empty() {
            let text =
                "Pas encore utilisée par ce qui est enregistré, mais ce poste la cite dans une modification en cours : voir ci-dessous.";
            (text.to_owned(), false)
        } else {
            let text = "Utilisée par aucune case de la grille : affectez-la dans l'onglet GRILLE (champ Séquence).";
            (text.to_owned(), true)
        };
        self.usage_text.set(text);
        self.is_unused.set(is_unused);
        self.say_who_plays(&played);
    }

    fn say_who_plays(&self, played: &[(String, Vec<i32>)]) {
        for block in self.blocks.to_vec() {
            let by = played.iter().filter(|(_, blocks)| blocks.contains(&block.number));
            let by: Vec<_> = by.map(|(code, _)| code.as_str()).collect();
            block.is_unused.set(!played.is_empty() && by.is_empty());
            block.usage_text.set(if played.is_empty() {
                String::new()
            } else if by.is_empty() {
                "aucune horloge ne joue ce bloc".to_owned()
            } else {
                format!("joué par {}", by.join(", "))
            });
        }
    }
}
