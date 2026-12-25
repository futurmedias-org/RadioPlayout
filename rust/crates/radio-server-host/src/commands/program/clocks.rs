//! `demo`, `clocks`.

use chrono::Local;
use radio_contracts::{ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, LogListDto, clock_conditions, voice_slot_rules};

use super::Program;
use super::format::{mm_ss, pick_source, timing_label};
use crate::error::Result;

impl Program<'_> {
    pub(super) async fn demo(&self) -> Result<()> {
        let code = self.cli.options.get("code").unwrap_or("STD");
        let clock = self.scheduling.create_default_programming(self.station.id, code).await?;
        let (code, station) = (&clock.code, &self.station.code);
        tracing::info!(
            "Horloge {code} ({} creneaux) creee et affectee a toute la grille de {station}",
            clock.slots.len()
        );
        Ok(())
    }

    pub(super) async fn print_clocks(&self) -> Result<()> {
        let id = self.station.id;
        let lists = self.scheduling.lists(id).await?;
        for clock in self.scheduling.clocks(id).await? {
            say!("{:>3}  {:<12} {}", clock.id, clock.code, clock.name);
            let judged = clock_conditions::judged_offsets_ms(&clock.slots, clock_conditions::HOUR_MS);
            for (slot, judged_ms) in clock.slots.iter().zip(judged) {
                say!("{}", describe_slot(slot, judged_ms, &lists));
                if slot.kind == ClockSlotKind::Condition {
                    print_cases(slot.branches.as_deref().unwrap_or_default());
                }
            }
        }
        self.print_sequences("sequence ").await?;
        let grid = self.scheduling.grid(id, Some(0)).await?;
        let exceptions = self.scheduling.exceptions(id, Some(Local::now().date_naive()), None).await?;
        let with_sequence = grid.iter().filter(|cell| cell.music_template_id.is_some()).count();
        say!(
            "Grille : {}/168 cases affectees ({with_sequence} avec sequence) ; {} exception(s) a venir",
            grid.len(),
            exceptions.len()
        );
        for x in &exceptions {
            let hour = x.hour.map_or_else(|| "journee".to_owned(), |hour| format!("{hour}h"));
            let sequence = x.music_template_id.map(|id| format!(" sequence #{id}")).unwrap_or_default();
            say!(
                "  {} {hour:<8} -> horloge #{}{sequence} {}",
                x.date,
                x.clock_id,
                x.note.as_deref().unwrap_or_default()
            );
        }
        let r = self.scheduling.rules(id).await?;
        let slow = if r.no_consecutive_slow { "interdit" } else { "autorise" };
        say!(
            "Regles : artiste {} min, titre {} min, album {} min, deux lents de suite {slow}, fenetre {} %, tolerance {} s",
            r.artist_separation_min,
            r.title_separation_min,
            r.album_separation_min,
            r.random_window_percent,
            r.hour_tolerance_sec
        );
        Ok(())
    }
}

fn describe_slot(s: &ClockSlotDto, judged_ms: i32, lists: &[LogListDto]) -> String {
    let kind = if s.kind == ClockSlotKind::ListInsert {
        "Ecran".to_owned()
    } else {
        s.kind.to_string()
    };
    let (offset, timing, label) = (
        mm_ss(s.offset_ms.into()),
        timing_label(s.timing),
        s.label.as_deref().unwrap_or_default(),
    );
    let mut line = format!("      {:>2}. {kind:<8} {offset:>5} {timing} {label:<16}", s.position + 1);
    if let Some(id) = s.log_list_id {
        let code = lists
            .iter()
            .find(|list| list.id == id)
            .map_or_else(|| format!("#{id}"), |list| list.code.clone());
        line += &format!(" liste {code}");
    }
    if let Some(id) = s.media_item_id {
        line += &format!(" element #{id}");
    }
    if let Some(id) = s.music_template_id {
        line += &format!(" modele #{id}");
    }
    let from_grid = s.music_template_id.is_none();
    match s.kind {
        ClockSlotKind::Template if from_grid => line += &format!(" sequence de la case, bloc {}", s.block),
        ClockSlotKind::Fill if from_grid && clock_conditions::is_empty(Some(&s.source)) => {
            line += &format!(" sequence de la case, bloc {}", s.block);
        }
        ClockSlotKind::Pick | ClockSlotKind::Fill => line += &format!(" {}", pick_source(&s.source)),
        _ => {}
    }
    if let Some(until) = s.fill_until_ms {
        line += &format!(" jusqu'a {}", mm_ss(until.into()));
    }
    if let Some(max) = s.max_items {
        line += &format!(" max {max}");
    }
    match s.kind {
        ClockSlotKind::VoiceTrack => line += &format!(" voix a enregistrer, {} s", voice_slot_rules::nominal(s.duration_ms) / 1000),
        ClockSlotKind::Condition => {
            line += &format!(
                " selon le jour et l'heure, jugee a {} de l'heure",
                clock_conditions::offset(judged_ms)
            )
        }
        _ => {}
    }
    line
}

/// Creneau Condition (contrat 1.30) : ses cas, dans l'ordre ; le premier qui correspond gagne.
fn print_cases(cases: &[ClockSlotBranchDto]) {
    if cases.is_empty() {
        say!("            (aucun cas : creneau a rouvrir dans l'onglet HORLOGES)");
    }
    for (index, case) in cases.iter().enumerate() {
        let what = match case.kind {
            None => "rien".to_owned(),
            Some(ClockSlotKind::Item) => format!("element #{}", case.media_item_id.map(|id| id.to_string()).unwrap_or_default()),
            Some(ClockSlotKind::Pick) => case.source.as_ref().map_or_else(|| "source vide".to_owned(), pick_source),
            Some(other) => other.to_string(),
        };
        let (name, when) = if clock_conditions::is_always(case) {
            ("sinon".to_owned(), String::new())
        } else {
            let when = clock_conditions::describe_branch(case).replace('–', "-").replace('é', "e");
            (format!("cas {}", index + 1), format!("{when} : "))
        };
        let label = case
            .label
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .map(|label| format!(" ({label})"))
            .unwrap_or_default();
        say!("            {name:<6} {when}{what}{label}");
    }
}
