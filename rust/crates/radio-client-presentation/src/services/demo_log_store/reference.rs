//! Referentiel de la programmation : listes, horloges, grille, exceptions, regles, campagnes, sequences.

use radio_client_core::Result;
use radio_contracts::{
    AdCampaignDto, AdCampaignPlayDto, AdCampaignReportDto, AdCampaignSlotDto, ClockDto, ClockSlotDto, ClockSlotKind, DateTime,
    GenerationPreviewDto, GenerationPreviewHourDto, GridAssignmentDto, GridExceptionDto, LogListDto, MusicTemplateDto,
    MusicTemplateSlotDto, clock_conditions, grid_rotation, sequence_deletion, text,
};

use super::{State, conflict, invalid, next, slots_of_hours, unsupported};
use crate::support::{count, days};
use crate::text_order::TextKey;

impl State {
    pub(super) fn save_list(&mut self, list: &LogListDto) -> LogListDto {
        let mut saved = list.clone();
        if saved.id <= 0 {
            saved.id = self.lists.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        }
        self.lists.retain(|l| l.id != saved.id);
        self.lists.push(saved.clone());
        saved
    }

    pub(super) fn save_clock(&mut self, clock: &ClockDto) -> Result<ClockDto> {
        if text::is_blank(Some(&clock.code)) {
            return invalid("Le code de l'horloge est obligatoire");
        }
        let existing = self.clocks.iter().position(|c| c.id == clock.id);
        let existing = existing.or_else(|| self.clocks.iter().position(|c| text::eq_ignore_case(&c.code, &clock.code)));
        let id = match existing {
            Some(at) => self.clocks.remove(at).id,
            None => next(&mut self.next_clock_id),
        };
        let mut slots = clock.slots.clone();
        slots.sort_by_key(|s| s.position);
        for (position, slot) in (0..).zip(&mut slots) {
            if slot.id == 0 {
                slot.id = next(&mut self.next_clock_slot_id);
            }
            slot.position = position;
            // Comme le serveur (contrat 1.30) : les cas d'une Condition sous leur forme enregistree (« Sinon » ajoute s'il manque).
            slot.branches = (slot.kind == ClockSlotKind::Condition).then(|| clock_conditions::normalize(slot.branches.as_deref()));
        }
        let saved = ClockDto {
            id,
            code: text::upper(clock.code.trim()),
            slots,
            ..clock.clone()
        };
        self.clocks.push(saved.clone());
        Ok(saved)
    }

    pub(super) fn delete_clock(&mut self, clock_id: i32) -> Result<bool> {
        if self.grid.values().any(|(clock, _)| *clock == clock_id) {
            return conflict("Cette horloge est encore affectée dans la grille : effacez ses cases d'abord.");
        }
        let before = self.clocks.len();
        self.clocks.retain(|c| c.id != clock_id);
        Ok(self.clocks.len() < before)
    }

    pub(super) fn grid_of(&self, list: i32) -> Vec<GridAssignmentDto> {
        let cells = self.grid.iter().filter(|((l, ..), _)| *l == list);
        cells
            .map(
                |((log_list_id, day_of_week, hour, rotation), (clock_id, music_template_id))| GridAssignmentDto {
                    day_of_week: *day_of_week,
                    hour: *hour,
                    clock_id: *clock_id,
                    rotation: rotation.clone(),
                    log_list_id: *log_list_id,
                    music_template_id: *music_template_id,
                },
            )
            .collect()
    }

    pub(super) fn set_grid(&mut self, cells: &[GridAssignmentDto]) -> Result<()> {
        for c in cells {
            if !grid_rotation::is_valid(Some(&c.rotation)) {
                return invalid(format!("Rotation inconnue : {}", c.rotation));
            }
            if let Some(sequence) = c.music_template_id
                && self.templates.iter().all(|t| t.id != sequence)
            {
                return invalid(format!("Séquence musicale #{sequence} inconnue"));
            }
            let key = (c.log_list_id, c.day_of_week, c.hour, c.rotation.to_lowercase());
            if c.clock_id == 0 {
                self.grid.shift_remove(&key);
            } else {
                self.grid.insert(key, (c.clock_id, c.music_template_id));
            }
        }
        Ok(())
    }

    pub(super) fn copy_day(&mut self, from_day: i32, to_day: i32, list: i32) {
        self.grid.retain(|(l, day, ..), _| *l != list || *day != to_day);
        let cells: Vec<_> = self
            .grid
            .iter()
            .filter(|((l, day, ..), _)| *l == list && *day == from_day)
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        self.grid.extend(
            cells
                .into_iter()
                .map(|((l, _, hour, rotation), cell)| ((l, to_day, hour, rotation), cell)),
        );
    }

    pub(super) fn add_exception(&mut self, exception: &GridExceptionDto) -> GridExceptionDto {
        let same = |x: &GridExceptionDto| x.log_list_id == exception.log_list_id && x.date == exception.date && x.hour == exception.hour;
        self.exceptions.retain(|x| !same(x));
        let saved = GridExceptionDto {
            id: next(&mut self.next_exception_id),
            ..exception.clone()
        };
        self.exceptions.push(saved.clone());
        saved
    }

    /// Horloge de la grille a cette heure locale ; 0 : aucune.
    pub(super) fn resolve_clock(&self, list: i32, hour_utc: DateTime) -> i32 {
        let local = hour_utc.in_zone(self.options.time_zone);
        let mut rotations: Vec<_> = grid_rotation::all().iter().collect();
        rotations.sort_by_key(|r| std::cmp::Reverse(grid_rotation::specificity(r)));
        rotations
            .into_iter()
            .filter(|r| grid_rotation::matches(r, local.date()))
            .find_map(|r| self.grid.get(&(list, local.day_of_week(), local.hour() as i32, r.clone())))
            .map_or(0, |(clock, _)| *clock)
    }

    pub(super) fn preview(&self, station_id: i32, from: DateTime, to: DateTime, list: i32) -> GenerationPreviewDto {
        let row = |hour: DateTime| {
            let clock = self.clocks.iter().find(|c| c.id == self.resolve_clock(list, hour));
            let existing = self.hour_of(list, hour);
            GenerationPreviewHourDto {
                hour_start_utc: hour,
                clock_id: Some(self.resolve_clock(list, hour)).filter(|id| *id != 0),
                clock_name: clock.map(|c| c.name.clone()),
                exists: existing.is_some(),
                state: existing.map_or(-1, |h| h.state),
                is_manually_edited: existing.is_some_and(|h| h.is_manually_edited),
                ..Default::default()
            }
        };
        GenerationPreviewDto {
            station_id,
            log_list_id: list,
            from_utc: from,
            to_utc: to,
            hours: slots_of_hours(from, to).map(row).collect(),
        }
    }

    // ------------------------------------------------------------------ campagnes

    pub(super) fn campaigns(&self, include_ended: bool) -> Vec<AdCampaignDto> {
        let cutoff = (DateTime::utc_now().in_zone(self.options.time_zone) - days(1)).date();
        let mut shown: Vec<_> = self
            .campaigns
            .iter()
            .filter(|c| include_ended || c.end_date >= cutoff)
            .cloned()
            .collect();
        shown.sort_by_cached_key(|c| (!c.is_active, c.end_date, TextKey::new(&c.name)));
        shown
    }

    pub(super) fn save_campaign(&mut self, campaign: &AdCampaignDto) -> Result<AdCampaignDto> {
        if text::is_blank(Some(&campaign.name)) {
            return invalid("Nom de campagne obligatoire.");
        }
        if campaign.end_date < campaign.start_date {
            return invalid("La fin de campagne précède son début.");
        }
        let existing = self
            .campaigns
            .iter()
            .position(|c| c.id == campaign.id)
            .map(|at| self.campaigns.remove(at));
        let (id, title, duration) = match existing {
            Some(c) => (c.id, c.media_title, c.media_duration_ms),
            None => (next(&mut self.next_campaign_id), None, None),
        };
        let mut saved = campaign.clone();
        saved.id = id;
        saved.media_title = saved
            .media_title
            .or(title)
            .or_else(|| Some(format!("élément #{}", campaign.media_item_id)));
        saved.media_duration_ms = saved.media_duration_ms.or(duration).or(Some(30_000));
        self.campaigns.push(saved.clone());
        Ok(saved)
    }

    pub(super) fn campaign_report(&self, campaign_id: i32, from: DateTime, to: DateTime) -> Result<AdCampaignReportDto> {
        let Some(c) = self.campaigns.iter().find(|c| c.id == campaign_id) else {
            return invalid(format!("Campagne #{campaign_id} inconnue"));
        };
        let now = DateTime::utc_now();
        let mut booked = 0;
        let mut plays = Vec::new();
        for hour in slots_of_hours(from, to) {
            let local = hour.in_zone(self.options.time_zone);
            if local.date() < c.start_date || local.date() > c.end_date {
                continue;
            }
            let here = |s: &&AdCampaignSlotDto| s.day_of_week == local.day_of_week() && s.hour == local.hour() as i32;
            let n: i32 = c.slots.iter().filter(here).map(|s| s.count).sum();
            booked += n;
            if hour < now {
                plays.extend((0..n).map(|i| AdCampaignPlayDto {
                    started_at_utc: hour.add_ms(i64::from(15 + i) * 60_000),
                    played_ms: c.media_duration_ms.unwrap_or(30_000),
                    source: "server".to_owned(),
                    note: None,
                }));
            }
        }
        Ok(AdCampaignReportDto {
            campaign_id: c.id,
            name: c.name.clone(),
            media_item_id: c.media_item_id,
            media_title: c.media_title.clone().unwrap_or_default(),
            from_utc: from,
            to_utc: to,
            booked,
            played: count(plays.len()),
            plays,
        })
    }

    // ------------------------------------------------------------------ sequences musicales

    /// Comme un serveur 1.28, chaque sequence dit ce qui la retient ; un serveur plus ancien, rien.
    pub(super) fn templates(&self) -> Vec<MusicTemplateDto> {
        let mut all: Vec<_> = self.templates.iter().map(|t| self.with_delete_blockers(t)).collect();
        all.sort_by_cached_key(|t| TextKey::new(&t.code));
        all
    }

    fn with_delete_blockers(&self, t: &MusicTemplateDto) -> MusicTemplateDto {
        MusicTemplateDto {
            delete_blockers: self.options.deletes_sequences.then(|| self.delete_blockers(t)),
            ..t.clone()
        }
    }

    /// La regle du serveur, avec ses phrases : horloges qui citent la sequence, cases de grille et exceptions de date, toutes listes et rotations confondues.
    fn delete_blockers(&self, t: &MusicTemplateDto) -> Vec<String> {
        let cites = |s: &ClockSlotDto| s.music_template_id == Some(t.id);
        let mut codes: Vec<_> = self
            .clocks
            .iter()
            .filter(|c| c.slots.iter().any(cites))
            .map(|c| c.code.as_str())
            .collect();
        codes.sort_by(|a, b| text::cmp_ordinal(&text::upper(a), &text::upper(b)));
        let cells = self.grid.values().filter(|(_, sequence)| *sequence == Some(t.id)).count();
        let dates = self.exceptions.iter().filter(|x| x.music_template_id == Some(t.id)).count();
        sequence_deletion::blockers(&t.code, &codes, count(cells), count(dates))
    }

    /// Le serveur reverifie au moment de supprimer : une sequence posee sur la grille depuis la liste lue est refusee avec la premiere raison, comme un 409.
    pub(super) fn delete_template(&mut self, template_id: i32) -> Result<MusicTemplateDto> {
        if !self.options.deletes_sequences {
            return unsupported(sequence_deletion::TOO_OLD);
        }
        self.calls.template_deletes += 1;
        let Some(at) = self.templates.iter().position(|t| t.id == template_id) else {
            return invalid(format!("Séquence n° {template_id} inconnue."));
        };
        if let Some(reason) = self.delete_blockers(&self.templates[at]).into_iter().next() {
            return conflict(reason);
        }
        Ok(MusicTemplateDto {
            delete_blockers: Some(Vec::new()),
            ..self.templates.remove(at)
        })
    }

    pub(super) fn save_template(&mut self, template: &MusicTemplateDto) -> Result<MusicTemplateDto> {
        if text::is_blank(Some(&template.code)) {
            return invalid("Le code de la séquence est obligatoire");
        }
        if template.slots.is_empty() {
            return invalid("Une séquence musicale doit avoir au moins un créneau.");
        }
        let existing = self.templates.iter().position(|t| t.id == template.id);
        // Comme le serveur : le numero d'une sequence supprimee est refuse, jamais recree sous un autre numero.
        if template.id > 0 && existing.is_none() {
            return conflict(format!(
                "La séquence {} (n° {}) n'existe plus dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer).",
                template.code, template.id
            ));
        }
        let existing = existing.or_else(|| self.templates.iter().position(|t| text::eq_ignore_case(&t.code, &template.code)));
        let id = match existing {
            Some(at) => self.templates.remove(at).id,
            None => next(&mut self.next_template_id),
        };
        let mut slots: Vec<MusicTemplateSlotDto> = template.slots.clone();
        slots.sort_by_key(|s| (s.block, s.position));
        for (position, slot) in (0..).zip(&mut slots) {
            if slot.id == 0 {
                slot.id = next(&mut self.next_slot_id);
            }
            slot.position = position;
        }
        let saved = MusicTemplateDto {
            id,
            code: text::upper(template.code.trim()),
            slots,
            // Jamais garde : calcule a chaque lecture, comme le serveur.
            delete_blockers: None,
            ..template.clone()
        };
        self.templates.push(saved.clone());
        Ok(self.with_delete_blockers(&saved))
    }
}
