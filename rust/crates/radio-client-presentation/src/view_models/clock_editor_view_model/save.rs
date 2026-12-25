//! Enregistrement de l'horloge affichee : ce qui manque est dit avant d'envoyer, et le serveur est relu apres.

use radio_contracts::{
    ClockDto, ClockSlotBranchDto, ClockSlotKind, LogListDto,
    clock_conditions::{self, MAIN_LIST_ONLY, TOO_OLD_SERVER},
    text,
};

use super::{ClockEditorViewModel, background, clock_planner::time};
use crate::services::ConfirmRequest;

const NO_SLOT: &str = "Enregistrer une horloge sans créneau ?";

/// « #RRGGBB ».
fn is_color(text: &str) -> bool {
    text.strip_prefix('#')
        .is_some_and(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn lower_first(text: &str) -> String {
    let mut letters = text.chars();
    letters
        .next()
        .map_or_else(String::new, |first| first.to_lowercase().chain(letters).collect())
}

impl ClockEditorViewModel {
    pub(super) fn can_save(&self) -> bool {
        (self.is_dirty.get() || self.has_pending_input.get()) && !self.is_busy.get()
    }

    /// Verifie, construit l'horloge et l'enregistre ; elle reste affichee.
    pub(super) async fn save(&self) {
        // Ctrl+S ou un clic pendant la saisie d'une heure : elle s'applique d'abord ; refusee, rien n'est enregistre.
        if let Some(refused) = self.apply_pending_input() {
            self.set_status(format!("Rien n'a été enregistré : {}", lower_first(&refused)), true);
            return;
        }
        if !self.is_dirty.get() {
            self.set_status("Rien à enregistrer : l'horloge est telle qu'enregistrée", false);
            return;
        }
        if !self.has_valid_properties() || !self.has_valid_slots() {
            return;
        }
        if self.slots.is_empty() {
            let question = ConfirmRequest::normal(NO_SLOT, "Les heures générées avec elle seront vides.", "Enregistrer quand même");
            if !self.dialogs.confirm(question).await {
                return;
            }
        }
        let clock = self.to_dto();
        self.is_busy.set(true);
        let (store, sent) = (self.store.clone(), clock.clone());
        match background(async move { store.save_clock(&sent).await }).await {
            Ok(saved) => self.show_saved(&clock, saved),
            Err(error) => self.set_status(format!("Enregistrement refusé : {error}"), true),
        }
        self.is_busy.set(false);
    }

    fn own_id(&self) -> i32 {
        if self.is_new.get() { 0 } else { self.selected_id().unwrap_or(0) }
    }

    fn to_dto(&self) -> ClockDto {
        let slots = self.slots.to_vec();
        ClockDto {
            id: self.own_id(),
            station_id: self.station_id,
            code: self.typed_code(),
            name: self.name.with(|name| name.trim().to_owned()),
            color: Some(self.color.with(|color| text::upper(color.trim()))),
            notes: Some(self.notes.with(|notes| notes.trim().to_owned())).filter(|notes| !notes.is_empty()),
            slots: slots.iter().enumerate().map(|(index, slot)| slot.to_dto(index)).collect(),
            log_list_id: self.list_id(),
        }
    }

    /// Code, nom et couleur.
    fn has_valid_properties(&self) -> bool {
        let code = self.typed_code();
        let missing = if code.is_empty() {
            Some("Le code de l'horloge est obligatoire (ex. MATIN) : Propriétés")
        } else if self.name.with(|name| name.trim().is_empty()) {
            Some("Le nom de l'horloge est obligatoire : Propriétés")
        } else {
            None
        };
        if let Some(missing) = missing {
            self.set_status(missing, true);
            self.rename_requested.raise(&());
            return false;
        }
        if !self.color.with(|color| is_color(color.trim())) {
            self.set_status("Couleur attendue au format #RRGGBB (ou un clic sur la palette)", true);
            return false;
        }
        let own_id = self.own_id();
        if let Some(taken) = self.row(|row| row.id() != own_id && text::upper(row.code()) == code) {
            self.set_status(format!("Le code {code} est déjà pris par « {} »", taken.name()), true);
            return false;
        }
        true
    }

    /// Le premier creneau incomplet est choisi, et sa raison dite.
    fn has_valid_slots(&self) -> bool {
        for (index, slot) in self.slots.to_vec().into_iter().enumerate() {
            if let Some(problem) = self.slot_problem(index) {
                self.set_selected_slot(Some(slot));
                self.set_status(problem, true);
                return false;
            }
        }
        true
    }

    fn slot_problem(&self, index: usize) -> Option<String> {
        let slot = self.slots.get(index)?;
        let number = index + 1;
        let is_main = self.list_id() == LogListDto::MAIN_ID;
        // Nature plus recente que ce poste : il ne sait pas la renvoyer sans la perdre.
        if slot.is_newer_kind() {
            return Some(format!(
                "Créneau {number} : créneau d'un type plus récent, que ce poste ne sait pas enregistrer : mettez ce poste à jour (rien n'a été envoyé)"
            ));
        }
        let problem = match slot.kind.get() {
            // Un serveur de moins de 1.30 accepterait le creneau, perdrait ses cas et l'ignorerait a l'antenne.
            ClockSlotKind::Condition if !self.store.supports_condition_slots() => Some(TOO_OLD_SERVER.to_owned()),
            ClockSlotKind::Condition if !is_main => Some(MAIN_LIST_ONLY.to_owned()),
            ClockSlotKind::Condition => {
                clock_conditions::problem(&slot.to_dto(index)).map(|problem| format!("Créneau {number} (condition), {problem}"))
            }
            ClockSlotKind::Pick if slot.category.with(Option::is_none) => {
                Some(format!("Créneau {number} (titre tiré) : choisir une catégorie"))
            }
            ClockSlotKind::Item if slot.media_item_id.get().is_none() => {
                Some(format!("Créneau {number} (élément fixe) : choisir un élément de la médiathèque"))
            }
            ClockSlotKind::ListInsert if !is_main => Some(format!(
                "Créneau {number} (écran) : un créneau Écran ne se place que dans une horloge de la liste principale"
            )),
            ClockSlotKind::ListInsert => match slot.list_id() {
                None => Some(format!("Créneau {number} (écran) : choisir la liste de l'écran (PUB15, PUB45…)")),
                list if self.places_list_before(index, list) => {
                    Some(format!("Créneau {number} (écran) : cet écran est déjà placé dans l'horloge"))
                }
                _ => None,
            },
            ClockSlotKind::VoiceTrack if !is_main => Some(format!(
                "Créneau {number} (voice track) : un emplacement voice track ne se place que dans une horloge de la liste principale"
            )),
            _ => None,
        };
        let (offset, target) = (slot.offset_ms.get(), self.target_ms());
        problem.or_else(|| {
            (slot.shows_offset() && target > 0 && offset > target)
                .then(|| format!("Créneau {number} : l'heure {} dépasse la cible {}", time(offset), time(target)))
        })
    }

    fn places_list_before(&self, index: usize, list_id: Option<i32>) -> bool {
        self.slots.with(|slots| {
            slots[..index]
                .iter()
                .any(|slot| slot.kind.get() == ClockSlotKind::ListInsert && slot.list_id() == list_id)
        })
    }

    fn show_saved(&self, sent: &ClockDto, saved: ClockDto) {
        let code = text::upper(&saved.code);
        let mut clocks = self.dtos_without(|row| row.id() == saved.id || text::upper(row.code()) == code);
        clocks.push(saved.clone());
        self.quietly(|| {
            self.selected.set(None);
        });
        self.rebuild_rows(clocks);
        match lost_condition_cases(sent, &saved) {
            // Le serveur annonce 1.30 sans savoir le faire : l'horloge reste affichee telle que l'operateur l'a faite, non enregistree, mais elle existe
            // desormais sur le serveur, sous son numero.
            Some(lost) => {
                self.quietly(|| {
                    self.selected.set(self.row(|row| row.id() == saved.id));
                    self.is_new.set(false);
                });
                self.is_dirty.set(true);
                if let Some(broken) = self.slots.get(lost) {
                    self.set_selected_slot(Some(broken));
                }
                self.set_status(
                    format!(
                        "Le serveur a enregistré l'horloge {} sans les cas du créneau {} (condition) tels qu'ils ont été faits : à l'antenne, ce \
                         créneau ne ferait pas ce qui est prévu. Mettez le serveur à jour, puis enregistrez de nouveau ; l'horloge reste non \
                         enregistrée sur ce poste.",
                        saved.code,
                        lost + 1
                    ),
                    true,
                );
            }
            None => {
                self.edit(&saved, false);
                self.set_status(
                    format!(
                        "Horloge {} enregistrée : {}, {}",
                        saved.code,
                        self.slot_count_text.get(),
                        self.balance_text()
                    ),
                    false,
                );
            }
        }
        self.saved.raise(&saved);
    }

    pub(super) fn revert(&self) {
        // La saisie en cours est abandonnee avec le reste.
        self.has_pending_input.set(false);
        match self.selected.get() {
            Some(row) => self.edit(&row.dto, false),
            None => {
                self.is_dirty.set(false);
                self.start_new();
            }
        }
        self.is_dirty.set(false);
        self.set_status("Modifications abandonnées", false);
    }
}

/// Rang du premier creneau Condition envoye dont l'horloge rendue par le serveur n'a plus les memes cas.
pub fn lost_condition_cases(sent: &ClockDto, saved: &ClockDto) -> Option<usize> {
    let mut back: Vec<_> = saved.slots.iter().collect();
    back.sort_by_key(|slot| slot.position);
    sent.slots.iter().enumerate().position(|(index, slot)| {
        if slot.kind != ClockSlotKind::Condition {
            return false;
        }
        let expected = clock_conditions::normalize(slot.branches.as_deref());
        let got = back
            .get(index)
            .filter(|slot| slot.kind == ClockSlotKind::Condition)
            .and_then(|slot| slot.branches.as_deref())
            .unwrap_or_default();
        got.is_empty() || got.len() != expected.len() || expected.iter().zip(got).any(|(a, b)| !is_same_case(a, b))
    })
}

/// Meme cas, a la forme pres : une source sans critere vaut une source absente, comme le serveur la rend.
fn is_same_case(a: &ClockSlotBranchDto, b: &ClockSlotBranchDto) -> bool {
    let source = |case: &ClockSlotBranchDto| case.source.clone().filter(|source| !clock_conditions::is_empty(Some(source)));
    let label = |case: &ClockSlotBranchDto| case.label.as_deref().unwrap_or_default().trim().to_owned();
    (a.days_mask, a.from_minute, a.to_minute, a.kind, a.media_item_id) == (b.days_mask, b.from_minute, b.to_minute, b.kind, b.media_item_id)
        && source(a) == source(b)
        && label(a) == label(b)
}
