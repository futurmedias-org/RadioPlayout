//! Ce que la fiche ecrit sans qu'on le modifie : ligne d'en-tete, fichier, sonie, marqueurs, passages.

use std::rc::Rc;

use radio_contracts::{CuePointsDto, DateTime, MediaDetailDto, MediaHistoryEntryDto, text};
use radio_ui::bindable;

use super::MediaDetailViewModel;
use crate::{
    local_time::to_local,
    numbers::{decibels, french_fixed, french_integer},
    services::wording,
    view_models::time_text,
};

/// Un marqueur, en lecture : nom du glossaire et valeur ecrite (« Intro · 0:17 »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaMarkerLine {
    pub label: &'static str,
    pub value: String,
    pub hint: &'static str,
}

bindable!(record MediaMarkerLine { label, value, hint });

/// Un passage a l'antenne. L'heure n'est jamais coupee de sa date.
#[derive(Debug)]
pub struct HistoryRowViewModel {
    pub when_text: String,
    pub played_text: String,
    pub source: String,
    pub note: String,
}

bindable!(HistoryRowViewModel {
    when_text,
    played_text,
    source,
    note
});

impl HistoryRowViewModel {
    pub fn new(entry: &MediaHistoryEntryDto) -> Rc<Self> {
        let holder = entry.holder_name.as_str();
        let source = if entry.source == "server" {
            "serveur".to_owned()
        } else if holder.trim().is_empty() {
            "studio".to_owned()
        } else if text::upper(holder).starts_with("STUDIO") {
            holder.to_owned()
        } else {
            format!("studio {holder}")
        };
        Rc::new(Self {
            when_text: day_and_time(entry.started_at_utc),
            played_text: time_text::duration_ms(entry.played_ms.into()),
            source,
            note: entry.note.clone().unwrap_or_default(),
        })
    }
}

fn day_and_time(utc: DateTime) -> String {
    time_text::day_and_time(to_local(utc))
}

/// « −11,8 ».
fn signed_number(value: f64) -> String {
    format!(
        "{}{}",
        if value < 0.0 { time_text::MINUS } else { "" },
        french_fixed(value.abs(), 1)
    )
}

fn or_unknown(value: Option<String>) -> String {
    value.unwrap_or_else(|| "?".to_owned())
}

fn marker_lines(cues: &CuePointsDto, duration_ms: i32) -> Vec<MediaMarkerLine> {
    let at = |value: Option<i32>| value.map_or_else(|| "non posé".to_owned(), |ms| time_text::duration_ms(ms.into()));
    let line = |label, value, hint| MediaMarkerLine { label, value, hint };
    let fade = match cues.fade_out_ms {
        Some(fade) if fade > 0 => time_text::seconds_ms(fade.into(), 1),
        _ => "aucun".to_owned(),
    };
    vec![
        line("Début", at(Some(cues.cue_in_ms)), "premier instant audible"),
        line("Intro", at(cues.intro_end_ms), "fin d'intro : on peut parler jusque-là"),
        line("Outro", at(cues.outro_start_ms), "début de la partie finale"),
        line("Enchaînement", at(cues.segue_ms), "le suivant démarre ici"),
        line("Fin", at(Some(cues.cue_out_ms.unwrap_or(duration_ms))), "dernier instant utile"),
        line("Fondu de sortie", fade, "démarre à l'enchaînement"),
    ]
}

impl MediaDetailViewModel {
    /// Vide tant que la fiche n'est pas lue.
    fn describe<T: Default>(&self, text: impl FnOnce(&MediaDetailDto) -> T) -> T {
        self.dto.with(|dto| dto.as_deref().map(text).unwrap_or_default())
    }

    /// Ligne de l'en-tete : « Musique · Nouveautés · 3:05 · 31 passages, dernier dim. 27/09 13:24 ».
    pub fn summary_text(&self) -> String {
        self.describe(|dto| {
            let mut parts = vec![wording::kind_name(self.kind.get().0).to_owned()];
            if let Some(category) = self.category.get() {
                let others = self.secondary_category_names();
                parts.push(if others.is_empty() {
                    category.name.clone()
                } else {
                    format!("{} (+ {})", category.name, others.join(", "))
                });
            }
            let played = i64::from(dto.cues.cue_out_ms.unwrap_or(dto.duration_ms)) - i64::from(dto.cues.cue_in_ms);
            parts.push(time_text::duration_ms(played.max(0)));
            parts.push(self.play_stats_text());
            parts.join(" · ")
        })
    }

    pub fn file_path(&self) -> String {
        self.describe(|dto| dto.file_path.clone())
    }

    pub fn file_info_text(&self) -> String {
        self.describe(|dto| {
            format!(
                "{} · {} Hz · {} canaux · {} kb/s · {} Mo",
                or_unknown(dto.codec.clone()),
                or_unknown(dto.sample_rate.map(|rate| french_integer(rate.into()))),
                or_unknown(dto.channels.map(|channels| channels.to_string())),
                or_unknown(dto.bitrate_kbps.map(|rate| rate.to_string())),
                french_fixed(dto.file_size as f64 / (1024.0 * 1024.0), 1)
            )
        })
    }

    pub fn duration_text(&self) -> String {
        self.describe(|dto| time_text::duration_ms(dto.duration_ms.into()))
    }

    /// « −11,8 LUFS · plage 6,7 LU · crête vraie −0,8 dBTP · ReplayGain −1,5 dB ».
    pub fn loudness_text(&self) -> String {
        self.describe(|dto| match dto.loudness_lufs {
            None => "non analysée".to_owned(),
            Some(loudness) => format!(
                "{} LUFS · plage {} LU · crête vraie {} dBTP · ReplayGain {}",
                signed_number(loudness),
                or_unknown(dto.loudness_range_lu.map(signed_number)),
                or_unknown(dto.true_peak_dbtp.map(signed_number)),
                or_unknown(dto.replay_gain_db.map(decibels))
            ),
        })
    }

    pub fn analyzed_text(&self) -> String {
        match self.describe(|dto| dto.analyzed_at) {
            Some(at) => format!("analysée le {}", day_and_time(at)),
            None => "jamais analysée".to_owned(),
        }
    }

    pub fn is_missing(&self) -> bool {
        self.describe(|dto| dto.is_missing)
    }

    pub fn missing_text(&self) -> &'static str {
        if self.is_missing() { "FICHIER MANQUANT" } else { "" }
    }

    pub fn folders_text(&self) -> String {
        let folders = self.describe(|dto| dto.folders.clone());
        if folders.is_empty() {
            "aucun dossier".to_owned()
        } else {
            folders.join(" · ")
        }
    }

    /// Les marqueurs effectifs (section Antenne) : vocabulaire du glossaire, unites ecrites.
    pub fn marker_lines(&self) -> Vec<Rc<MediaMarkerLine>> {
        self.describe(|dto| marker_lines(&dto.cues, dto.duration_ms).into_iter().map(Rc::new).collect())
    }

    /// Les memes en une ligne : « début 0:00 · intro 0:17 · outro 2:50 · enchaînement 3:01 · fin 3:05 · fondu de sortie 3 s ».
    pub fn cues_text(&self) -> String {
        let lines = self.marker_lines();
        let lines = lines.iter().map(|line| format!("{} {}", line.label.to_lowercase(), line.value));
        lines.collect::<Vec<_>>().join(" · ")
    }

    pub fn added_text(&self) -> String {
        self.describe(|dto| {
            format!(
                "ajouté le {} · modifié le {}",
                to_local(dto.added_at).format("%d/%m/%Y"),
                day_and_time(dto.updated_at)
            )
        })
    }

    pub fn play_stats_text(&self) -> String {
        self.describe(|dto| {
            if dto.play_count == 0 {
                return "jamais diffusé".to_owned();
            }
            let last = dto.last_played_at.map(|at| {
                let at = to_local(at);
                format!(", dernier {} {}", time_text::short_day(at.date()), at.format("%d/%m %H:%M"))
            });
            format!(
                "{} passage{}{}",
                french_integer(dto.play_count.into()),
                if dto.play_count > 1 { "s" } else { "" },
                last.unwrap_or_default()
            )
        })
    }

    // ------------------------------------------------------------------ categories du titre

    /// Categories secondaires, dans l'ordre de leur ajout ; vide face a un serveur plus ancien. L'enregistrement de la fiche n'y touche jamais.
    pub fn secondary_category_names(&self) -> Vec<String> {
        self.secondary_ids().into_iter().map(|id| self.category_name(id)).collect()
    }

    pub fn has_secondary_categories(&self) -> bool {
        !self.secondary_ids().is_empty()
    }

    /// « Aussi dans : Danse, Classiques 80 ».
    pub fn secondary_categories_text(&self) -> String {
        if self.has_secondary_categories() {
            format!("Aussi dans : {}", self.secondary_category_names().join(", "))
        } else {
            String::new()
        }
    }

    /// Toutes les categories du titre : « Courant (principale), Danse, Classiques 80 ».
    pub fn categories_text(&self) -> String {
        let others = self.secondary_category_names();
        let primary = self.category.get().map(|category| {
            if others.is_empty() {
                category.name.clone()
            } else {
                format!("{} (principale)", category.name)
            }
        });
        let all = primary.into_iter().chain(others).filter(|name| !name.is_empty());
        all.collect::<Vec<_>>().join(", ")
    }
}
