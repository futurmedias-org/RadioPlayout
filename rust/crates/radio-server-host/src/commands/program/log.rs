//! `log`, `export`, `import`, `replace`, `remove`, `move`, `load` : les heures generees.

use std::sync::Arc;

use chrono::TimeDelta;
use radio_contracts::{DateTime, LogEntryDto, LogHourDto, screen_group_text};
use radio_server_core::PlaylistStore;
use radio_server_core::scheduling::LogLoader;
use radio_server_core::scheduling::log_loader::{DEFAULT_HORIZON, LoaderPlaylist};
use radio_server_core::scheduling::scheduling_service::Author;
use radio_server_core::scheduling::screen_reservation::screen_integration;

use super::Program;
use super::format::{add_hours, date, mm_ss, number, or_null, read_text, signed, station_hour, station_midnight, timing_label, zoned};
use super::generation::print_conflicts;
use crate::commands::playlist;
use crate::error::Result;

const NO_AUTHOR: Author<'static> = Author { by: None, from: None };

impl Program<'_> {
    /// Un jour, ou une seule heure.
    pub(super) async fn print_log(&self, day: &str, hour: Option<&str>) -> Result<()> {
        let day = date(day)?;
        let (from, to) = match hour {
            Some(hour) => {
                let from = station_hour(day, number(hour)?, self.zone)?;
                (from, add_hours(from, 1)?)
            }
            None => (station_midnight(day, 0, self.zone)?, station_midnight(day, 1, self.zone)?),
        };
        let hours = self
            .scheduling
            .hours(self.station.id, from, to, true, self.wanted_list().await?)
            .await?;
        if hours.is_empty() {
            say!("Aucune heure generee sur cette plage.");
        }
        hours.iter().for_each(|hour| self.print_hour(hour));
        Ok(())
    }

    fn print_hour(&self, h: &LogHourDto) {
        let length = |entries: &mut dyn Iterator<Item = &LogEntryDto>| entries.map(|entry| i64::from(entry.air_length_ms)).sum::<i64>();
        let integrated = length(&mut h.entries.iter().filter(|entry| entry.screen_list_id.is_some()));
        let integrated = if integrated > 0 {
            format!(" (ecrans integres : {})", mm_ss(integrated))
        } else {
            String::new()
        };
        let reserved = if h.screens_ms > 0 {
            format!(" (ecrans compris : {} reserves)", mm_ss(h.screens_ms.into()))
        } else {
            String::new()
        };
        let state = match h.state {
            1 => "CHARGEE dans la playlist",
            screen_integration::INTEGRATED_STATE => "INTEGREE a l'heure principale",
            _ => "planifiee",
        };
        let (at, clock) = (
            zoned(h.hour_start_utc, self.zone, "%a %d/%m %H:%M"),
            h.clock_name.as_deref().unwrap_or_default(),
        );
        say!(
            "=== {at} {clock} | {} elements | {}{integrated}{reserved} | {state}",
            h.entries.len(),
            signed(h.delta_ms)
        );
        let mut screen = None;
        for (index, e) in h.entries.iter().enumerate() {
            // Ecrans dans l'heure : en-tete au-dessus des lignes d'un ecran integre.
            if e.screen_list_id.is_some() && e.screen_list_id != screen {
                let group = length(
                    &mut h.entries[index..]
                        .iter()
                        .take_while(|other| other.screen_list_id == e.screen_list_id),
                );
                say!(
                    "       -- {}",
                    screen_group_text::header(e.screen_name.as_deref().unwrap_or("Écran"), group)
                );
            }
            screen = e.screen_list_id;
            let (at, timing) = (zoned(e.scheduled_at_utc, self.zone, "%H:%M:%S"), timing_label(e.timing));
            let (source, note) = (e.source_label.as_deref().unwrap_or_default(), e.note.as_deref().unwrap_or_default());
            let length = mm_ss(e.air_length_ms.into());
            say!(
                "{:>6} {at} {timing} {:<10} {:<24} {:<36} {length} {source} {note}",
                e.id,
                e.kind,
                e.artist,
                e.title
            );
        }
        print_conflicts(h.conflicts.iter().collect(), "   ! ");
    }

    pub(super) async fn export_hour(&self, day: &str, hour: &str) -> Result<()> {
        let start = station_hour(date(day)?, number(hour)?, self.zone)?;
        let format = self.cli.options.get("format").unwrap_or("xml");
        let body = self
            .scheduling
            .export_hour(self.station.id, start, format, self.wanted_list().await?)
            .await?;
        match self.cli.options.get("out") {
            Some(file) => {
                std::fs::write(file, body)?;
                tracing::info!("Heure exportee dans {file}");
            }
            None => crate::output::write(&body),
        }
        Ok(())
    }

    pub(super) async fn import_hour(&self, day: &str, hour: &str, file: &str) -> Result<()> {
        let start = station_hour(date(day)?, number(hour)?, self.zone)?;
        let (content, list) = (read_text(file)?, self.wanted_list().await?);
        let h = self
            .scheduling
            .import_hour(self.station.id, start, &content, list, NO_AUTHOR)
            .await?;
        tracing::info!("Heure importee : {} ligne(s), ecart {}", h.entries.len(), signed(h.delta_ms));
        Ok(())
    }

    /// `--item` : cet element ; sinon un autre tire par les regles.
    pub(super) async fn replace(&self, entry: &str) -> Result<()> {
        let item = self.cli.options.get("item").and_then(|item| item.trim().parse().ok());
        let h = self
            .scheduling
            .replace_entry(self.station.id, number(entry)?, item, None, NO_AUTHOR, None)
            .await?;
        let replaced = h
            .entries
            .iter()
            .find(|entry| entry.note.as_deref().is_some_and(|note| note.starts_with("remplac")));
        let (artist, title) = (or_null(replaced.map(|e| &e.artist)), or_null(replaced.map(|e| &e.title)));
        let note = or_null(replaced.and_then(|e| e.note.as_ref()));
        tracing::info!("Ligne remplacee : {artist} - {title} ({note}) ; heure {}", signed(h.delta_ms));
        Ok(())
    }

    pub(super) async fn remove(&self, entry: &str) -> Result<()> {
        let h = self
            .scheduling
            .remove_entry(self.station.id, number(entry)?, NO_AUTHOR, None)
            .await?;
        tracing::info!("Ligne retiree ; heure {}, {} elements", signed(h.delta_ms), h.entries.len());
        Ok(())
    }

    /// Positions comptees de 1.
    pub(super) async fn move_entry(&self, entry: &str, position: &str) -> Result<()> {
        let position = number::<i32>(position)?.saturating_sub(1);
        let h = self
            .scheduling
            .move_entry(self.station.id, number(entry)?, position, NO_AUTHOR, None)
            .await?;
        tracing::info!("Ligne deplacee ; heure {}", signed(h.delta_ms));
        Ok(())
    }

    /// Charge dans la playlist les heures dues.
    pub(super) async fn load(&self) -> Result<()> {
        let db = self.cli.db()?;
        let writer = playlist::writer(self.cli)?;
        let store = Arc::new(PlaylistStore::new(self.station.id, db, writer.clone()));
        store.load().await?;
        let horizon = TimeDelta::minutes(self.cli.options.int("horizon", DEFAULT_HORIZON.num_minutes() as i32).into());
        let store: Arc<dyn LoaderPlaylist> = store;
        let loaded = LogLoader::new(db.clone())
            .load_due_hours(self.station.id, &store, DateTime::utc_now(), horizon)
            .await?;
        playlist::finish(&writer).await;
        tracing::info!("{loaded} element(s) du log charges dans la playlist de {}", self.station.code);
        Ok(())
    }
}
