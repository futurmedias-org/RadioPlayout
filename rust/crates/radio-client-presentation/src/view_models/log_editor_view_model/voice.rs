//! Voice track libre (avant, apres ou pendant une ligne) et emplacements prevus par l'horloge (contrat 1.13).

use std::{
    collections::HashSet,
    rc::{Rc, Weak},
};

use radio_contracts::{LogEntryDto, LogHourDto};
use radio_ui::model::Command;

use super::{Entry, Hour, LogEditorViewModel, is_same};
use crate::{services::ConfirmRequest, view_models::time_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogVoicePlacement {
    Before,
    After,
    Over,
}

/// Voice track demande depuis le LOG : ou, sur quelle ligne, et le libelle de son heure.
#[derive(Debug, Clone, PartialEq)]
pub struct LogVoiceTrackRequest {
    pub placement: LogVoicePlacement,
    pub line: LogEntryDto,
    pub hour_label: String,
}

/// Recoit l'heure modifiee, et la phrase a ecrire.
pub type HourReceiver = Rc<dyn Fn(LogHourDto, &str)>;

/// Ce que l'enregistreur rend au LOG, sur le fil de l'interface.
#[derive(Clone)]
pub struct VoiceTrackReply {
    /// La voix est posee : l'heure modifiee, et la phrase de la barre d'etat.
    pub applied: HourReceiver,
    /// L'enregistreur ne peut pas s'ouvrir : le motif.
    pub failed: Rc<dyn Fn(&str)>,
}

/// Ouvre l'enregistreur de voice track (magasins, micro, fichiers rendus lisibles sur ce poste).
pub trait LogVoiceTrackOpener {
    fn open(&self, request: LogVoiceTrackRequest, reply: VoiceTrackReply);

    /// Sait enregistrer une voix dans un emplacement prevu par l'horloge.
    fn supports_slots(&self) -> bool {
        false
    }

    /// Enregistre (ou reenregistre) la voix d'un emplacement, entre ce qui s'entend avant et apres lui.
    fn open_slot(&self, _slot: LogEntryDto, _hour_label: &str, reply: VoiceTrackReply) {
        (reply.failed)("emplacements voice track non pris en charge par ce poste");
    }
}

pub(super) fn free_voice(this: &Weak<LogEditorViewModel>, placement: LogVoicePlacement) -> Command {
    Command::with(this, move |vm, entry: Option<Entry>| vm.open_voice(placement, entry))
        .when_with(this, move |vm, entry| vm.can_voice_track(placement, entry))
}

impl LogEditorViewModel {
    /// Enregistreur du poste ; `None` : les menus « Voice track… » sont grises.
    pub fn set_voice_tracks(&self, opener: Option<Rc<dyn LogVoiceTrackOpener>>) {
        self.voice_tracks.replace(opener);
        self.voice_tracks_changed.raise();
    }

    fn voice_tracks(&self) -> Option<Rc<dyn LogVoiceTrackOpener>> {
        self.voice_tracks_changed.track();
        self.voice_tracks.borrow().clone()
    }

    fn target(&self, entry: Option<Entry>) -> Option<Entry> {
        entry.or_else(|| self.selected_entry.get())
    }

    /// Ni voix ni emplacement ne se modifient dans une heure chargee.
    fn is_hour_open_to_voices(&self) -> bool {
        !self.is_busy.get() && self.selected_hour.get().is_some_and(|h| h.is_editable())
    }

    /// Un emplacement encore vide ne sert pas d'appui a une voix libre : il se remplit.
    fn can_voice_track(&self, placement: LogVoicePlacement, entry: Option<Entry>) -> bool {
        let suits =
            |e: Entry| !e.is_in_screen() && !e.is_empty_voice_slot() && (placement != LogVoicePlacement::Over || e.can_host_voice());
        self.voice_tracks().is_some() && self.is_hour_open_to_voices() && self.target(entry).is_some_and(suits)
    }

    fn select_target(&self, entry: Option<Entry>) -> Option<(Entry, Hour)> {
        let entry = self.target(entry)?;
        let hour = self.selected_hour.get()?;
        if !is_same(Some(&entry), self.selected_entry.get().as_ref()) {
            self.selected_entry.set(Some(entry.clone()));
        }
        Some((entry, hour))
    }

    /// `line` : la ligne a choisir dans l'heure rendue.
    fn voice_reply(&self, line: impl Fn(&LogHourDto) -> i64 + 'static) -> VoiceTrackReply {
        let (applied, failed) = (self.this.clone(), self.this.clone());
        VoiceTrackReply {
            applied: Rc::new(move |hour, message| {
                if let Some(vm) = applied.upgrade() {
                    let line = line(&hour);
                    vm.apply_edited_hour(hour, Some(line));
                    vm.set_status(message, false);
                }
            }),
            failed: Rc::new(move |reason| {
                if let Some(vm) = failed.upgrade() {
                    vm.set_status(format!("Voice track impossible : {reason}"), true);
                }
            }),
        }
    }

    fn open_voice(&self, placement: LogVoicePlacement, entry: Option<Entry>) {
        let Some(opener) = self.voice_tracks() else { return };
        let Some((entry, hour)) = self.select_target(entry) else { return };
        let id = entry.id();
        let before: HashSet<i64> = hour.lines().iter().map(|l| l.id()).collect();
        // Avant ou apres : la voix ajoutee est choisie ; pendant : la ligne qui la porte le reste.
        let reply = self.voice_reply(move |hour| {
            let added = hour.entries.iter().map(|e| e.id).find(|e| !before.contains(e));
            added.filter(|_| placement != LogVoicePlacement::Over).unwrap_or(id)
        });
        let request = LogVoiceTrackRequest {
            placement,
            line: entry.dto.clone(),
            hour_label: hour.label.clone(),
        };
        opener.open(request, reply);
    }

    pub(super) fn can_remove_overlay(&self, entry: Option<Entry>) -> bool {
        self.is_hour_open_to_voices() && self.target(entry).is_some_and(|e| e.has_overlay() && !e.is_in_screen())
    }

    /// Le fichier de la voix reste dans la mediatheque.
    pub(super) async fn remove_overlay(&self, entry: Option<Entry>) {
        let Some(entry) = self.target(entry) else { return };
        let Some(overlay) = &entry.dto.overlay else { return };
        let of = |ms: i32| time_text::duration_ms(ms.into());
        let question = ConfirmRequest::destructive(
            format!("Retirer la voix posée pendant {} ?", entry.quoted()),
            format!(
                "La voix de {} à {} ne passera plus sur cette ligne ; son fichier reste dans la médiathèque.",
                of(overlay.voice_ms()),
                of(overlay.offset_ms)
            ),
            "Retirer la voix",
        );
        if !self.dialogs.confirm(question.or_else("Garder la voix")).await {
            return;
        }
        self.run(async {
            let id = entry.id();
            let hour = self
                .call(move |store, station| async move { store.set_overlay(station, id, None).await })
                .await?;
            self.apply_hour(hour, Some(id));
            self.set_status(format!("Voix retirée de {}", entry.quoted()), false);
            Ok(())
        })
        .await;
    }

    // ------------------------------------------------------------------ emplacements

    /// Les actions d'un emplacement remplacent le menu des voix libres.
    pub fn is_slot_selected(&self) -> bool {
        self.selected_entry.get().is_some_and(|e| e.is_voice_slot())
    }

    pub fn record_slot_label(&self) -> &'static str {
        if self.selected_entry.get().is_some_and(|e| e.is_filled_voice_slot()) {
            "Réenregistrer…"
        } else {
            "Enregistrer la voix…"
        }
    }

    pub(super) fn can_record_slot(&self, entry: Option<Entry>) -> bool {
        self.voice_tracks().is_some_and(|opener| opener.supports_slots())
            && self.is_hour_open_to_voices()
            && self.target(entry).is_some_and(|e| e.is_voice_slot())
    }

    pub(super) fn record_slot(&self, entry: Option<Entry>) {
        let Some(opener) = self.voice_tracks() else { return };
        let Some(entry) = self.target(entry).filter(|e| e.is_voice_slot()) else {
            return;
        };
        let Some((entry, hour)) = self.select_target(Some(entry)) else {
            return;
        };
        let id = entry.id();
        opener.open_slot(entry.dto.clone(), &hour.label, self.voice_reply(move |_| id));
    }

    pub(super) fn can_clear_slot(&self, entry: Option<Entry>) -> bool {
        self.is_hour_open_to_voices() && self.target(entry).is_some_and(|e| e.is_filled_voice_slot())
    }

    pub(super) async fn clear_slot(&self, entry: Option<Entry>) {
        let Some(entry) = self.target(entry).filter(|e| e.is_filled_voice_slot()) else {
            return;
        };
        let Some(hour) = self.selected_hour.get() else { return };
        let question = ConfirmRequest::destructive(
            format!("Vider l'emplacement voice track de {} ?", entry.time_text),
            format!(
                "La voix « {} » ({}) ne passera plus à cette place : l'emplacement redevient « à enregistrer » et ce qui le précède retrouve sa fin. Le fichier de la voix reste dans la médiathèque.",
                entry.title(),
                entry.duration_text()
            ),
            "Vider l'emplacement",
        );
        if !self.dialogs.confirm(question.or_else("Garder la voix")).await {
            return;
        }
        self.run(async {
            let id = entry.id();
            let dto = self
                .call(move |store, station| async move { store.clear_voice_slot(station, id).await })
                .await?;
            self.apply_hour(dto, Some(id));
            let status = format!(
                "Emplacement de {} vidé (heure {}) : voix à enregistrer",
                entry.time_text, hour.label
            );
            self.set_status(status, false);
            Ok(())
        })
        .await;
    }
}

impl std::fmt::Debug for VoiceTrackReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VoiceTrackReply")
    }
}
