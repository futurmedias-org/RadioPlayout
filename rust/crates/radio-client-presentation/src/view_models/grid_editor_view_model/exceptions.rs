use std::rc::Rc;

use radio_contracts::GridExceptionDto;

use super::{GridEditorViewModel, GridExceptionRowViewModel, background, local_now};
use crate::services::ConfirmRequest;

impl GridEditorViewModel {
    pub(super) fn exception_row(&self, dto: GridExceptionDto, clock: &str, sequence: &str) -> Rc<GridExceptionRowViewModel> {
        GridExceptionRowViewModel::new(dto, clock, sequence, local_now().date())
    }

    pub(super) fn take_exceptions(&self, mut exceptions: Vec<GridExceptionDto>) {
        exceptions.sort_by_key(|exception| (exception.date, exception.hour));
        let rows = exceptions.into_iter().map(|dto| {
            let (clock, sequence) = (self.clock_name(dto.clock_id), self.sequence_name(dto.music_template_id));
            self.exception_row(dto, &clock, &sequence)
        });
        self.exceptions.replace_all(rows.collect::<Vec<_>>());
    }

    pub(super) async fn add_exception(&self) {
        let Some(clock) = self.new_exception_clock.get() else {
            self.set_status("Choisir une horloge pour l'exception", true);
            return;
        };
        let hour = self.new_exception_hour.get();
        if hour.is_some_and(|hour| !(0..24).contains(&hour)) {
            self.set_status("Heure d'exception entre 0 et 23 (vide = toute la journée)", true);
            return;
        }
        let exception = GridExceptionDto {
            id: 0,
            date: self.new_exception_date.get().0,
            hour,
            clock_id: clock.id(),
            note: Some(self.new_exception_note.with(|note| note.trim().to_owned())).filter(|note| !note.is_empty()),
            log_list_id: self.list_id(),
            music_template_id: self.exception_sequence.with(|sequence| sequence.id),
        };
        let list_id = exception.log_list_id;
        self.is_busy.set(true);
        let (store, station) = (self.store.clone(), self.station_id);
        match background(async move { store.add_exception(station, &exception).await }).await {
            Err(error) => self.set_status(format!("Exception refusée : {error}"), true),
            Ok(saved) => {
                let sequence = self.sequence_name(saved.music_template_id);
                let row = self.exception_row(saved, clock.name(), &sequence);
                // Une autre liste a pu s'ouvrir pendant l'appel : l'exception est chez la sienne.
                if self.list_id() == list_id {
                    self.insert_exception(&row);
                }
                self.new_exception_note.set("");
                let sequence = if sequence.is_empty() { sequence } else { format!(" + {sequence}") };
                self.set_status(
                    format!("Exception {} {} → {}{sequence}", row.date_text, row.hour_text, clock.name()),
                    false,
                );
                self.written.raise(&());
            }
        }
        self.is_busy.set(false);
    }

    /// A sa place ; celle du meme jour et de la meme heure est remplacee.
    fn insert_exception(&self, row: &Rc<GridExceptionRowViewModel>) {
        let when = |row: &GridExceptionRowViewModel| (row.dto.date, row.dto.hour);
        self.exceptions
            .retain(|other| other.dto.id != row.dto.id && when(other) != when(row));
        let index = self
            .exceptions
            .with(|rows| rows.iter().take_while(|other| when(other) < when(row)).count());
        self.exceptions.insert(index, row.clone());
    }

    pub(super) async fn remove_exception(&self, row: Rc<GridExceptionRowViewModel>) {
        let question = ConfirmRequest::destructive(
            format!("Supprimer l'exception du {} ({}) ?", row.date_text, row.hour_text),
            format!("{} ne remplacera plus la grille ce jour-là.", row.what_text()),
            "Supprimer l'exception",
        );
        if !self.dialogs.confirm(question).await {
            return;
        }
        self.is_busy.set(true);
        let (store, station, id) = (self.store.clone(), self.station_id, row.dto.id);
        match background(async move { store.remove_exception(station, id).await }).await {
            Err(error) => self.set_status(format!("Suppression refusée : {error}"), true),
            Ok(_) => {
                self.exceptions.retain(|other| other.dto.id != id);
                self.set_status("Exception supprimée", false);
                self.written.raise(&());
            }
        }
        self.is_busy.set(false);
    }
}
