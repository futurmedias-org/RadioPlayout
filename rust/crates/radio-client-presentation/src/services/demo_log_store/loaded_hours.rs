//! Heure deja chargee : regenerer la suite (contrat 1.26), recharger (1.35), heure libre (1.29 et 1.31).

use std::collections::{HashMap, HashSet};

use radio_client_core::Result;
use radio_contracts::{
    ConflictSeverity, DateTime, ItemKind, LoadedHourLineDto, LoadedHourRegenerationDto, LoadedHourReloadDto, LogEntryDto, LogHourDto,
    ScheduleConflictDto, ScheduleConflictKind, free_hour_on_air_rules, free_hour_rules, loaded_hour_regeneration as regeneration,
    loaded_hour_reload as reload,
};

use super::hours::{edited_by, music};
use super::seed::POOL;
use super::{State, conflict, invalid, unsupported};
use crate::dotnet_random::DotnetRandom;
use crate::support::{count, hours, owned};

fn line(e: &LogEntryDto, reason: Option<&str>) -> LoadedHourLineDto {
    LoadedHourLineDto {
        playlist_entry_id: Some(e.id),
        kind: e.kind,
        title: e.title.clone(),
        artist: e.artist.clone(),
        start_utc: Some(e.scheduled_at_utc),
        air_length_ms: e.air_length_ms,
        reason: reason.map(str::to_owned),
    }
}

/// Lignes a venir gardees, avec leur raison : celles qui partent dans moins de 20 s, les voix et leurs voisines.
fn kept_lines(lines: &[LogEntryDto], now: DateTime) -> HashMap<i64, &'static str> {
    let mut reasons = HashMap::new();
    let coming = |e: &LogEntryDto| e.scheduled_at_utc > now;
    for (i, e) in lines.iter().enumerate().filter(|(_, e)| coming(e)) {
        let voice = e.kind == ItemKind::Voicetrack && e.media_item_id.is_some();
        if e.scheduled_at_utc < now + regeneration::IMMINENT_GUARD {
            reasons.insert(e.id, regeneration::KEPT_IMMINENT);
        } else if voice || e.overlay.is_some() {
            reasons.insert(e.id, regeneration::KEPT_VOICE);
        }
        if voice {
            let neighbours = [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|j| lines.get(j));
            for neighbour in neighbours.filter(|e| coming(e)) {
                reasons.entry(neighbour.id).or_insert(regeneration::KEPT_NEXT_TO_VOICE);
            }
        }
    }
    reasons
}

impl State {
    fn local(&self, utc: DateTime, format: &str) -> String {
        utc.in_zone(self.options.time_zone).naive().format(format).to_string()
    }

    /// « 14 h ».
    pub(super) fn hour_label(&self, hour_start: DateTime) -> String {
        self.local(hour_start, "%H h")
    }

    /// « Régénérer la suite » : memes refus, memes phrases et meme aller-retour du jeton d'apercu que le serveur. Sans playlist, l'heure suit son log. La suite va de la
    /// premiere ligne a venir remplacable a la premiere ligne gardee (elle et ce qui la suit ne bougent pas) ; ses titres musicaux sont tires a nouveau, l'habillage et les
    /// ecrans restent.
    pub(super) fn regenerate_loaded(
        &mut self,
        hour_start: DateTime,
        confirmed: bool,
        token: Option<&str>,
    ) -> Result<LoadedHourRegenerationDto> {
        if !self.options.regenerates_loaded {
            return unsupported(regeneration::TOO_OLD);
        }
        self.calls.loaded_regenerations += 1;
        self.calls.last_preview_token = token.map(str::to_owned);
        let now = DateTime::utc_now();
        let refused = |why: &str| Ok(LoadedHourRegenerationDto::refused(hour_start, why));
        let Some(hour) = self.hours.get(&hour_start.ticks()).cloned() else {
            return refused("heure pas encore générée : générez la programmation d'abord");
        };
        if hour.state != 1 {
            return refused("heure pas chargée dans la playlist d'antenne : « Régénérer l'heure » la tire à nouveau en entier");
        }
        if hour_start + hours(1) <= now {
            return refused("heure passée : plus rien à venir");
        }
        let mut lines = hour.entries.clone();
        lines.sort_by_key(|e| e.position);
        let mut reasons = kept_lines(&lines, now);
        let future: Vec<&LogEntryDto> = lines.iter().filter(|e| e.scheduled_at_utc > now).collect();
        let first = future.iter().position(|e| !reasons.contains_key(&e.id)).unwrap_or(future.len());
        let length = future[first..].iter().take_while(|e| !reasons.contains_key(&e.id)).count();
        let (region, rest) = future[first..].split_at(length);
        let (stop, after) = rest.split_first().map_or((None, rest), |(stop, after)| (Some(*stop), after));
        for e in after {
            reasons.entry(e.id).or_insert(regeneration::KEPT_AFTER_STOP);
        }

        let done = count(lines.len() - future.len());
        let kept: Vec<_> = lines
            .iter()
            .filter_map(|e| reasons.get(&e.id).map(|reason| line(e, Some(reason))))
            .collect();
        let replaced: Vec<&LogEntryDto> = region
            .iter()
            .copied()
            .filter(|e| e.kind == ItemKind::Music && e.screen_list_id.is_none())
            .collect();
        let clock = hour.clock_name.clone().unwrap_or_else(|| "Standard".to_owned());
        let untouched = count(after.len());
        let mut answer = LoadedHourRegenerationDto {
            hour_start_utc: hour_start,
            clock_name: Some(clock.clone()),
            sequence_name: hour.music_template_name.clone(),
            done,
            kept,
            ..Default::default()
        };
        let Some(start) = region.first().filter(|_| !replaced.is_empty()) else {
            answer.refusal = owned("rien à régénérer : tout ce qui reste à venir de cette heure est gardé tel quel");
            return Ok(answer);
        };
        let from = start.scheduled_at_utc;
        let until = stop.map(|e| e.scheduled_at_utc);
        let ids: Vec<String> = region.iter().map(|e| e.id.to_string()).collect();
        let expected = format!(
            "demo-{}-{}-{}",
            hour.version,
            ids.join(","),
            stop.map_or(String::new(), |e| e.id.to_string())
        );
        let from_local = self.local(from, "%H:%M:%S");
        let until_local = until.map(|at| self.local(at, "%H:%M:%S"));
        if confirmed && token.is_some_and(|t| t != expected) {
            answer.refusal = owned(regeneration::PREVIEW_CHANGED);
            return Ok(answer);
        }
        answer.from_utc = Some(from);
        answer.until_utc = until;
        answer.untouched = untouched;
        answer.replaced = replaced.iter().map(|e| line(e, None)).collect();
        if !confirmed {
            let stop = stop.and_then(|stop| answer.kept.iter().find(|k| k.playlist_entry_id == Some(stop.id)));
            answer.confirm_question = Some(regeneration::question(&self.local(hour_start, "%H:%M")));
            answer.confirm_detail = Some(regeneration::detail(
                &from_local,
                count(replaced.len()),
                Some(&clock),
                done,
                &answer.kept,
                until_local.as_deref(),
                stop,
                untouched,
            ));
            answer.preview_token = Some(expected);
            return Ok(answer);
        }

        let mut rng = DotnetRandom::new(self.seed.wrapping_mul(397).wrapping_add((now.ticks() % 100_000) as i32));
        let used: HashSet<&str> = lines.iter().map(|e| e.title.as_str()).collect();
        let mut fresh: Vec<_> = POOL.iter().filter(|p| !used.contains(p.title)).map(|p| (rng.next(), *p)).collect();
        fresh.sort_by_key(|(key, _)| *key);
        let replaced: HashSet<i64> = replaced.iter().map(|e| e.id).collect();
        let mut added = HashSet::new();
        let mut entries = Vec::with_capacity(lines.len());
        for e in &lines {
            if !replaced.contains(&e.id) {
                entries.push(e.clone());
                continue;
            }
            let title = match fresh.len() {
                0 => POOL[rng.index(POOL.len())],
                n => fresh[added.len() % n].1,
            };
            let id = self.new_id();
            added.insert(id);
            entries.push(LogEntryDto {
                timing: e.timing,
                fixed_time_utc: e.fixed_time_utc,
                ..music(id, hour_start, title, e.position, e.source_label.as_deref(), owned("régénéré"))
            });
        }
        let span = match &until_local {
            None => format!("à partir de {from_local}"),
            Some(until) => format!("de {from_local} à {until}"),
        };
        // Comme le serveur : la playlist suit le log regenere, l'heure n'est pas « LOG MODIFIÉ » pour autant.
        let synced = hour.loaded_version.is_none_or(|played| played == hour.version);
        let user = self.options.current_user.clone();
        let mut next = LogHourDto {
            entries,
            version: hour.version + 1,
            edited_by: Some(user.clone()),
            edited_at_utc: Some(now),
            ..hour
        };
        if synced {
            next.loaded_version = Some(next.version);
        }
        next.conflicts.push(ScheduleConflictDto {
            kind: ScheduleConflictKind::ManualEdit,
            severity: ConflictSeverity::Info,
            hour_start_utc: hour_start,
            message: format!(
                "Suite de l'heure régénérée le {} à {} par {user} · v{} : {} élément(s) remplacé(s) {span}",
                self.local(now, "%d/%m"),
                self.local(now, "%H:%M"),
                next.version,
                replaced.len()
            ),
            ..Default::default()
        });
        let stored = self.store_timed(next);
        answer.applied = true;
        answer.added = stored
            .entries
            .iter()
            .filter(|e| added.contains(&e.id))
            .map(|e| line(e, None))
            .collect();
        let kept = match answer.kept.len() {
            0 => String::new(),
            n => format!(", {n} gardé(s)"),
        };
        answer.message = Some(format!(
            "suite de l'heure {}h régénérée {span} : {} élément(s) tiré(s), {} remplacé(s){kept}",
            self.local(hour_start, "%H"),
            answer.added.len(),
            replaced.len()
        ));
        Ok(answer)
    }

    /// « Recharger l'heure » : sans playlist, elle suit le log des la confirmation ; l'heure n'est plus « LOG MODIFIÉ ».
    pub(super) fn reload_loaded(&mut self, hour_start: DateTime, confirmed: bool, token: Option<&str>) -> Result<LoadedHourReloadDto> {
        if !self.options.edits_loaded {
            return unsupported(reload::TOO_OLD);
        }
        self.calls.reloads += 1;
        self.calls.last_reload_token = token.map(str::to_owned);
        let refused = |why: &str| Ok(LoadedHourReloadDto::refused(hour_start, why));
        let Some(hour) = self.hours.get(&hour_start.ticks()) else {
            return refused("heure pas encore générée : générez la programmation d'abord");
        };
        if hour.state != 1 {
            return refused("heure pas chargée dans la playlist d'antenne");
        }
        if !reload::changed_since_load(hour) {
            return refused("rien à recharger : la playlist d'antenne suit déjà le LOG de cette heure");
        }
        let expected = format!("demo-reload-{}", hour.version);
        if !confirmed {
            return Ok(LoadedHourReloadDto {
                hour_start_utc: hour_start,
                confirm_question: Some(reload::question(&self.local(hour_start, "%H:%M"))),
                confirm_detail: Some(reload::detail(None, 0, &[], &[], &[], &[], &[], &[])),
                preview_token: Some(expected),
                ..Default::default()
            });
        }
        if token.is_some_and(|t| t != expected) {
            return refused(reload::PREVIEW_CHANGED);
        }
        let hour = LogHourDto {
            loaded_version: Some(hour.version),
            ..hour.clone()
        };
        self.store(hour);
        Ok(LoadedHourReloadDto {
            hour_start_utc: hour_start,
            applied: true,
            message: Some(format!("heure {}h rechargée", self.local(hour_start, "%H"))),
            ..Default::default()
        })
    }

    /// Memes refus et meme effet que le serveur : heures fixes internes retirees, duree ecrite comme une information.
    pub(super) fn set_hour_free(&mut self, hour_start: DateTime, is_free: bool) -> Result<LogHourDto> {
        if !self.options.free_hours {
            return unsupported(free_hour_rules::TOO_OLD);
        }
        self.calls.free_hours += 1;
        let verb = if is_free { "marquée" } else { "démarquée" };
        let label = self.hour_label(hour_start);
        // Heure chargee (contrat 1.31) : marquee tant qu'elle n'a pas commence ; la demonstration juge sur l'horloge (le serveur, sur la playlist).
        let loaded = self.ensured(hour_start).filter(|h| h.state == 1 && self.options.loaded_free_hours);
        let hour = match loaded {
            Some(hour) if free_hour_on_air_rules::before_its_start(hour_start, DateTime::utc_now()) => hour,
            Some(_) => {
                return conflict(format!(
                    "L'heure de {label} a déjà commencé à l'antenne : elle ne peut plus être {verb} heure libre."
                ));
            }
            None => self.planned_hour(hour_start, Some(verb))?,
        };
        if hour.is_free == is_free {
            return Ok(hour);
        }
        let next_loaded = self.hours.get(&(hour_start + hours(1)).ticks()).is_some_and(|next| next.state == 1);
        if (is_free || hour.state == 1) && next_loaded {
            let way = if is_free {
                "Retirez d'abord l'heure suivante de la playlist (elle reviendra à son heure), puis marquez celle-ci."
            } else {
                "Retirez d'abord l'heure suivante de la playlist, puis réessayez."
            };
            return conflict(format!(
                "L'heure qui suit celle de {label} est déjà chargée dans la playlist d'antenne : {label} ne peut plus être {verb} heure libre. {way}"
            ));
        }
        let hour = edited_by(LogHourDto { is_free, ..hour }, &self.options.current_user);
        Ok(self.store_timed(hour))
    }

    /// Heure principale planifiee, ou le refus du serveur (pas generee, chargee, passee).
    pub(super) fn planned_hour(&mut self, hour_start: DateTime, free_verb: Option<&str>) -> Result<LogHourDto> {
        let Some(hour) = self.ensured(hour_start) else {
            return invalid("Cette heure n'est pas encore générée : générez la programmation d'abord.");
        };
        let label = self.hour_label(hour_start);
        let what = free_verb.map_or(String::new(), |verb| format!(" : elle ne peut plus être {verb} heure libre"));
        if hour.state == 1 {
            return conflict(match free_verb {
                None => format!(
                    "L'heure de {label} est déjà chargée dans la playlist d'antenne : l'écran ne se retire plus d'ici. S'il y est déjà, retirez ses lignes de la playlist d'antenne."
                ),
                Some(_) => format!("L'heure de {label} est déjà chargée dans la playlist d'antenne{what}."),
            });
        }
        if hour_start + hours(1) <= DateTime::utc_now() {
            return conflict(format!("L'heure de {label} est passée{what}."));
        }
        Ok(hour)
    }
}
