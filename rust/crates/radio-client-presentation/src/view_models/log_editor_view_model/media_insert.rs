//! Composer une heure depuis la mediatheque : fenetre « Ajouter des éléments » et titres deposes dans la liste du jour. L'heure doit etre l'heure choisie,
//! modifiable et pas encore passee ; un element ne se pose jamais au milieu d'un ecran pub, il va au bord le plus proche ; plusieurs elements gardent leur ordre.

use radio_contracts::screen_blocks;

use super::{Hour, LogEditorViewModel, LogEntryViewModel, lines::line_at};
/// Ou des elements iront : leur rang dans l'heure, et la phrase qui dit un recalage au bord d'un ecran.
#[derive(Debug, Clone)]
pub struct LogMediaPlace {
    pub hour: Hour,
    pub position: i32,
    pub notice: Option<String>,
}

/// Combien d'elements sont entres, et le refus du premier qui n'est pas entre.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LogMediaInsertOutcome {
    pub inserted: usize,
    pub refusal: Option<String>,
}

fn screen_name(line: &LogEntryViewModel) -> &str {
    line.screen_name().filter(|name| !name.is_empty()).unwrap_or("écran pub")
}

fn index_of(hour: &Hour, entry: &LogEntryViewModel) -> Option<usize> {
    hour.lines().iter().position(|l| l.id() == entry.id())
}

impl LogEditorViewModel {
    /// Pourquoi rien ne peut entrer dans l'heure. S'ecrit apres « Dépôt refusé : » ou « Insertion refusée : ».
    pub fn media_insert_refusal(&self, hour: Option<&Hour>) -> Option<String> {
        let Some(hour) = hour else {
            return Some("choisissez d'abord une heure".to_owned());
        };
        let label = &hour.label;
        if !hour.is_generated() {
            Some(format!("heure {label} non générée : régénérez-la d'abord"))
        } else if !self.is_not_past(hour) {
            Some(format!("heure {label} passée"))
        } else if hour.is_loaded() && !hour.loaded_editable.get() {
            Some(format!("heure {label} chargée dans la playlist : elle se modifie à l'antenne"))
        } else if !hour.is_log_editable() {
            Some(format!("heure {label} non modifiable"))
        } else if self.selected_hour.get().as_ref() != Some(hour) {
            Some(format!("autre heure : cliquez d'abord dans l'heure {label}"))
        } else if self.is_busy.get() {
            Some("modification en cours, réessayez dans un instant".to_owned())
        } else {
            None
        }
    }

    /// Place avant la ligne d'indice `index` (le nombre de lignes : en fin d'heure).
    pub fn place_in(hour: &Hour, index: usize) -> LogMediaPlace {
        let lines = hour.lines();
        let mut index = index.min(lines.len());
        let mut notice = None;
        let screen = |i: usize| lines.get(i).and_then(|l| l.dto.screen_list_id);
        if index > 0 && screen(index).is_some() && screen(index - 1) == screen(index) {
            let (start, end) = screen_blocks::range(&lines, index, |l| l.dto.screen_list_id);
            let name = screen_name(&lines[start]);
            let side;
            (index, side) = if index - start <= end - index {
                (start, "avant")
            } else {
                (end, "après")
            };
            notice = Some(format!("placé {side} l'écran « {name} », pour ne pas le couper"));
        }
        let position = match (lines.get(index), lines.last()) {
            (Some(line), _) => line.position(),
            (None, Some(last)) => last.position() + 1,
            (None, None) => 0,
        };
        LogMediaPlace {
            hour: hour.clone(),
            position,
            notice,
        }
    }

    /// Place apres une ligne (`None` : en fin d'heure) ; apres tout l'ecran si elle est dans un ecran.
    pub fn place_after(hour: &Hour, anchor: Option<&LogEntryViewModel>) -> LogMediaPlace {
        let lines = hour.lines();
        let at = anchor.and_then(|anchor| index_of(hour, anchor));
        let index = at.map_or(lines.len(), |at| screen_blocks::range(&lines, at, |l| l.dto.screen_list_id).1);
        Self::place_in(hour, index)
    }

    /// Place d'un depot avant ou apres une ligne de la liste du jour.
    pub fn place_at(entry: &LogEntryViewModel, after: bool) -> Option<LogMediaPlace> {
        let hour = entry.hour()?;
        let at = index_of(&hour, entry)?;
        Some(Self::place_in(&hour, at + usize::from(after)))
    }

    /// Ou une place se trouve, en mots : « après « Titre » », « en début d'heure », « en fin d'heure ».
    pub fn where_text(place: &LogMediaPlace) -> String {
        let lines = place.hour.lines();
        let index = lines.iter().take_while(|l| l.position() < place.position).count();
        if index >= lines.len() {
            return "en fin d'heure".to_owned();
        }
        match index.checked_sub(1).map(|before| &lines[before]) {
            None => "en début d'heure".to_owned(),
            Some(before) if before.is_in_screen() => format!("après l'écran « {} »", screen_name(before)),
            Some(before) => format!("après {}", before.quoted()),
        }
    }

    pub fn say_drop_refusal(&self, reason: &str) {
        self.set_status(format!("Dépôt refusé : {reason}"), true);
    }

    /// Insere des elements a une place, dans cet ordre ; le dernier devient la ligne choisie. Un refus arrete la suite : ce qui est entre reste.
    pub async fn insert_media_range(&self, place: &LogMediaPlace, media_ids: &[i64], labels: &[String]) -> LogMediaInsertOutcome {
        if media_ids.is_empty() {
            return LogMediaInsertOutcome::default();
        }
        if let Some(refusal) = self.media_insert_refusal(Some(&place.hour)) {
            self.set_status(format!("Insertion refusée : {refusal}"), true);
            return LogMediaInsertOutcome {
                inserted: 0,
                refusal: Some(refusal),
            };
        }
        let (at, label) = (place.hour.hour_start_utc, &place.hour.label);
        let where_ = Self::where_text(place);
        let mut inserted = 0;
        let mut refusal = None;
        self.run(async {
            let list = self.list_id();
            for (id, position) in media_ids.iter().copied().zip(place.position..) {
                let dto = self
                    .call(move |store, station| async move { store.insert_entry_in(station, at, position, id, list).await })
                    .await;
                match dto {
                    Ok(dto) => {
                        let line = line_at(&dto, position).map(|e| e.id);
                        self.apply_hour(dto, line);
                        inserted += 1;
                    }
                    Err(error) => {
                        refusal = Some(error.to_string());
                        break;
                    }
                }
            }
            Ok(())
        })
        .await;
        match &refusal {
            Some(refusal) if inserted == 0 => self.set_status(format!("Insertion refusée : {refusal}"), true),
            Some(refusal) => self.set_status(
                format!(
                    "{inserted} sur {} ajoutés à l'heure {label} ; la suite est refusée : {refusal}",
                    media_ids.len()
                ),
                true,
            ),
            None => {
                let what = match labels.first() {
                    _ if inserted > 1 => format!("{inserted} éléments ajoutés"),
                    Some(title) => format!("« {title} » ajouté"),
                    None => "1 élément ajouté".to_owned(),
                };
                let notice = place.notice.as_ref().map(|n| format!(" ({n})")).unwrap_or_default();
                self.set_status(format!("{what} à l'heure {label}, {where_}{notice}"), false);
            }
        }
        LogMediaInsertOutcome { inserted, refusal }
    }

    pub fn expand_all_hours(&self) {
        for hour in self.hours.to_vec().iter().filter(|h| h.is_generated()) {
            hour.is_expanded.set(true);
        }
    }

    /// Replie tous les blocs sauf l'heure choisie.
    pub fn collapse_other_hours(&self) {
        let selected = self.selected_hour.get();
        for hour in self.hours.to_vec() {
            hour.is_expanded.set(selected.as_ref() == Some(&hour));
        }
    }
}
