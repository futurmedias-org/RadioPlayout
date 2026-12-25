//! Rangees de la liste des voix : journee, heure, voix.

use std::rc::Rc;

use radio_contracts::{
    DateTime, TimeZone, VoiceTrackScheduleDayDto, VoiceTrackScheduleHourDto, VoiceTrackScheduleItemDto, VoiceTrackScheduleKind,
    VoiceTrackScheduleState, text,
};
use radio_ui::{
    bindable,
    model::{Data, FromValue, Observable, ToValue},
    value::Value,
};

use super::{counts_text, day_and_month};
use crate::{local_time::in_zone, view_models::time_text};

fn duration(milliseconds: i32) -> String {
    time_text::duration_ms(milliseconds.into())
}

/// En-tete d'une journee, quand la periode en compte plusieurs : ses totaux, ou pourquoi elle n'a rien.
#[derive(Debug)]
pub struct VoiceTrackDayRow {
    pub title: String,
    pub summary: String,
}

bindable!(VoiceTrackDayRow { title, summary });

impl VoiceTrackDayRow {
    pub fn new(day: &VoiceTrackScheduleDayDto) -> Rc<Self> {
        let name = day_and_month(day.date);
        let mut letters = name.chars();
        let title = letters.next().map(text::upper_char).into_iter().chain(letters).collect();
        Rc::new(Self {
            title,
            summary: if day.generated_hours == 0 {
                "pas encore de programmation : la génération automatique la prépare chaque nuit".to_owned()
            } else if day.to_record + day.recorded == 0 {
                "aucune voix prévue ce jour".to_owned()
            } else {
                counts_text(day.to_record, day.recorded)
            },
        })
    }
}

/// En-tete d'une heure qui porte des voix ; « LECTURE SEULE » quand elle ne se prepare plus.
#[derive(Debug)]
pub struct VoiceTrackHourRow {
    pub label: String,
    pub clock_name: String,
    pub count_text: String,
    pub is_read_only: bool,
    /// « LECTURE SEULE : HEURE CHARGÉE ».
    pub read_only_text: String,
    pub read_only_detail: String,
}

bindable!(VoiceTrackHourRow { label, clock_name, fn has_clock_name, count_text, is_read_only, read_only_text, read_only_detail });

impl VoiceTrackHourRow {
    pub fn new(hour: &VoiceTrackScheduleHourDto, clock_name: Option<&str>) -> Rc<Self> {
        let reason = hour.read_only_reason.as_deref();
        let (read_only_text, read_only_detail) = if hour.editable {
            Default::default()
        } else {
            (
                format!("LECTURE SEULE : {}", text::upper(Self::reason_short(reason))),
                format!(
                    "Lecture seule : {}. Une voix ne s'y prépare plus ; une heure chargée se modifie dans la playlist d'antenne.",
                    reason.unwrap_or("heure verrouillée")
                ),
            )
        };
        let voices = match hour.items.len() {
            1 => "1 voix".to_owned(),
            n => format!("{n} voix"),
        };
        Rc::new(Self {
            label: format!("{:02}:00", hour.hour),
            clock_name: clock_name.unwrap_or_default().to_owned(),
            count_text: if hour.to_record > 0 {
                format!("{voices} · {} à enregistrer", hour.to_record)
            } else {
                format!("{voices} · tout est enregistré")
            },
            is_read_only: !hour.editable,
            read_only_text,
            read_only_detail,
        })
    }

    pub fn has_clock_name(&self) -> bool {
        !self.clock_name.is_empty()
    }

    /// « heure chargée dans la playlist d'antenne » devient « heure chargée ».
    pub fn reason_short(reason: Option<&str>) -> &str {
        let Some(reason) = reason.filter(|reason| !reason.is_empty()) else {
            return "heure verrouillée";
        };
        let upper = text::upper(reason);
        if upper.contains("CHARGÉE") {
            "heure chargée"
        } else if upper.contains("COMMENCÉE") {
            "heure commencée"
        } else if upper.contains("PASSÉE") {
            "heure passée"
        } else {
            reason
        }
    }
}

/// Une voix : heure prevue, libelle, etat, qui et quand, duree, et ce qui l'entoure.
#[derive(Debug)]
pub struct VoiceTrackItemRow {
    pub dto: VoiceTrackScheduleItemDto,
    /// Heure de log de la voix (« 15:00 »).
    pub hour_label: String,
    /// Depart prevu « 15:19:49 ».
    pub time_text: String,
    pub label: String,
    /// « VOIX LIBRE », « VOIX POSÉE » ; vide pour un emplacement prevu par l'horloge.
    pub kind_text: &'static str,
    pub state_text: &'static str,
    /// « par julie · dim. 01/11 à 17:12 » ; vide a enregistrer.
    pub recorded_text: String,
    /// « 0:20 prévues » a enregistrer ; « 0:18 sur 0:20 » enregistree.
    pub duration_text: String,
    pub previous_title: String,
    pub next_title: String,
    /// « fin de « A » → début de « B » », « pendant « B » à 1:30 ».
    pub context_text: String,
    /// Artistes, intro de B, outro de A.
    pub context_detail: String,
    pub is_selected: Observable<bool>,
    /// La voix s'ecoute au casque.
    pub is_listening: Observable<bool>,
}

bindable!(VoiceTrackItemRow {
    hour_label,
    time_text,
    label,
    kind_text,
    fn has_kind_text,
    fn is_slot,
    fn is_to_record,
    fn is_recorded,
    fn is_editable,
    state_text,
    recorded_text,
    fn has_recorded_text,
    duration_text,
    fn is_overlay,
    fn has_previous,
    fn has_next,
    previous_title,
    next_title,
    context_text,
    context_detail,
    is_selected,
    is_listening
});

impl VoiceTrackItemRow {
    pub fn new(dto: &VoiceTrackScheduleItemDto, hour_label: &str, zone: TimeZone) -> Rc<Self> {
        let written = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
        let (default_label, kind_text) = match dto.kind {
            VoiceTrackScheduleKind::Free => ("Voix libre", "VOIX LIBRE"),
            VoiceTrackScheduleKind::Overlay => ("Voix posée", "VOIX POSÉE"),
            _ => ("Voice track", ""),
        };
        let title = written(&dto.title).filter(|_| !kind_text.is_empty());
        let label = written(&dto.label).or(title).unwrap_or_else(|| default_label.to_owned());

        let when = |at: DateTime| {
            let local = in_zone(at, zone);
            format!(" · {} à {}", time_text::day(local.date()), time_text::hour_minute(local))
        };
        let is_to_record = dto.state == VoiceTrackScheduleState::ToRecord;
        let (recorded_text, duration_text) = if is_to_record {
            (String::new(), format!("{} prévues", duration(dto.duration_ms)))
        } else {
            let by = written(&dto.recorded_by).map_or("enregistrée".to_owned(), |by| format!("par {by}"));
            let of = dto.nominal_ms.map(|nominal| format!(" sur {}", duration(nominal)));
            (
                by + &dto.recorded_at_utc.map(when).unwrap_or_default(),
                duration(dto.duration_ms) + &of.unwrap_or_default(),
            )
        };

        let title_of = |line: &Option<_>| line.as_ref().map(|line: &radio_contracts::VoiceTrackContextDto| line.title.clone());
        let (previous_title, next_title, context_text) = if dto.kind == VoiceTrackScheduleKind::Overlay {
            let host = title_of(&dto.host).unwrap_or_default();
            let at = dto.overlay_offset_ms.map(|offset| format!(" à {}", duration(offset)));
            let context = format!("pendant « {host} »{}", at.unwrap_or_default());
            (String::new(), host, context)
        } else {
            let (previous, next) = (title_of(&dto.previous), title_of(&dto.next));
            let before = previous.as_ref().map(|title| format!("fin de « {title} »"));
            let after = next.as_ref().map(|title| format!("début de « {title} »"));
            let context = format!(
                "{} → {}",
                before.unwrap_or_else(|| "rien avant".to_owned()),
                after.unwrap_or_else(|| "rien après".to_owned())
            );
            (previous.unwrap_or_default(), next.unwrap_or_default(), context)
        };
        Rc::new(Self {
            hour_label: hour_label.to_owned(),
            time_text: time_text::time_of_day(in_zone(dto.scheduled_at_utc, zone)),
            label,
            kind_text,
            state_text: if is_to_record { "À ENREGISTRER" } else { "ENREGISTRÉE" },
            recorded_text,
            duration_text,
            previous_title,
            next_title,
            context_text,
            context_detail: context_detail(dto),
            is_selected: Observable::default(),
            is_listening: Observable::default(),
            dto: dto.clone(),
        })
    }

    pub fn id(&self) -> i64 {
        self.dto.log_entry_id
    }

    pub fn has_kind_text(&self) -> bool {
        !self.kind_text.is_empty()
    }

    pub fn is_slot(&self) -> bool {
        self.dto.kind == VoiceTrackScheduleKind::Slot
    }

    pub fn is_overlay(&self) -> bool {
        self.dto.kind == VoiceTrackScheduleKind::Overlay
    }

    pub fn is_to_record(&self) -> bool {
        self.dto.state == VoiceTrackScheduleState::ToRecord
    }

    pub fn is_recorded(&self) -> bool {
        !self.is_to_record()
    }

    pub fn is_editable(&self) -> bool {
        self.dto.editable
    }

    pub fn has_recorded_text(&self) -> bool {
        !self.recorded_text.is_empty()
    }

    pub fn has_previous(&self) -> bool {
        !self.previous_title.is_empty()
    }

    pub fn has_next(&self) -> bool {
        !self.next_title.is_empty()
    }

    /// Titre de la voix, a defaut son libelle.
    pub(super) fn spoken_title(&self) -> &str {
        self.dto.title.as_deref().unwrap_or(&self.label)
    }
}

fn context_detail(dto: &VoiceTrackScheduleItemDto) -> String {
    let mut parts = Vec::new();
    if let Some(line) = &dto.previous {
        let outro = line
            .outro_ms()
            .map(|outro| format!(", outro {}", duration(outro)))
            .unwrap_or_default();
        let name = time_text::item_label(&line.artist, &line.title);
        parts.push(format!("Avant : {name} ({}{outro})", duration(line.air_length_ms)));
    }
    if let Some(line) = &dto.host {
        parts.push(format!("Sous la voix : {}", time_text::item_label(&line.artist, &line.title)));
    }
    if let Some(line) = &dto.next {
        let intro = line
            .intro_ms()
            .map_or("sans intro connue".to_owned(), |intro| format!("intro {}", duration(intro)));
        parts.push(format!("Après : {} ({intro})", time_text::item_label(&line.artist, &line.title)));
    }
    if let Some(title) = dto.title.as_ref().filter(|title| !title.is_empty()) {
        parts.push(format!("Voix : {title}"));
    }
    parts.join("\n")
}

#[derive(Debug, Clone, PartialEq)]
pub enum VoiceTrackRow {
    Day(Rc<VoiceTrackDayRow>),
    Hour(Rc<VoiceTrackHourRow>),
    Item(Rc<VoiceTrackItemRow>),
}

impl VoiceTrackRow {
    pub fn as_item(&self) -> Option<&Rc<VoiceTrackItemRow>> {
        match self {
            Self::Item(item) => Some(item),
            _ => None,
        }
    }
}

impl ToValue for VoiceTrackRow {
    fn to_value(&self) -> Value {
        Value::Data(match self {
            Self::Day(row) => Data::new(row.clone()),
            Self::Hour(row) => Data::new(row.clone()),
            Self::Item(row) => Data::new(row.clone()),
        })
    }
}

impl FromValue for VoiceTrackRow {
    fn from_value(value: &Value) -> Option<Self> {
        let data = value.as_data()?;
        let item = data.downcast().map(Self::Item);
        item.or_else(|| data.downcast().map(Self::Hour))
            .or_else(|| data.downcast().map(Self::Day))
    }
}
