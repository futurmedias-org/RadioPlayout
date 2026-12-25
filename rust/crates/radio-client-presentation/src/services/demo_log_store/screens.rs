//! Ecrans dans une heure du LOG : retrait de l'ecran (contrat 1.29), d'une de ses lignes, deplacement du bloc (1.34).

use radio_client_core::Result;
use radio_contracts::{DateTime, LogEntryDto, LogHourDto, LogListDto, ScreenMovePreviewDto, ScreenMoveTiming, free_hour_rules};
use radio_contracts::{screen_blocks, screen_in_hour_rules};

use super::hours::{edited_by, retime};
use super::{State, conflict, invalid, unsupported};
use crate::support::{count, ms_between};
use crate::view_models::time_text::item_label;

/// Heure avec son ecran deplace, avant tout enregistrement.
struct Move {
    entries: Vec<LogEntryDto>,
    /// Ligne qui herite de l'heure fixe de l'ecran.
    heir: Option<usize>,
    /// Ligne que ce repere couperait, et de combien.
    cut: Option<(String, i32)>,
}

fn screen_of(e: &LogEntryDto) -> Option<i32> {
    e.screen_list_id
}

impl State {
    /// « Retirer l'écran de cette heure » : l'heure de l'ecran est videe dans sa liste, ses copies quittent l'heure principale.
    pub(super) fn remove_screen(&mut self, hour_start: DateTime, list: i32) -> Result<LogHourDto> {
        if !self.options.free_hours {
            return unsupported(free_hour_rules::TOO_OLD);
        }
        if list == LogListDto::MAIN_ID {
            return invalid("La liste principale n'est pas un écran.");
        }
        self.calls.free_hours += 1;
        let mut hour = self.planned_hour(hour_start, None)?;
        if let Some(screen) = self.hour_of(list, hour_start) {
            if screen.state == 1 {
                return conflict(format!(
                    "L'écran de {} est déjà passé à l'antenne (inséré par son événement) : il ne peut plus être retiré de l'heure.",
                    self.hour_label(hour_start)
                ));
            }
            let empty = LogHourDto {
                entries: Vec::new(),
                state: 0,
                ..screen.clone()
            };
            self.put(list, edited_by(empty, &self.options.current_user));
        }
        let before = hour.entries.len();
        hour.entries.retain(|e| screen_of(e) != Some(list));
        Ok(if hour.entries.len() == before {
            hour
        } else {
            self.store_timed(hour)
        })
    }

    /// Meme regle que le serveur : la copie designee, le meme rang dans l'heure de l'ecran ; une heure fixe passe a la ligne suivante de l'ecran.
    pub(super) fn remove_screen_line(&mut self, hour_start: DateTime, list: i32, entry_id: i64) -> Result<LogHourDto> {
        self.screen_edit()?;
        let mut hour = self.planned_hour(hour_start, None)?;
        let copies = screen_blocks::lines(&hour.entries, list, screen_of);
        let Some((rank, at)) = copies.into_iter().enumerate().find(|(_, i)| hour.entries[*i].id == entry_id) else {
            return invalid("Cette ligne n'est plus dans l'écran : relisez l'heure.");
        };
        let gone = hour.entries.remove(at);
        if gone.timing != 0
            && let Some(heir) = hour.entries.get_mut(at).filter(|e| screen_of(e) == Some(list))
        {
            heir.timing = gone.timing;
            heir.fixed_time_utc = gone.fixed_time_utc;
        }
        if let Some(mut screen) = self.hour_of(list, hour_start).filter(|s| rank < s.entries.len()).cloned() {
            screen.entries.remove(rank);
            self.put(list, edited_by(screen, &self.options.current_user));
        }
        let hour = edited_by(hour, &self.options.current_user);
        Ok(self.store_timed(hour))
    }

    /// Meme regle que le serveur : le bloc entier, jamais au milieu d'un autre ecran ; l'heure fixe reste au meme instant (la ligne qui prend la place en herite).
    pub(super) fn move_screen(
        &mut self,
        hour_start: DateTime,
        list: i32,
        position: i32,
        expected_version: Option<i32>,
        timing: ScreenMoveTiming,
    ) -> Result<LogHourDto> {
        self.screen_edit()?;
        let hour = self.planned_hour(hour_start, None)?;
        if expected_version.is_some_and(|v| v != hour.version) {
            return conflict(format!(
                "L'heure a été modifiée entre-temps (version {}) : relisez-la, puis recommencez.",
                hour.version
            ));
        }
        let Move { mut entries, heir, cut } = self.plan_move(&hour, list, position)?;
        if let Some((title, _)) = cut {
            match timing {
                ScreenMoveTiming::Ask => {
                    return conflict(format!(
                        "L'heure fixe couperait « {title} » : choisissez de la garder ou de la rendre souple."
                    ));
                }
                ScreenMoveTiming::MakeSoft => heir.into_iter().for_each(|i| entries[i].timing = 2),
                _ => {}
            }
        }
        let hour = edited_by(LogHourDto { entries, ..hour }, &self.options.current_user);
        Ok(self.store_timed(hour))
    }

    pub(super) fn preview_screen_move(&mut self, hour_start: DateTime, list: i32, position: i32) -> Result<ScreenMovePreviewDto> {
        if !self.options.screen_edits {
            return unsupported(screen_in_hour_rules::TOO_OLD);
        }
        let hour = self.planned_hour(hour_start, None)?;
        let first = hour.entries.iter().find(|e| screen_of(e) == Some(list));
        let fixed_time_utc = first.filter(|e| e.timing != 0).and_then(|e| e.fixed_time_utc);
        let Move { entries, heir, cut } = self.plan_move(&hour, list, position)?;
        let (cut_title, cut_ms) = cut.map_or((None, 0), |(title, ms)| (Some(title), ms));
        Ok(ScreenMovePreviewDto {
            position: entries.iter().position(|e| screen_of(e) == Some(list)).map_or(-1, count),
            fixed_time_utc,
            heir: heir.map(|i| item_label(&entries[i].artist, &entries[i].title)),
            cut_title,
            cut_ms,
        })
    }

    fn screen_edit(&mut self) -> Result<()> {
        if !self.options.screen_edits {
            return unsupported(screen_in_hour_rules::TOO_OLD);
        }
        self.calls.screen_edits += 1;
        Ok(())
    }

    /// Bloc deplace, heure fixe a la ligne qui prend sa place, et la coupure que ce repere ferait (calcul a blanc).
    fn plan_move(&self, hour: &LogHourDto, list: i32, position: i32) -> Result<Move> {
        let mut entries = hour.entries.clone();
        let lines = screen_blocks::lines(&entries, list, screen_of);
        let Some(&start) = lines.first() else {
            return invalid("L'écran n'est plus dans l'heure : relisez l'heure.");
        };
        if !screen_blocks::is_contiguous(&entries, list, screen_of) {
            return conflict("Les lignes de l'écran ne se suivent plus : relisez l'heure.");
        }
        let mut block: Vec<_> = entries.drain(start..start + lines.len()).collect();
        let position = usize::try_from(position).unwrap_or(0);
        let to = screen_blocks::snap(&entries, position, screen_of, position <= start);
        let (timing, fixed) = (block[0].timing, block[0].fixed_time_utc);
        let mut heir = None;
        if to != start && timing != 0 {
            if let Some(line) = entries.get_mut(start).filter(|e| e.timing == 0) {
                line.timing = timing;
                line.fixed_time_utc = fixed;
                heir = Some(if to <= start { start + block.len() } else { start });
            }
            block[0].timing = 0;
            block[0].fixed_time_utc = None;
        }
        entries.splice(to..to, block);
        let mut cut = None;
        if let (Some(at @ 1..), 1, Some(fixed)) = (heir, timing, fixed) {
            let mut dry = LogHourDto {
                entries: entries.clone(),
                ..hour.clone()
            };
            dry.entries[at].timing = 0;
            dry.entries[at].fixed_time_utc = None;
            let natural = retime(dry, self.options.time_zone).entries[at].scheduled_at_utc;
            let over = ms_between(natural, fixed);
            let before = &entries[at - 1];
            cut = (over > 1000).then(|| (item_label(&before.artist, &before.title), over as i32));
        }
        Ok(Move { entries, heir, cut })
    }
}
