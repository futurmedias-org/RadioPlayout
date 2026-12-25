//! `grid`, `exception`, `lists`, `list add`, `list remove`.

use radio_contracts::text::eq_ignore_case;
use radio_contracts::{GridAssignmentDto, GridExceptionDto, LogListDto, grid_rotation};

use super::Program;
use super::format::{self, date, day_or_all, hours, log_date, number};
use crate::error::Result;

impl Program<'_> {
    pub(super) async fn set_grid(&self, day: &str, hour: &str, clock: &str) -> Result<()> {
        let options = self.cli.options;
        let clock_id = if eq_ignore_case(clock, "none") {
            0
        } else {
            self.clock(clock).await?.id
        };
        let rotation = options.get("rotation").unwrap_or(grid_rotation::DEFAULT);
        let log_list_id = self.wanted_list().await?;
        let sequence = options.get("sequence").filter(|code| !eq_ignore_case(code, "none"));
        let music_template_id = match sequence {
            Some(code) => Some(self.sequence(code).await?.id),
            None => None,
        };
        let (days, hours) = (day_or_all(day)?, hours(hour)?);
        let cell = |day_of_week: i32, hour: i32| GridAssignmentDto {
            day_of_week,
            hour,
            clock_id,
            rotation: rotation.to_owned(),
            log_list_id,
            music_template_id,
        };
        let cells: Vec<_> = days
            .iter()
            .flat_map(|day| hours.iter().map(move |hour| (*day, *hour)))
            .map(|(day, hour)| cell(day, hour))
            .collect();
        self.scheduling.set_grid(self.station.id, &cells).await?;
        let sequence = sequence.map(|code| format!(" + sequence {code}")).unwrap_or_default();
        tracing::info!(
            "{} case(s) de grille ({rotation}, liste {log_list_id}) -> {clock}{sequence}",
            cells.len()
        );
        Ok(())
    }

    pub(super) async fn add_exception(&self, day: &str, hour: &str, clock: &str) -> Result<()> {
        let options = self.cli.options;
        let clock = self.clock(clock).await?;
        let day = date(day)?;
        let hour = if eq_ignore_case(hour, "day") { None } else { Some(number(hour)?) };
        let music_template_id = match options.get("sequence") {
            Some(code) => Some(self.sequence(code).await?.id),
            None => None,
        };
        let exception = GridExceptionDto {
            date: day,
            hour,
            clock_id: clock.id,
            note: options.owned("note"),
            music_template_id,
            ..Default::default()
        };
        let saved = self.scheduling.add_exception(self.station.id, &exception).await?;
        let hour = hour.map_or_else(|| "journee".to_owned(), |hour| format!("{hour}h"));
        tracing::info!("Exception {} {hour} -> {} (id {})", log_date(day), clock.code, saved.id);
        Ok(())
    }

    pub(super) async fn print_lists(&self) -> Result<()> {
        for l in self.scheduling.lists(self.station.id).await? {
            let minute = l
                .insert_offset_min
                .map(|minute| format!("insertion H+{minute:02}"))
                .unwrap_or_default();
            say!("{:>3}  {:<12} {:<32} {minute}", l.id, l.code, l.name);
        }
        Ok(())
    }

    pub(super) async fn add_list(&self, code: &str) -> Result<()> {
        let options = self.cli.options;
        let target_seconds = options.get("target").map(format::number::<i32>).transpose()?;
        let list = LogListDto {
            id: 0,
            station_id: self.station.id,
            code: code.to_owned(),
            name: options.get("name").unwrap_or(code).to_owned(),
            insert_offset_min: options.opt_int("minute"),
            sort_order: options.int("order", 0),
            target_ms: target_seconds.map(|seconds| seconds.saturating_mul(1000)),
        };
        let saved = self.scheduling.save_list(&list).await?;
        tracing::info!("Liste {} (#{}) enregistree", saved.code, saved.id);
        Ok(())
    }

    pub(super) async fn remove_list(&self, code: &str) -> Result<()> {
        let id = self.list_id(Some(code)).await?;
        let deleted = self.scheduling.delete_list(self.station.id, id).await?;
        tracing::info!(
            "Liste {code} : {}",
            if deleted {
                "supprimee (grille, exceptions et heures comprises)"
            } else {
                "introuvable"
            }
        );
        Ok(())
    }
}
