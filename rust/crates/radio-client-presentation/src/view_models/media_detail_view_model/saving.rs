//! Enregistrer la fiche : lecture des champs, erreurs de saisie, requete.

use chrono::{NaiveDate, NaiveTime};
use radio_contracts::{DateTime, MediaUpdateRequest, media::week_masks};

use super::{MediaDetailViewModel, parse_day};
use crate::{
    local_time::{machine_zone, zone_to_utc},
    numbers::parse_float,
    services::local_now,
    view_models::time_text,
};

fn optional(text: String) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn parse_int(text: &str, label: &str, min: i32, max: i32, errors: &mut Vec<String>) -> Option<i32> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let value = text.parse().ok().filter(|value| (min..=max).contains(value));
    if value.is_none() {
        errors.push(format!("{label} : entier entre {min} et {max}"));
    }
    value
}

/// « AAAA-MM-JJ » ou « JJ/MM/AAAA », a minuit au poste.
fn parse_date(text: &str, label: &str, errors: &mut Vec<String>) -> Option<DateTime> {
    const FRENCH: &str = "%d/%m/%Y";
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let french = || {
        let day = NaiveDate::parse_from_str(text, FRENCH).ok()?;
        (day.format(FRENCH).to_string() == text).then_some(day)
    };
    let day = parse_day(text).or_else(french);
    if day.is_none() {
        errors.push(format!("{label} : date illisible (choisissez-la au calendrier)"));
    }
    day.map(|day| zone_to_utc(day.and_time(NaiveTime::MIN), machine_zone()))
}

/// Bits des cases ouvertes d'un ancien masque ; toutes : 0, aucune restriction.
fn legacy_mask(bits: impl Iterator<Item = i32>, all: i32) -> i32 {
    let mask = bits.fold(0, |mask, bit| mask | 1 << bit);
    if mask == all { 0 } else { mask }
}

impl MediaDetailViewModel {
    /// Requete de mise a jour a partir des champs, ou les erreurs de saisie.
    pub fn build_request(&self) -> Result<MediaUpdateRequest, Vec<String>> {
        let mut errors = Vec::new();
        let title = self.title.get().trim().to_owned();
        if title.is_empty() {
            errors.push("Le titre est obligatoire".to_owned());
        }
        let year = parse_int(&self.year.get(), "Année", 1900, 2100, &mut errors);
        let bpm = parse_int(&self.bpm.get(), "BPM", 20, 400, &mut errors);
        let energy = parse_int(&self.energy.get(), "Énergie", 0, 10, &mut errors);
        let start_date = parse_date(&self.start_date.get(), "Date de début", &mut errors);
        let end_date = parse_date(&self.end_date.get(), "Date de fin", &mut errors);
        if let (Some(start), Some(end)) = (start_date, end_date)
            && end < start
        {
            errors.push("La date de fin précède la date de début".to_owned());
        }
        let gain = optional(self.gain_override_db.get());
        let gain_override_db = gain
            .as_ref()
            .and_then(|gain| parse_float(&gain.replace(',', ".")))
            .filter(|gain| (-24.0..=12.0).contains(gain));
        if gain.is_some() && gain_override_db.is_none() {
            errors.push("Gain forcé : nombre entre -24 et +12 dB".to_owned());
        }
        let mut mask = vec![b'0'; week_masks::LENGTH as usize];
        let open: Vec<_> = self.all_week_cells().filter(|cell| cell.is_on.get()).collect();
        for cell in &open {
            mask[week_masks::index(cell.day_of_week, cell.hour)] = b'1';
        }
        if open.is_empty() {
            errors.push("Masque de diffusion : au moins une heure".to_owned());
        }
        if !errors.is_empty() {
            return Err(errors);
        }
        let mask = String::from_utf8_lossy(&mask);
        Ok(MediaUpdateRequest {
            title,
            artist: self.artist.get().trim().to_owned(),
            album: optional(self.album.get()),
            album_artist: optional(self.album_artist.get()),
            year,
            genre: optional(self.genre.get()),
            label: optional(self.label.get()),
            publisher: optional(self.publisher.get()),
            author: optional(self.author.get()),
            composer: optional(self.composer.get()),
            isrc: optional(self.isrc.get()),
            language: optional(self.language.get()),
            bpm,
            mood: optional(self.mood.get()),
            energy,
            comment: optional(self.comment.get()),
            kind: self.kind.get().0,
            category_id: self.category_id(),
            is_enabled: self.is_enabled.get(),
            start_date,
            end_date,
            // Anciens masques, pour les lecteurs qui ne connaissent pas le masque 168 h : heures et jours ou au moins une case est ouverte.
            daypart_hours_mask: legacy_mask(open.iter().map(|cell| cell.hour), 0xFF_FFFF),
            daypart_days_mask: legacy_mask(open.iter().map(|cell| cell.day_of_week), 0x7F),
            gain_override_db,
            week_mask: week_masks::normalize(Some(&mask)).map(str::to_owned),
        })
    }

    pub(super) async fn save(&self) {
        let request = match self.build_request() {
            Ok(request) => request,
            Err(errors) => {
                self.set_status(errors.join(" · "), true);
                return;
            }
        };
        // Ce qui part au serveur : un champ change pendant l'enregistrement reste a enregistrer.
        let sent = self.signature();
        let id = self.media_item_id;
        self.run(async {
            let before = self.secondary_category_names();
            let saved = self.ask(move |store| async move { store.update(id, &request).await }).await;
            let dto = saved.map_err(|error| error.to_string())?;
            self.window_title.set(time_text::item_label(&dto.artist, &dto.title));
            self.dto.set(Some(dto.into()));
            // La nature a pu changer : le serveur retire les categories secondaires qu'elle n'admet plus ; la fiche le dit.
            let after = self.secondary_category_names();
            let primary = self.category.get().map(|category| category.name.clone());
            let mut dropped: Vec<String> = Vec::new();
            for name in before {
                if !after.contains(&name) && Some(&name) != primary.as_ref() && !dropped.contains(&name) {
                    dropped.push(name);
                }
            }
            self.refresh_secondary_tags();
            self.saved_signature.set(sent);
            let mut text = format!("Fiche enregistrée à {}.", time_text::time_of_day(local_now()));
            if !dropped.is_empty() {
                let them = if dropped.len() == 1 { "elle" } else { "elles" };
                text.push_str(&format!(" Plus dans : {} (la nature ne va plus avec {them}).", dropped.join(", ")));
            }
            self.set_status(text, false);
            // La fiche enregistree est la version du serveur.
            self.has_external_change.set(false);
            self.saved.raise(&id);
            Ok(())
        })
        .await;
    }
}
