use std::rc::{Rc, Weak};

use radio_contracts::{DateTime, LogEntryDto, TimeZone, VoiceOverlayDto, screen_group_text, voice_overlay_rules, voice_slot_rules};
use radio_ui::bindable;

use super::LogHourViewModel;
use crate::{
    services::wording,
    view_models::{ItemType, item_type, time_text, voice_overlay_text},
};

/// Une ligne d'une heure. Immuable : les lignes d'une heure sont reconstruites apres chaque operation.
#[derive(Debug)]
pub struct LogEntryViewModel {
    pub dto: LogEntryDto,
    hour: Weak<LogHourViewModel>,
    /// Heure de depart prevue « 12:04:34 ».
    pub time_text: String,
    /// « ÉCRAN PUB H15 · 1:35 » sur la premiere ligne d'un ecran.
    pub screen_header_text: Option<String>,
    /// Une regle a ete assouplie pour cette ligne.
    pub is_relaxed: bool,
    /// Fin prevue avant maintenant : grisee.
    pub is_past: bool,
    pub type_: ItemType,
}

bindable!(LogEntryViewModel {
    time_text,
    fn timing_label,
    fn timing_name,
    type_,
    fn type_label,
    fn title,
    fn artist,
    fn label,
    fn duration_text,
    fn source,
    fn note,
    is_relaxed,
    is_past,
    fn has_overlay,
    fn overlay_short_text,
    fn overlay_detail,
    fn has_duck,
    fn duck_text,
    fn duck_detail,
    fn is_empty_voice_slot,
    fn shows_title,
    fn slot_label,
    fn slot_detail
});

impl LogEntryViewModel {
    /// Puce d'un emplacement encore vide, ecrite a la place du titre.
    pub const EMPTY_SLOT_CHIP: &str = "VOICE TRACK À ENREGISTRER";

    /// `now` : pour griser ce qui est passe.
    pub fn new(
        dto: LogEntryDto,
        zone: TimeZone,
        is_relaxed: bool,
        screen_header_text: Option<String>,
        hour: Weak<LogHourViewModel>,
        now: Option<DateTime>,
    ) -> Rc<Self> {
        let end = dto.scheduled_at_utc.add_ms(i64::from(dto.air_length_ms));
        Rc::new(Self {
            hour,
            time_text: time_text::time_of_day(dto.scheduled_at_utc.in_zone(zone).naive()),
            screen_header_text,
            is_relaxed,
            is_past: now.is_some_and(|now| end <= now),
            type_: item_type(dto.kind),
            dto,
        })
    }

    /// Heure de la ligne ; `None` hors editeur, ou quand la journee a ete relue depuis.
    pub fn hour(&self) -> Option<Rc<LogHourViewModel>> {
        self.hour.upgrade()
    }

    pub fn id(&self) -> i64 {
        self.dto.id
    }

    pub fn position(&self) -> i32 {
        self.dto.position
    }

    pub fn timing_label(&self) -> &'static str {
        match self.dto.timing {
            1 => "H",
            2 => "S",
            _ => "",
        }
    }

    pub fn timing_name(&self) -> &'static str {
        match self.dto.timing {
            1 => "Heure fixe : coupe ce qui précède",
            2 => "Heure souple : attend la fin de ce qui précède",
            _ => "",
        }
    }

    pub fn type_label(&self) -> &'static str {
        wording::type_code(self.type_)
    }

    pub fn title(&self) -> &str {
        &self.dto.title
    }

    pub fn artist(&self) -> &str {
        &self.dto.artist
    }

    /// « Artiste — Titre », le titre seul sans artiste.
    pub fn label(&self) -> String {
        time_text::item_label(&self.dto.artist, &self.dto.title)
    }

    pub fn quoted(&self) -> String {
        time_text::item_quoted(&self.dto.artist, &self.dto.title)
    }

    pub fn duration_text(&self) -> String {
        time_text::duration_ms(self.dto.air_length_ms.into())
    }

    pub fn source(&self) -> &str {
        self.dto.source_label.as_deref().unwrap_or_default()
    }

    pub fn note(&self) -> &str {
        self.dto.note.as_deref().unwrap_or_default()
    }

    /// Ligne d'un ecran integre a l'heure : copie de la liste de l'ecran, elle se modifie dans cette liste.
    pub fn is_in_screen(&self) -> bool {
        self.dto.screen_list_id.is_some()
    }

    pub fn screen_name(&self) -> Option<&str> {
        self.dto.screen_name.as_deref()
    }

    pub fn has_screen_header(&self) -> bool {
        self.screen_header_text.is_some()
    }

    fn overlay_as(&self, text: impl Fn(&VoiceOverlayDto) -> String) -> String {
        self.dto.overlay.as_ref().map(text).unwrap_or_default()
    }

    /// Une voix est posee pendant la ligne.
    pub fn has_overlay(&self) -> bool {
        self.dto.overlay.is_some()
    }

    /// « 🎙 voix 0:12 à 1:30 · −12 dB ».
    pub fn overlay_text(&self) -> String {
        self.overlay_as(voice_overlay_text::badge)
    }

    /// Le meme sans pictogramme : l'icone du micro est dessinee a cote.
    pub fn overlay_short_text(&self) -> String {
        self.overlay_as(voice_overlay_text::short)
    }

    pub fn overlay_detail(&self) -> String {
        self.overlay_as(|o| voice_overlay_text::detail(o, self.dto.air_length_ms))
    }

    /// Ni commande, ni voice track, ni spot d'un ecran integre.
    pub fn can_host_voice(&self) -> bool {
        !self.is_in_screen() && voice_overlay_rules::can_host(self.dto.kind, Some(&self.dto.file_path))
    }

    /// Voice track avec sa baisse : puce « dessous −12 dB ».
    pub fn has_duck(&self) -> bool {
        self.dto.duck.as_ref().is_some_and(|duck| duck.is_active())
    }

    pub fn duck_text(&self) -> String {
        self.dto.duck.as_ref().map(voice_overlay_text::duck_chip).unwrap_or_default()
    }

    pub fn duck_detail(&self) -> String {
        self.dto.duck.as_ref().map(voice_overlay_text::duck_chip_detail).unwrap_or_default()
    }

    /// Emplacement voice track prevu par l'horloge, vide ou rempli.
    pub fn is_voice_slot(&self) -> bool {
        self.dto.is_voice_slot()
    }

    pub fn is_empty_voice_slot(&self) -> bool {
        self.dto.is_empty_voice_slot()
    }

    pub fn is_filled_voice_slot(&self) -> bool {
        self.dto.is_voice_slot() && !self.dto.is_empty_voice_slot()
    }

    /// Un emplacement vide ecrit sa puce et son libelle a la place du titre.
    pub fn shows_title(&self) -> bool {
        !self.is_empty_voice_slot()
    }

    /// « VT avant le flash ».
    pub fn slot_label(&self) -> &str {
        self.source()
    }

    /// Ce que l'emplacement attend, sa duree prevue, et ce qui se passe s'il reste vide.
    pub fn slot_detail(&self) -> String {
        let length = || time_text::duration_ms(voice_slot_rules::nominal(self.dto.voice_slot_ms).into());
        if self.is_empty_voice_slot() {
            format!(
                "Emplacement prévu par l'horloge : une voix de {} à enregistrer (Programmation › VOICE TRACK, ou « Enregistrer la voix »). Encore vide quand l'heure sera chargée à l'antenne, il sera retiré : rien ne passe à sa place.",
                length()
            )
        } else if self.is_voice_slot() {
            let note = self.note();
            let note = if note.is_empty() { String::new() } else { format!(" : {note}") };
            format!(
                "Emplacement prévu par l'horloge ({} prévues), rempli{note}. « Réenregistrer » refait la prise, « Vider » le rend à enregistrer.",
                length()
            )
        } else {
            String::new()
        }
    }

    /// En-tetes des lignes d'une heure : sur la premiere ligne de chaque suite de lignes d'un meme ecran, avec le temps d'antenne de cette suite.
    pub fn screen_headers(entries: &[LogEntryDto]) -> Vec<Option<String>> {
        let header = |(i, entry): (usize, &LogEntryDto)| {
            let id = entry.screen_list_id?;
            if i > 0 && entries[i - 1].screen_list_id == Some(id) {
                return None;
            }
            let block = entries[i..].iter().take_while(|e| e.screen_list_id == Some(id));
            let ms = block.map(|e| i64::from(e.air_length_ms)).sum();
            Some(screen_group_text::header(entry.screen_name.as_deref().unwrap_or("Écran"), ms))
        };
        entries.iter().enumerate().map(header).collect()
    }
}
