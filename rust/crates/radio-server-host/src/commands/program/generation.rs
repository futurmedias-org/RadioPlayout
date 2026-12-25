//! `generate`, `preview`.

use std::time::Duration;

use radio_contracts::{ConflictSeverity, DateTime, GenerationReportDto, ScheduleConflictDto, schedule_conflict_text};
use radio_server_core::grid_time::floor_hour;
use radio_server_core::scheduling::scheduling_service::GenerationOptions;

use super::Program;
use super::format::{add_hours, date, number, station_midnight, zoned};
use crate::commands::COMMAND_LINE;
use crate::error::Result;

/// Une seule generation a la fois par station : si celle du serveur tourne, on l'attend.
const LOCK_WAIT: Duration = Duration::from_secs(120);

impl Program<'_> {
    /// Toutes les listes (ecrans d'abord, puis la principale qui reserve leur place), sauf `--list` (`MAIN` : la principale seule).
    pub(super) async fn generate(&self, args: &[&str]) -> Result<u8> {
        let options = self.cli.options;
        let from = match args.first() {
            Some(day) => station_midnight(date(day)?, 0, self.zone)?,
            None => floor_hour(DateTime::utc_now()),
        };
        let to = add_hours(from, args.get(1).map_or(Ok(24), |hours| number(hours))?)?;
        let options = GenerationOptions {
            overwrite: !options.has("keep"),
            seed: options.opt_int("seed"),
            log_list_id: self.wanted_list().await?,
            keep_manual: options.has("keep-manual"),
            requested_by: Some(COMMAND_LINE.to_owned()),
            requested_from: Some(crate::configuration::machine_name()),
            all_lists: !options.has("list"),
            lock_wait: Some(LOCK_WAIT),
            ..Default::default()
        };
        let report = self.scheduling.generate(self.station.id, from, to, &options).await?;
        self.print_report(&report);
        Ok(u8::from(report.errors() > 0))
    }

    fn print_report(&self, r: &GenerationReportDto) {
        let hour = |utc| zoned(utc, self.zone, "%a %d/%m %H:%M");
        let (from, to, summary) = (
            hour(r.from_utc),
            hour(r.to_utc),
            schedule_conflict_text::summary(r.errors(), r.warnings()),
        );
        let hours = format!("{} heure(s) generee(s), {} ignoree(s)", r.hours_generated, r.hours_skipped);
        say!(
            "Generation {from} -> {to} : {hours}, {} elements · {summary} · {:.2} s",
            r.entries,
            r.elapsed_seconds
        );
        for l in r.lists.iter().flatten() {
            let hours = format!("{:>4} heure(s) generee(s), {:>4} ignoree(s)", l.hours_generated, l.hours_skipped);
            say!("  {:<28} {hours}, {:>6} elements", l.name, l.entries);
        }
        let mut starts: Vec<DateTime> = r.conflicts.iter().map(|c| c.hour_start_utc).collect();
        starts.sort();
        starts.dedup();
        for start in starts {
            let conflicts: Vec<_> = r.conflicts.iter().filter(|c| c.hour_start_utc == start).collect();
            let count = |severity| i32::try_from(conflicts.iter().filter(|c| c.severity == severity).count()).unwrap_or(i32::MAX);
            let counts = schedule_conflict_text::counts(count(ConflictSeverity::Error), count(ConflictSeverity::Warning));
            say!(
                "  {} : {}",
                hour(start),
                if counts.is_empty() {
                    "informations seulement"
                } else {
                    counts.as_str()
                }
            );
            print_conflicts(conflicts, "     ");
        }
        if r.conflicts.is_empty() {
            say!("  Aucun conflit.");
        }
    }

    pub(super) async fn preview(&self, day: &str, hours: Option<&str>) -> Result<()> {
        let from = station_midnight(date(day)?, 0, self.zone)?;
        let to = add_hours(from, hours.map_or(Ok(24), number)?)?;
        let preview = self
            .scheduling
            .preview(self.station.id, from, to, self.wanted_list().await?)
            .await?;
        for h in preview.hours {
            let state = match h.exists {
                false => "non generee",
                true if h.state == 1 => "CHARGEE",
                true if h.is_manually_edited => "planifiee, modifiee a la main",
                true => "planifiee",
            };
            let at = zoned(h.hour_start_utc, self.zone, "%a %d/%m %H:%M");
            let clock = h.clock_name.as_deref().unwrap_or("(trou de grille)");
            say!("{at}  {clock:<32} {state:<30} {}", h.exception_note.as_deref().unwrap_or_default());
        }
        Ok(())
    }
}

/// Les plus graves d'abord, puis dans l'ordre de l'heure.
pub(super) fn print_conflicts(mut conflicts: Vec<&ScheduleConflictDto>, indent: &str) {
    conflicts.sort_by_key(|c| (std::cmp::Reverse(c.severity.value()), c.position.unwrap_or(i32::MAX)));
    for c in conflicts {
        // Trois lignes : gravite, libelle et position ; la phrase ; le conseil. Le detail technique reste dans l'API.
        let position = c.position.map(|position| format!(" #{}", position + 1)).unwrap_or_default();
        let advice = c
            .advice
            .clone()
            .unwrap_or_else(|| schedule_conflict_text::default_advice(c.kind, Some(c.severity)));
        let (severity, label) = (
            schedule_conflict_text::severity_label(c.severity),
            schedule_conflict_text::label(c.kind, c.severity),
        );
        say!("{indent}{severity:<11} {label}{position}");
        say!("{indent}   {}", c.message);
        say!("{indent}   -> {advice}");
    }
}
