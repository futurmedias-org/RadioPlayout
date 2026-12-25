//! `vt` : voix a preparer (complement ADR-0014), le meme service que `GET S/log/voicetracks` et la page « Voice tracks ».

use radio_contracts::{DateTime, VoiceTrackContextDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind, VoiceTrackScheduleState};
use radio_server_core::voice_tracking::VoiceTrackScheduleService;

use super::Program;
use super::format::{add_days, date, zoned};
use crate::error::Result;

impl Program<'_> {
    /// Emplacements a enregistrer ou enregistres, voix libres et posees, heure par heure, avec ce qui les entoure.
    pub(super) async fn print_voices(&self) -> Result<()> {
        let options = self.cli.options;
        let first = match options.get("date") {
            Some(day) => date(day)?,
            None => DateTime::utc_now().in_zone(self.zone).date(),
        };
        let last = add_days(first, options.int("days", 1).max(1) - 1)?;
        let plan = VoiceTrackScheduleService::new(self.cli.db()?.clone())
            .get(self.station.id, first, last, None)
            .await?;
        let (code, from, to) = (&self.station.code, plan.from, plan.to);
        let (count, length, recorded) = (plan.to_record, seconds(plan.to_record_ms), plan.recorded);
        say!("Voix de {code} du {from} au {to} (heure de la station) : {count} a enregistrer ({length}), {recorded} enregistree(s)");
        for d in &plan.days {
            let generated = if d.generated_hours == 0 {
                "non generee".to_owned()
            } else {
                format!("{} heure(s) generee(s)", d.generated_hours)
            };
            let day = d.date.format("%a %d/%m");
            say!(
                "=== {day} | {generated} | {} a enregistrer | {} enregistree(s)",
                d.to_record,
                d.recorded
            );
            for h in &d.hours {
                let reason = h.read_only_reason.as_deref().unwrap_or_default();
                let read_only = if h.editable {
                    String::new()
                } else {
                    format!(" | non modifiable : {reason}")
                };
                let length = seconds(h.to_record_ms);
                say!(
                    "  {:02}h | {} a enregistrer ({length}) | {} enregistree(s){read_only}",
                    h.hour,
                    h.to_record,
                    h.recorded
                );
                h.items.iter().for_each(|item| self.print_voice(item));
            }
        }
        Ok(())
    }

    fn print_voice(&self, v: &VoiceTrackScheduleItemDto) {
        let kind = match v.kind {
            VoiceTrackScheduleKind::Slot => "emplacement",
            VoiceTrackScheduleKind::Free => "voix libre",
            _ => "voix posee",
        };
        let state = match (v.state, v.recorded_by.as_deref().filter(|by| !by.is_empty())) {
            (VoiceTrackScheduleState::ToRecord, _) => "A ENREGISTRER".to_owned(),
            (_, Some(by)) => format!("enregistree par {by}"),
            _ => "enregistree".to_owned(),
        };
        let at = zoned(v.scheduled_at_utc, self.zone, "%H:%M:%S");
        let name = v.label.as_deref().or(v.title.as_deref()).unwrap_or_default();
        let host = v.host.as_ref().map(|host| format!(" | pendant {}", host.title)).unwrap_or_default();
        let (before, after) = (around(v.previous.as_ref()), around(v.next.as_ref()));
        let length = seconds(v.duration_ms);
        say!(
            "    {:>6} {at} {kind:<11} {state:<24} {length:>5} {name}{host} | apres {before} | avant {after}",
            v.log_entry_id
        );
    }
}

fn seconds(ms: i32) -> String {
    format!("{} s", (f64::from(ms) / 1000.0).round_ties_even())
}

fn around(item: Option<&VoiceTrackContextDto>) -> String {
    match item {
        None => "-".to_owned(),
        Some(item) if item.artist.trim().is_empty() => item.title.clone(),
        Some(item) => format!("{} - {}", item.artist, item.title),
    }
}
